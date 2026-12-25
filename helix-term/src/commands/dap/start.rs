use super::dispatch::{dap_callback, dap_continue};
use super::sessions::{
    current_doc_file, debugger_for, doc_ctx, load_launch_configs, load_launch_configs_inner,
};
use crate::commands::Context;
use crate::compositor::{self, Compositor};
use crate::dap_config;
use crate::job::{Callback, Jobs};
use crate::ui::{self, overlay::overlaid, Picker, Prompt, PromptEvent};
use anyhow::{anyhow, bail};
use helix_core::syntax::config::{DebugAdapterConfig, DebugConfigCompletion, DebugTemplate};
use helix_dap as dap;
use helix_view::editor::DapIntent;
use helix_view::Editor;
use serde_json::{json, to_value, Value};
use std::collections::HashMap;
use std::path::PathBuf;

/// 起会话的**唯一**实现：给定 adapter 配置 + 请求 + 参数，后台 spawn + initialize + 请求，
/// 回主线程插入会话并回填 caps。
///
/// 三个入口共用它（`:debug-start` 模板、`launch.toml`/`launch.json` 配置、`helix.dap.launch`）。
/// 起会话（只依赖 `Editor + Jobs`，所以命令层/`commands::Context` 都能调）。
#[allow(clippy::too_many_arguments)]
/// Refuse DAP build/adapter side effects in an untrusted workspace.
pub(super) fn ensure_dap_trust(editor: &Editor) -> Result<(), anyhow::Error> {
    let workspace = doc!(editor).workspace_root().to_path_buf();
    if !editor
        .workspace_trust
        .query(&workspace, helix_loader::workspace_trust::TrustQuery::Dap)
        .is_trusted()
    {
        bail!("Workspace is not trusted. Run `:workspace-trust` to enable the debug adapter.");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn start_session_with(
    editor: &mut Editor,
    jobs: &mut Jobs,
    debugger_cfg: helix_core::syntax::config::DebugAdapterConfig,
    request: String,
    args: Value,
    socket: Option<std::net::SocketAddr>,
    build: Option<String>,
    language: Option<String>,
) -> Result<(), anyhow::Error> {
    ensure_dap_trust(editor)?;
    // 不支持的请求要在**起进程之前**拒掉（别留一个孤儿 adapter）
    match request.as_str() {
        "launch" | "attach" => {}
        other => bail!("Unsupported request '{}'", other),
    }

    let id = editor.debug_adapters.reserve();
    let adapter_name = debugger_cfg.name.clone();
    let request_for_record = request.clone();
    let path_mappings = helix_dap::PathMapping::from_launch_args(&args);
    // 记录**原始**参数（含映射）：重启/重建时要能重新解析映射。
    // 真正发给 adapter 的 launch/attach 参数用 `send_args`（已剥离非 DAP 字段）。
    let args_for_record = args.clone();
    let send_args = helix_dap::PathMapping::strip_launch_args(&args);
    let build_for_record = build.clone();
    let language_for_record = language.clone();
    let callback = Box::pin(async move {
        let (mut client, receiver) =
            helix_dap::registry::Registry::spawn_raw(id, socket, &debugger_cfg)
                .await
                .map_err(|e| {
                    let hint = if matches!(&e, helix_dap::Error::ExecutableNotFound(_)) {
                        format!(
                            "\n调试器 `{}` 未安装。可用 `:server install {adapter_name}` 通过 server-manager 安装。",
                            debugger_cfg.command
                        )
                    } else {
                        String::new()
                    };
                    anyhow!("Failed to start debug client: {e}{hint}")
                })?;
        // 必须在 handle() 之前装：句柄与 client 共享同一份映射。
        client.set_path_mappings(path_mappings);
        let handle = client.handle();
        let caps = handle
            .request::<dap::requests::Initialize>(helix_dap::initialize_arguments(&adapter_name))
            .await
            .map_err(|e| anyhow!("Failed to initialize debug adapter: {}", e))?;
        // launch/attach 不在这里 await（见 `DapIntent::StartRequest`）：debugpy 之类
        // 要等 `configurationDone` 才回包，而 configurationDone 由 `initialized` 事件驱动 ——
        // 事件只有在 receiver 进了 registry 之后才泵得动。

        Ok(Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, mut _js| {
                match editor
                    .debug_adapters
                    .insert_client(id, client, receiver, &debugger_cfg, true)
                {
                    Ok(_) => {
                        if let Some(client) = editor.debug_adapters.get_client_mut(id) {
                            client.caps = Some(caps);
                            // 记住启动参数：`r`（重启）要用它重放
                            client.remember_start(&request_for_record, &args_for_record);
                            // `r` 重启时用它先重建（否则改了代码跑的还是旧产物）
                            client.remember_build(build_for_record.clone());
                            client.language = language_for_record.clone();
                        }
                        // 与 API 路径一致：起好了就发 `dap-session`（插件据此更新会话列表/状态栏）
                        let public = editor.debug_adapters.public_id(id).unwrap_or(0);
                        editor.emit_dap_event(
                            "dap-session",
                            json!({
                                "id": public,
                                "kind": "created",
                                "name": adapter_name,
                                "language": language_for_record.clone(),
                                "state": "running",
                            }),
                        );
                        editor.dap_intents.push(DapIntent::StartRequest {
                            session: public,
                            request: request_for_record.clone(),
                            args: send_args.clone(),
                        });
                    }
                    Err(err) => editor.set_error(format!("Failed to attach debugger: {err}")),
                }
            },
        )))
    });
    jobs.callback(callback);
    // 关于"要不要等 initialized 再放行命令"（老 TODO）：
    // **不缓冲**。① 未就绪时的每一条命令都已经有明确报错（`调试会话还没就绪（adapter 启动中）`），
    // 不会静默失败；② 缓冲的代价是"几秒前按的 next 突然执行"，比报错更难理解；
    // ③ 真正的初始化动作（断点重放 + `configurationDone`）已经在
    // `helix-view/src/handlers/dap.rs` 的 `Event::Initialized` 分支里做完了。
    Ok(())
}
/// `:debug-start [模板名] [参数…]`：走 `languages.toml` 的模板（保留原有的参数提示流程）。
pub fn dap_start_impl(
    cx: &mut compositor::Context,
    name: Option<&str>,
    socket: Option<std::net::SocketAddr>,
    params: Option<Vec<std::borrow::Cow<str>>>,
    release: bool,
) -> Result<(), anyhow::Error> {
    // 方案 A：`name` 命中三级配置（launch.toml / launch.json / 语言模板）
    let (configs, warnings) = load_launch_configs(cx.editor);
    if !warnings.is_empty() {
        cx.editor.set_error(warnings.join("; "));
    }
    if let Some(named) = name
        .and_then(|n| configs.iter().find(|c| c.name == n))
        .cloned()
    {
        if named.source != dap_config::Source::Lang {
            return start_with_launch_config(cx, named, socket);
        }
    }

    // `:debug-start` 无参 = 配置 picker（与 `space G l` 同一入口）；只有没有
    // 用户配置时才退回语言模板/项目检测。这样多 target 不必记每个名字。
    if name.is_none() && configs.iter().any(|c| c.source != dap_config::Source::Lang) {
        // 从 typed command 的 compositor context 推 Picker：这里没有 commands::Context，
        // 用 job 在命令边界里构造并 push（与 `dap_launch` 的 picker 同一实现）。
        crate::job::dispatch_blocking(|editor, compositor, _js| {
            if let Some(layer) = launch_picker(editor) {
                compositor.push(layer);
            }
        });
        return Ok(());
    }

    // 方案 B：语言模板（保留参数提示/占位替换）
    let doc = doc!(cx.editor);
    let config = doc
        .language_config()
        .and_then(|config| config.debugger.as_ref())
        .ok_or_else(|| anyhow!("No debug adapter available for language"))?;
    let config = config.clone();

    // 配置不是每帧读了：`load_launch_configs` 走的是宿主快照（8208d0225「配置快照不再每帧读盘」）。
    // 这里只剩"按名字从已加载的 templates 里挑一条"，O(模板数)。
    let template = match name {
        Some(name) => config.templates.iter().find(|t| t.name == name).cloned(),
        None => config.templates.first().cloned(),
    }
    .ok_or_else(|| anyhow!("No debug config with given name"))?;

    // `:debug-start binary`（不带参数）= 模板占位没填 ⇒ 先看能不能从项目检测里推出来。
    // 以前这里会把 `{0}` 原样当成 program（产物不存在 → 起不来），现在：
    //   · 单字段模板 + 检测到产物 ⇒ 直接用；
    //   · 其它情况 ⇒ 弹参数 Prompt（第一格预填检测到的路径）。
    let detected = doc_ctx(cx.editor).map(|(workspace, _)| {
        let file = current_doc_file(cx.editor);
        crate::dap_build::detect(file.as_deref(), &workspace, release)
    });
    let detected_program = detected
        .as_ref()
        .and_then(|d| d.program.as_ref())
        .map(|p| p.to_string_lossy().into_owned());
    let params: Option<Vec<std::borrow::Cow<'static, str>>> = match params {
        Some(p) if !p.is_empty() => Some(
            p.iter()
                .map(|x| std::borrow::Cow::Owned(x.to_string()))
                .collect(),
        ),
        _ if template.completion.is_empty() => None,
        _ => {
            let single_filename = template.completion.len() == 1
                && matches!(
                    template.completion.first(),
                    Some(DebugConfigCompletion::Advanced(cfg))
                        if matches!(cfg.completion.as_deref(), Some("filename" | "directory"))
                );
            if single_filename {
                match detected_program.clone() {
                    Some(program) => Some(vec![std::borrow::Cow::Owned(program)]),
                    None => {
                        // 推不出来 ⇒ 问用户（不要拿 `{0}` 硬起）
                        let completions = template.completion.clone();
                        let name = template.name.clone();
                        let callback = Box::pin(async move {
                            let call: Callback = Callback::EditorCompositor(Box::new(
                                move |_editor, compositor, mut _js| {
                                    let prompt =
                                        debug_parameter_prompt(completions, name, Vec::new());
                                    compositor.push(Box::new(prompt));
                                },
                            ));
                            Ok(call)
                        });
                        cx.jobs.callback(callback);
                        return Ok(());
                    }
                }
            } else {
                // 多字段模板（如 gdbserver attach）：弹 Prompt，第一格预填检测结果
                let completions = template.completion.clone();
                let name = template.name.clone();
                let prefill = detected_program.clone();
                let callback = Box::pin(async move {
                    let call: Callback =
                        Callback::EditorCompositor(Box::new(move |editor, compositor, mut _js| {
                            let mut prompt = debug_parameter_prompt(completions, name, Vec::new());
                            if let Some(p) = prefill {
                                prompt.insert_str(&p, editor);
                            }
                            compositor.push(Box::new(prompt));
                        }));
                    Ok(call)
                });
                cx.jobs.callback(callback);
                return Ok(());
            }
        }
    };

    let mut args: HashMap<&str, Value> = if let Some(params) = params.as_ref() {
        let preprocessed = prepare_dap_params(&template, params);
        template
            .args
            .iter()
            .map(|(k, v)| (k.as_str(), map_value(v, &preprocessed)))
            .collect()
    } else {
        template
            .args
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect()
    };
    args.insert("cwd", to_value(helix_stdx::env::current_working_dir())?);
    let args = to_value(args).unwrap();

    // 模板路径同样支持"产物不存在就先构建"（检测结果兜底；`launch.toml` 的 build 在上游已处理）
    let build = detected.and_then(|d| d.build);
    let language = doc!(cx.editor).language_name().map(str::to_string);
    launch_or_build(
        cx.editor,
        cx.jobs,
        config,
        template.request.clone(),
        args,
        socket,
        build,
        BuildPolicy::IfMissing,
        language,
    )
}
/// 用一条 `launch.toml` / `launch.json` 配置起会话（参数已做过变量替换）。
pub(super) fn start_with_launch_config(
    cx: &mut compositor::Context,
    cfg: dap_config::LaunchConfig,
    socket: Option<std::net::SocketAddr>,
) -> Result<(), anyhow::Error> {
    ensure_dap_trust(cx.editor)?;
    if cfg.source == dap_config::Source::Compound {
        return start_compound(cx, cfg);
    }
    let Some(debugger_cfg) = debugger_for(cx.editor, cfg.adapter.as_deref()) else {
        bail!(
            "配置 {:?} 找不到可用的调试适配器（type={:?}）；先给该语言配 [language.debugger]",
            cfg.name,
            cfg.adapter
        );
    };
    // 显式配置（`.helix/launch.toml` / `.vscode/launch.json`）里写了 `build` ⇒ **每次都跑**，
    // 等价 VS Code 的 preLaunchTask：改了源码再按 `l`，不会拿旧二进制去单步
    // （旧 DWARF 行号表会让断点/单步落在旧行号上，看起来像"跳错文件"）。
    // cargo 增量时这一步通常 <0.3s，代价远小于"调试一个过期产物"。
    launch_or_build(
        cx.editor,
        cx.jobs,
        debugger_cfg,
        cfg.request,
        cfg.args,
        socket,
        cfg.build.clone(),
        BuildPolicy::Always,
        cfg.language.clone(),
    )
}
pub(super) fn prepare_dap_params(
    template: &DebugTemplate,
    params: &[std::borrow::Cow<str>],
) -> Vec<String> {
    params
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let mut param = x.to_string();
            if let Some(DebugConfigCompletion::Advanced(cfg)) = template.completion.get(i) {
                if matches!(cfg.completion.as_deref(), Some("filename" | "directory")) {
                    param = std::fs::canonicalize(x.as_ref())
                        .ok()
                        .and_then(|pb| pb.into_os_string().into_string().ok())
                        .unwrap_or_else(|| x.to_string());
                }
            }
            param
        })
        .collect()
}
pub(super) fn map_value(value: &Value, params: &[String]) -> Value {
    match value {
        Value::String(string) => {
            let mut string = string.clone();
            for (i, x) in params.iter().enumerate() {
                let pattern = format!("{{{}}}", i);
                string = string.replace(&pattern, x);
            }
            if let Ok(integer) = string.parse::<usize>() {
                to_value(integer).unwrap()
            } else {
                to_value(string).unwrap()
            }
        }
        Value::Array(array) => Value::Array(array.iter().map(|x| map_value(x, params)).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(k, v)| (k.clone(), map_value(v, params)))
                .collect(),
        ),

        _ => value.clone(),
    }
}
/// 一条 Picker 项：统一展示三级配置（`launch.toml` / `launch.json` / 语言模板）。
#[derive(Clone)]
pub(super) struct LaunchEntry {
    cfg: dap_config::LaunchConfig,
}
pub fn dap_launch(cx: &mut Context) {
    if let Some(layer) = launch_picker(cx.editor) {
        cx.push_layer(layer);
    }
}
/// 构造 launch 配置 Picker（不推层）：`:debug-start` 无参时要从
/// `compositor::Context` 的 job 里推层，不能复用 `commands::Context::push_layer`。
pub(super) fn launch_picker(editor: &mut Editor) -> Option<Box<dyn compositor::Component>> {
    // 多会话：不再拒绝第二个调试器（新会话会成为 `active`；用 `:debug-sessions` 切换）。
    let (configs, warnings) = load_launch_configs(editor);
    if configs.is_empty() {
        let msg = if warnings.is_empty() {
            "没有可用的调试配置：给这个语言配 [language.debugger]，或写 .helix/launch.toml"
                .to_string()
        } else {
            warnings.join("; ")
        };
        editor.set_error(msg);
        return None;
    }
    // 告警只在这里（用户主动开 Picker）显示一次
    if !warnings.is_empty() {
        editor.set_error(warnings.join("; "));
    }

    let entries: Vec<LaunchEntry> = configs.into_iter().map(|cfg| LaunchEntry { cfg }).collect();

    // 用**真列**：宽度由 picker 自己算并逐行对齐。
    // 早先手写 `{:<12} {:<7} …` 拼成一行 ⇒ 终端字体/中文字符宽度一变就"没对齐"。
    let columns = [
        ui::PickerColumn::new("配置", |item: &LaunchEntry, _| {
            item.cfg.name.as_str().into()
        }),
        ui::PickerColumn::new("请求", |item: &LaunchEntry, _| {
            item.cfg.request.as_str().into()
        }),
        ui::PickerColumn::new("来源", |item: &LaunchEntry, _| {
            item.cfg.source.as_str().into()
        }),
        // 语言 + 需要外部终端的告警合在一列（列太多时 picker 会把中间列压成 `…`）
        ui::PickerColumn::new("语言", |item: &LaunchEntry, _| {
            item.cfg
                .language
                .clone()
                .unwrap_or_else(|| "-".into())
                .into()
        }),
    ];

    Some(Box::new(overlaid(Picker::new(
        columns,
        0,
        entries,
        (),
        |cx, entry, _action| {
            let cfg = entry.cfg.clone();
            // 语言模板且带参数提示：保留原来的 Prompt 流程（`{0}` 占位要填）
            if cfg.source == dap_config::Source::Lang {
                let template = doc!(cx.editor)
                    .language_config()
                    .and_then(|c| c.debugger.as_ref())
                    .and_then(|d| d.templates.iter().find(|t| t.name == cfg.name).cloned());
                if let Some(template) = template {
                    if !template.completion.is_empty() {
                        // 单字段且是 filename 类 ⇒ 用检测结果直接启动（不再弹空白 Prompt）
                        let first_is_filename = template
                            .completion
                            .first()
                            .map(|c| {
                                matches!(
                                    c,
                                    DebugConfigCompletion::Advanced(cfg)
                                        if matches!(
                                            cfg.completion.as_deref(),
                                            Some("filename" | "directory")
                                        )
                                )
                            })
                            .unwrap_or(false);
                        if template.completion.len() == 1 && first_is_filename {
                            if let Some((workspace, _lang)) = doc_ctx(cx.editor) {
                                let file = current_doc_file(cx.editor);
                                let detected =
                                    crate::dap_build::detect(file.as_deref(), &workspace, false);
                                if let Some(program) = detected.program {
                                    let args = vec![std::borrow::Cow::Owned(
                                        program.to_string_lossy().into_owned(),
                                    )];
                                    if let Err(err) = dap_start_impl(
                                        cx,
                                        Some(&template.name),
                                        None,
                                        Some(args),
                                        false,
                                    ) {
                                        cx.editor.set_error(err.to_string());
                                    }
                                    return;
                                }
                            }
                        }
                        let completions = template.completion.clone();
                        let name = template.name.clone();
                        let callback = Box::pin(async move {
                            let call: Callback = Callback::EditorCompositor(Box::new(
                                move |_editor, compositor, mut _js| {
                                    let prompt =
                                        debug_parameter_prompt(completions, name, Vec::new());
                                    compositor.push(Box::new(prompt));
                                },
                            ));
                            Ok(call)
                        });
                        cx.jobs.callback(callback);
                        return;
                    }
                }
            }
            start_or_pick_attach_process(cx, cfg, None);
        },
    ))))
}
/// attach 配置没有 processId/远程地址时，先弹一个进程选择器。
///
/// 不改变普通 launch / 远程 attach；只对"本机按进程 attach"的配置生效。
#[derive(Clone, Debug)]
pub(super) struct DapProcessEntry {
    pid: u32,
    name: String,
    cmd: String,
    /// 选中后重新扫描进程列表，而不是 attach。
    refresh: bool,
    /// 选中后进入"结束进程"二级 Picker。
    kill_menu: bool,
}
pub(super) fn start_or_pick_attach_process(
    cx: &mut compositor::Context,
    cfg: dap_config::LaunchConfig,
    socket: Option<std::net::SocketAddr>,
) {
    let args = &cfg.args;
    let has_process = args.get("processId").is_some() || args.get("pid").is_some();
    let is_remote = args.get("port").is_some()
        || args.get("host").is_some()
        || args.get("url").is_some()
        || args.get("connect").is_some();
    if cfg.request != "attach" || has_process || is_remote {
        if let Err(err) = start_or_build(cx, cfg, socket) {
            cx.editor.set_error(err.to_string());
        }
        return;
    }

    let procs = match list_processes() {
        Ok(list) if !list.is_empty() => list,
        Ok(_) => {
            cx.editor.set_error("没有找到可 attach 的进程");
            return;
        }
        Err(err) => {
            cx.editor.set_error(format!(
                "列进程失败: {err}（可直接在 launch 配置里填 processId）"
            ));
            return;
        }
    };
    let procs_for_kill = procs.clone();
    let mut entries = vec![
        DapProcessEntry {
            pid: 0,
            name: "（直接启动 / 不附加进程）".into(),
            cmd: String::new(),
            refresh: false,
            kill_menu: false,
        },
        DapProcessEntry {
            pid: 0,
            name: "（刷新进程列表）".into(),
            cmd: String::new(),
            refresh: true,
            kill_menu: false,
        },
        DapProcessEntry {
            pid: 0,
            name: "（结束一个进程…）".into(),
            cmd: String::new(),
            refresh: false,
            kill_menu: true,
        },
    ];
    entries.extend(procs);

    let callback: Callback =
        Callback::EditorCompositor(Box::new(move |_editor, compositor, _js| {
            // 关掉上一层的配置 picker，换成进程 picker。
            compositor.pop();
            let columns = [
                ui::PickerColumn::new("PID", |p: &DapProcessEntry, _| p.pid.to_string().into()),
                ui::PickerColumn::new("进程", |p: &DapProcessEntry, _| p.name.as_str().into()),
                ui::PickerColumn::new("命令", |p: &DapProcessEntry, _| p.cmd.as_str().into()),
            ];
            let cfg = cfg.clone();
            let picker = Picker::new(columns, 0, entries, (), move |cx, entry, _action| {
                if entry.kill_menu {
                    let entries = procs_for_kill.clone();
                    let callback: Callback =
                        Callback::EditorCompositor(Box::new(move |_editor, compositor, _js| {
                            let cols = [
                                ui::PickerColumn::new("PID", |p: &DapProcessEntry, _| {
                                    p.pid.to_string().into()
                                }),
                                ui::PickerColumn::new("进程", |p: &DapProcessEntry, _| {
                                    p.name.as_str().into()
                                }),
                                ui::PickerColumn::new("命令", |p: &DapProcessEntry, _| {
                                    p.cmd.as_str().into()
                                }),
                            ];
                            let picker = Picker::new(cols, 0, entries, (), |cx, entry, _| {
                                if entry.pid == 0 {
                                    return;
                                }
                                match kill_process(entry.pid) {
                                    Ok(()) => cx.editor.set_status(format!(
                                        "已向 {} ({}) 发送结束请求",
                                        entry.name, entry.pid
                                    )),
                                    Err(err) => cx
                                        .editor
                                        .set_error(format!("结束进程 {} 失败: {err}", entry.pid)),
                                }
                                let pop: Callback = Callback::EditorCompositor(Box::new(
                                    |_editor, compositor, _js| {
                                        compositor.pop();
                                    },
                                ));
                                cx.jobs.callback(Box::pin(async move { Ok(pop) }));
                            });
                            compositor.push(Box::new(overlaid(picker)));
                        }));
                    cx.jobs.callback(Box::pin(async move { Ok(callback) }));
                    return;
                }
                if entry.refresh {
                    start_or_pick_attach_process(cx, cfg.clone(), socket);
                    return;
                }
                let mut cfg = cfg.clone();
                if entry.pid != 0 {
                    match cfg.args.as_object_mut() {
                        Some(obj) => {
                            obj.insert("processId".into(), serde_json::json!(entry.pid));
                        }
                        None => {
                            cfg.args = serde_json::json!({ "processId": entry.pid });
                        }
                    }
                }
                if let Err(err) = start_or_build(cx, cfg, socket) {
                    cx.editor.set_error(err.to_string());
                }
            });
            compositor.push(Box::new(overlaid(picker)));
        }));
    cx.jobs.callback(Box::pin(async move { Ok(callback) }));
}
#[cfg(unix)]
pub(super) fn kill_process(pid: u32) -> Result<(), String> {
    let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}
#[cfg(windows)]
pub(super) fn kill_process(pid: u32) -> Result<(), String> {
    use std::process::Command;
    let pid_arg = pid.to_string();
    let out = Command::new("taskkill")
        .args(["/PID", pid_arg.as_str()])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            "taskkill 失败".to_string()
        })
    }
}
#[cfg(not(any(unix, windows)))]
pub(super) fn kill_process(_pid: u32) -> Result<(), String> {
    Err("当前平台没有进程结束实现".to_string())
}
/// `tasklist /FO CSV /NH` 的一行 → 进程条目。
///
/// Windows 分支用；`#[cfg(test)]` 也编进来，便于在非 Windows 上测 CSV 解析。
#[cfg(any(windows, test))]
pub(super) fn parse_tasklist_csv(text: &str, me: u32) -> Vec<DapProcessEntry> {
    let mut list = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // 形如 `"chrome.exe","1234","Console","1","123,456 K"`。
        let body = line.strip_prefix('"').unwrap_or(line);
        let body = body.strip_suffix('"').unwrap_or(body);
        let fields: Vec<&str> = body.split("\",\"").collect();
        if fields.len() < 2 {
            continue;
        }
        let name = fields[0].replace("\"\"", "\"");
        let Some(pid) = fields[1].parse::<u32>().ok() else {
            continue;
        };
        // 自己不可 attach；系统伪进程不是可调试目标。
        let system = matches!(
            name.as_str(),
            "" | "System"
                | "System Idle Process"
                | "Registry"
                | "Memory Compression"
                | "Secure System"
        );
        if pid == 0 || pid == me || system {
            continue;
        }
        list.push(DapProcessEntry {
            pid,
            name,
            // tasklist 不给命令行；保留列结构，命令列留空。
            cmd: String::new(),
            refresh: false,
            kill_menu: false,
        });
    }
    list.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.pid.cmp(&b.pid))
    });
    list
}
pub(super) fn list_processes() -> Result<Vec<DapProcessEntry>, String> {
    #[cfg(unix)]
    {
        use std::process::Command;
        let out = Command::new("ps")
            .args(["-eo", "pid=,uid=,comm=,args="])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        let me = std::process::id();
        // 普通用户通常不能 attach 别人的进程；先按当前 uid 收窄。
        let uid = unsafe { libc::getuid() };
        let mut list = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut it = line.split_whitespace();
            let Some(pid) = it.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Some(proc_uid) = it.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let name = it.next().unwrap_or("?").to_string();
            let cmd = it.collect::<Vec<_>>().join(" ");
            // 自己不可 attach；别人的进程通常也没权限；内核线程（`[kworker/…]`）不是可调试进程。
            if pid == me || proc_uid != uid || name.starts_with('[') || cmd.starts_with('[') {
                continue;
            }
            list.push(DapProcessEntry {
                pid,
                name,
                cmd,
                refresh: false,
                kill_menu: false,
            });
        }
        // 按名字排（PID 顺序会把 init/systemd 这类噪声放最前），同名的再按 PID。
        list.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.pid.cmp(&b.pid))
        });
        Ok(list)
    }
    #[cfg(windows)]
    {
        use std::process::Command;
        let mut cmd = Command::new("tasklist");
        cmd.args(["/FO", "CSV", "/NH"]);
        // 普通用户通常不能 attach 别人的进程 ⇒ 只列当前用户（tasklist 的 USERNAME 过滤）。
        if let Ok(user) = std::env::var("USERNAME") {
            let mut user = user.trim().to_string();
            // tasklist 的 USERNAME 一般写成 `DOMAIN\user`。
            if let Ok(domain) = std::env::var("USERDOMAIN") {
                let domain = domain.trim();
                if !domain.is_empty() && !user.contains('\\') {
                    user = format!("{domain}\\{user}");
                }
            }
            if !user.is_empty() {
                let filter = format!("USERNAME eq {user}");
                cmd.args(["/FI", filter.as_str()]);
            }
        }
        let out = cmd.output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        return Ok(parse_tasklist_csv(
            &String::from_utf8_lossy(&out.stdout),
            std::process::id(),
        ));
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err("当前平台没有进程列表实现；请在 launch 配置里写 processId".into())
    }
}
// ============================ 构建（`:debug-build` / 构建并启动） ============================

/// 构建完成之后要起的会话（构建是异步的，参数先排好队）。
///
/// `build` 一起排队：构建完起会话时得把它交给 `start_session_with` 记住，
/// 否则构建完按 `r`（重启）就拿不到构建命令，又变回“跑旧二进制”。
pub struct PendingLaunch {
    pub adapter: helix_core::syntax::config::DebugAdapterConfig,
    pub request: String,
    pub args: Value,
    pub socket: Option<std::net::SocketAddr>,
    pub build: Option<String>,
    pub language: Option<String>,
}
/// 会话级待启动队列（挂在 `Editor` 扩展槽里）。
#[derive(Default)]
pub(super) struct PendingLaunches(Vec<PendingLaunch>);
/// 排空“构建完就该起的会话”。由 `dispatch_dap_intents`（事件循环，握有 jobs）调用。
pub fn take_pending_launches(editor: &Editor) -> Vec<PendingLaunch> {
    editor.with_extension::<PendingLaunches, _>(|q| std::mem::take(&mut q.0))
}
/// 构建命令**首个可执行名**（`meson setup build && …` → `meson`）。
pub(super) fn build_tool(cmd: &str) -> String {
    cmd.split_whitespace().next().unwrap_or(cmd).to_string()
}
/// 起不来（spawn 失败）时的文案：模块缺失/权限这类要让用户知道**缺哪个程序**。
pub(super) fn toolchain_hint(build: &str, err: &str) -> String {
    let tool = build_tool(build);
    format!("构建命令无法执行：需要工具链 `{tool}`（不在 PATH？）—— {err}")
}
/// 非 0 退出：127 视为"命令找不到"（= 缺工具链），其余照旧报 exit code。
pub(super) fn build_failure_text(build: &str, status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(127) => format!(
            "构建失败：找不到命令 `{}`（不在 PATH？装好工具链后重试）",
            build_tool(build)
        ),
        Some(code) => format!("构建失败（exit {code}）"),
        None => "构建失败（被信号终止）".to_string(),
    }
}
pub(super) fn shell_command(cmd: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        ("cmd".to_string(), vec!["/C".to_string(), cmd.to_string()])
    } else {
        ("sh".to_string(), vec!["-c".to_string(), cmd.to_string()])
    }
}
/// 首次自动构建时把检测结果落成 `.helix/launch.toml`；已存在就返回 `None`（不动用户配置）。
///
/// 只在"知道要启动哪个产物"时写：没有 `program` 的配置写了也起不来，反而把人坑到一份
/// 错配置上。写失败不算致命（构建照跑），只报一条错。
pub(super) fn write_launch_toml_once(
    editor: &mut Editor,
    workspace: &std::path::Path,
    language: Option<&str>,
    program: &Option<String>,
    detected: &crate::dap_build::Detected,
    build: &str,
) -> Option<PathBuf> {
    let program: PathBuf = program
        .as_deref()
        .map(PathBuf::from)
        .or_else(|| detected.program.clone())?;
    let name = program
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("debug");
    let doc = crate::dap_build::launch_toml_document(name, language, &program, workspace, build);
    match crate::dap_build::write_launch_toml_if_absent(workspace, &doc) {
        Ok(path) => path,
        Err(err) => {
            editor.set_error(format!("写 .helix/launch.toml 失败: {err}"));
            None
        }
    }
}
/// `space G s`：无会话时打开 launch picker；暂停时 continue；运行中只提示。
pub fn dap_start_or_continue(cx: &mut Context) {
    if cx.editor.debug_adapters.active_id().is_none() {
        dap_launch(cx);
        return;
    }
    if cx.editor.is_debug_paused() {
        dap_continue(cx);
    } else {
        cx.editor
            .set_status("调试器正在运行；space G b 断点 · space G T 结束 · space G D 断开");
    }
}
/// 跑一次构建（**不阻塞 UI**：整段丢给 job，回主线程后再把输出与结果一次性落地）。
///
/// 输出走 `dap-output` 事件（`category: "build"`）⇒ 核心 Output 日志/命令直接显示，
/// 不需要新事件、也不需要新面板。
pub fn dap_build_run(
    editor: &mut Editor,
    jobs: &mut Jobs,
    release: bool,
    then: Option<PendingLaunch>,
    explicit_build: Option<String>,
) {
    if let Err(err) = ensure_dap_trust(editor) {
        editor.set_error(err.to_string());
        return;
    }
    let Some((workspace, lang)) = doc_ctx(editor) else {
        editor.set_error("构建：当前没有工作区");
        return;
    };
    let file = current_doc_file(editor);
    let detected = crate::dap_build::detect(file.as_deref(), &workspace, release);
    let build = explicit_build.or_else(|| detected.build.clone());
    let Some(build) = build else {
        editor.set_error(format!(
            "没认出构建方式（{}）；在 .helix/launch.toml 里写 build = \"…\"",
            detected.reason
        ));
        return;
    };
    let program = then.as_ref().and_then(|p| {
        p.args
            .get("program")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    });
    // 首次自动构建 ⇒ 把检测结果落成 `.helix/launch.toml`（已存在就一个字都不动）。
    // 有了这份显式配置，下次按 `l` 走的是「显式 `build` ⇒ 每次启动前构建」那条路，
    // 不会再拿旧二进制去单步（旧 DWARF 行号表 = 断点/单步落在旧行号上）。
    let generated = write_launch_toml_once(
        editor,
        &workspace,
        lang.as_deref(),
        &program,
        &detected,
        &build,
    );
    editor.set_status(match &generated {
        Some(path) => format!(
            "已生成 {}（build 将随每次启动执行）；构建中: {build}",
            path.display()
        ),
        None => format!("构建中: {build}"),
    });
    let (shell, argv) = shell_command(&build);
    let ws = workspace.clone();
    let reason = detected.reason.clone();
    let out_queue = crate::dap_output::queue(editor);
    let job = Box::pin(async move {
        // **流式**：stdout/stderr 各起一个 reader 任务逐行 push 到全局队列，
        // 主线程在 `pump_term_events` 里 drain 成 `dap-output` 事件 ⇒ 构建期间
        // Output 面板就有内容（早先 `output()` 一次性收集 ⇒ 空白像卡死）。
        let spawned = tokio::process::Command::new(&shell)
            .args(&argv)
            .current_dir(&ws)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn();
        let out = match spawned {
            Err(err) => Err(err),
            Ok(mut child) => {
                let mut readers = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    readers.push(tokio::spawn(stream_lines(
                        stdout,
                        "build",
                        out_queue.clone(),
                    )));
                }
                if let Some(stderr) = child.stderr.take() {
                    readers.push(tokio::spawn(stream_lines(
                        stderr,
                        "stderr",
                        out_queue.clone(),
                    )));
                }
                let status = child.wait().await;
                for r in readers {
                    let _ = r.await;
                }
                status
            }
        };
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor, _c, _js| match out {
                Err(err) => editor.set_error(toolchain_hint(&build, &err.to_string())),
                Ok(status) => {
                    if status.success() {
                        // 构建成功了，但"要启动什么"未必知道：没有 program 时给一条可执行的提示，
                        // 而不是「产物不存在: 」（空名字，看不出该做什么）。
                        let Some(program) = program.as_deref().filter(|p| !p.is_empty()) else {
                            editor.set_error(
                                "构建完成，但没检测到要启动的产物；用 `:debug-start <模板> <可执行文件>` \
                                 指定，或在 .helix/launch.toml 里写 program",
                            );
                            return;
                        };
                        if !std::path::Path::new(program).exists() {
                            editor.set_error(format!(
                                "构建完成但产物不存在: {program}（检测到: {reason}）"
                            ));
                            return;
                        }
                        editor.set_status("构建完成");
                        if let Some(pending) = then {
                            editor.with_extension::<PendingLaunches, _>(|q| q.0.push(pending));
                            editor.set_status("构建完成，正在启动…");
                        }
                    } else {
                        editor.set_error(format!(
                            "{}；先看 Output（:debug-output）",
                            build_failure_text(&build, status)
                        ));
                    }
                }
            },
        ));
        Ok(call)
    });
    jobs.callback(job);
}
/// 起会话前要不要先构建。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BuildPolicy {
    /// 显式配置里写了 `build`（`.helix/launch.toml` / `.vscode/launch.json`）⇒ 每次都跑。
    /// 语义就是 preLaunchTask：用户写了构建命令，就是要它每次都跑。
    Always,
    /// 检测出来的 `build` ⇒ 只在产物缺失时跑。
    /// 为什么不能 `Always`：模板/检测的 `build` 是猜的（`make all`、`cmake --build …` 可能很慢），
    /// 不能因为按一下 `l` 就无谓地跑一遍。
    IfMissing,
}
impl BuildPolicy {
    /// 这次要不要先构建（`attach` 没有产物、没 `build` 都不构建）。
    fn wants_build(self, request: &str, program: Option<&str>, build: Option<&str>) -> bool {
        if request == "attach" || build.is_none() {
            return false;
        }
        match self {
            BuildPolicy::Always => true,
            BuildPolicy::IfMissing => program
                .map(|p| !std::path::Path::new(p).exists())
                .unwrap_or(false),
        }
    }
}
/// 按 VS Code 的 `console` 语义准备 launch 参数。
///
/// - 显式 `console` 最高优先级；否则用 adapter 的 `default_console`。
/// - lldb-dap <=20 只认 legacy `runInTerminal`，所以 integrated/external 终端时
///   补 `runInTerminal = true`；21+ 也会忽略多余字段。
/// - `internalConsole` 不补反向请求。
pub(super) fn prepare_launch_args(adapter: &DebugAdapterConfig, args: Value) -> Value {
    let Value::Object(mut obj) = args else {
        return args;
    };

    let explicit_console = obj
        .get("console")
        .and_then(Value::as_str)
        .map(str::to_string);
    let console = explicit_console
        .or_else(|| adapter.default_console.clone())
        .or_else(|| (adapter.name == "lldb-dap").then(|| "integratedTerminal".to_string()));
    let Some(console) = console else {
        return Value::Object(obj);
    };

    obj.insert("console".to_string(), Value::String(console.clone()));

    if adapter.name == "lldb-dap" && !obj.contains_key("runInTerminal") {
        match console.as_str() {
            "integratedTerminal" | "externalTerminal" => {
                obj.insert("runInTerminal".to_string(), Value::Bool(true));
            }
            "internalConsole" => {}
            _ => {}
        }
    }

    Value::Object(obj)
}
/// `attach` 不需要 `console`/`runInTerminal`；只有 launch 走默认终端准备。
pub(super) fn prepare_launch_args_for_request(
    request: &str,
    adapter: &DebugAdapterConfig,
    args: Value,
) -> Value {
    if request == "launch" {
        prepare_launch_args(adapter, args)
    } else {
        args
    }
}
/// 起会话的统一出口：按 `policy` 决定"先构建再启动"还是直接起。
#[allow(clippy::too_many_arguments)]
pub(super) fn launch_or_build(
    editor: &mut Editor,
    jobs: &mut Jobs,
    adapter: helix_core::syntax::config::DebugAdapterConfig,
    request: String,
    args: Value,
    socket: Option<std::net::SocketAddr>,
    build: Option<String>,
    policy: BuildPolicy,
    language: Option<String>,
) -> Result<(), anyhow::Error> {
    ensure_dap_trust(editor)?;
    let args = prepare_launch_args_for_request(&request, &adapter, args);
    let program = args
        .get("program")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if policy.wants_build(&request, program.as_deref(), build.as_deref()) {
        dap_build_run(
            editor,
            jobs,
            false,
            Some(PendingLaunch {
                adapter,
                request,
                args,
                socket,
                build: build.clone(),
                language: language.clone(),
            }),
            build,
        );
        return Ok(());
    }
    start_session_with(
        editor, jobs, adapter, request, args, socket, build, language,
    )
}
/// 启动一条配置；缺 `program` 时用检测结果补齐，产物不存在且有构建命令时**先构建再启动**。
///
/// 这就是"不用手填二进制"的主路径（设计 §3.3）。
/// 从当前配置快照里解析 compound 的子配置；缺项单独报错。
pub(super) fn resolve_compound_children(
    configs: &[dap_config::LaunchConfig],
    names: &[String],
) -> (Vec<dap_config::LaunchConfig>, Vec<String>) {
    let mut children = Vec::new();
    let mut failures = Vec::new();
    for name in names {
        match configs
            .iter()
            .find(|c| c.name == *name && c.source != dap_config::Source::Compound)
            .cloned()
        {
            Some(child) => children.push(child),
            None => failures.push(format!("找不到配置 {name:?}")),
        }
    }
    (children, failures)
}
/// 启动 VS Code `compounds` / `launch.toml [[compound]]`：按名字依次启动子配置。
pub(super) fn start_compound(
    cx: &mut compositor::Context,
    cfg: dap_config::LaunchConfig,
) -> Result<(), anyhow::Error> {
    ensure_dap_trust(cx.editor)?;
    let names: Vec<String> = cfg
        .args
        .get("configurations")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if names.is_empty() {
        bail!("compound {:?} 没有 configurations", cfg.name);
    }

    let (configs, warnings) = load_launch_configs_inner(cx.editor, true);
    if !warnings.is_empty() {
        cx.editor.set_error(warnings.join("; "));
    }

    let (children, mut failures) = resolve_compound_children(&configs, &names);
    for child in children {
        let name = child.name.clone();
        // 显式 launch 配置走和 `:debug-start <name>` 相同的 `Always` build 语义；
        // 语言模板仍走项目检测（`IfMissing`）。
        let result = if child.source == dap_config::Source::Lang {
            start_or_build(cx, child, None)
        } else {
            start_with_launch_config(cx, child, None)
        };
        if let Err(err) = result {
            failures.push(format!("{name}: {err}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        bail!("compound {:?} 启动失败: {}", cfg.name, failures.join("; "))
    }
}
pub fn start_or_build(
    cx: &mut compositor::Context,
    mut cfg: dap_config::LaunchConfig,
    socket: Option<std::net::SocketAddr>,
) -> Result<(), anyhow::Error> {
    ensure_dap_trust(cx.editor)?;
    if cfg.source == dap_config::Source::Compound {
        return start_compound(cx, cfg);
    }
    let Some((workspace, _lang)) = doc_ctx(cx.editor) else {
        bail!("没有工作区");
    };
    let file = current_doc_file(cx.editor);
    let detected = crate::dap_build::detect(file.as_deref(), &workspace, false);

    // ① 缺 program ⇒ 检测结果兜底（只对 launch；attach 不需要 program）
    if cfg.request != "attach" {
        let has_program = cfg
            .args
            .get("program")
            .and_then(|v| v.as_str())
            .is_some_and(|p| !p.is_empty());
        if !has_program {
            if let Some(program) = &detected.program {
                match cfg.args.as_object_mut() {
                    Some(obj) => {
                        obj.insert("program".into(), json!(program.to_string_lossy()));
                    }
                    None => cfg.args = json!({ "program": program.to_string_lossy() }),
                }
            }
        }
    }

    let build = cfg.build.clone().or_else(|| detected.build.clone());
    // ② 统一出口：产物缺失 + 有 build ⇒ 构建并启动
    let Some(debugger_cfg) = debugger_for(cx.editor, cfg.adapter.as_deref()) else {
        bail!(
            "配置 {:?} 找不到可用的调试适配器（type={:?}）；先给该语言配 [language.debugger]",
            cfg.name,
            cfg.adapter
        );
    };
    launch_or_build(
        cx.editor,
        cx.jobs,
        debugger_cfg,
        cfg.request,
        cfg.args,
        socket,
        build,
        BuildPolicy::IfMissing,
        cfg.language.clone(),
    )
}
/// 重启调试会话。
///
/// 两条路：
///
/// 1. **adapter 支持 DAP `restart`** ⇒ 直接发请求（最快，进程不换、断点确认不丢）；
/// 2. **不支持**（lldb-dap 就是 `supportsRestartRequest: false`）⇒ **客户端重启**：
///    用本编辑器记住的 `(adapter 配置, launch/attach, 参数, socket)` 开一个新会话，
///    旧会话随后 disconnect（`terminate_debuggee` 视能力）。多会话内核允许两者短暂并存，
///    断点表由新会话的 `initialized` 自动重放。
pub fn dap_restart(cx: &mut Context) {
    let Some(debugger) = cx.editor.debug_adapters.get_active_client() else {
        cx.editor.set_error("Debugger is not running");
        return;
    };
    let args = debugger.starting_request_args().cloned();
    let socket = debugger.socket;
    let adapter = debugger.config.clone();
    let language = debugger.language.clone();
    let kind = debugger.connection_type();
    let dap_restart_ok = debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_restart_request)
        .unwrap_or(false);

    // ① adapter 自己会重启
    if dap_restart_ok && args.is_some() {
        let request = debugger.restart();
        dap_callback(cx.jobs, request, |editor, _compositor, _resp: Value| {
            editor.set_status("Debugging session restarted")
        });
        return;
    }

    // ①' 记住过构建命令 ⇒ **先停旧会话，再"构建 + 启动"**。
    // 否则改了代码按 `r` 跑的还是旧二进制（`cargo build` 的产物没更新）。
    if let Some(build) = debugger.starting_build() {
        let old = cx
            .editor
            .debug_adapters
            .get_active_client()
            .map(|c| c.handle());
        if let Some(handle) = old {
            let job = Box::pin(async move {
                let _ = handle
                    .call::<dap::requests::Disconnect>(Some(dap::requests::DisconnectArguments {
                        restart: Some(false),
                        terminate_debuggee: Some(true),
                        suspend_debuggee: None,
                    }))
                    .await;
                let call: Callback = Callback::EditorCompositor(Box::new(
                    |_editor: &mut Editor, _compositor: &mut Compositor, _js| {},
                ));
                Ok(call)
            });
            cx.jobs.callback(job);
        }
        if let (Some(a), Some(ad), Some(kind)) = (args.clone(), adapter.clone(), kind) {
            let request = match kind {
                dap::ConnectionType::Launch => "launch",
                dap::ConnectionType::Attach => "attach",
            };
            cx.editor.set_status(format!("重启：先构建（{build}）…"));
            dap_build_run(
                cx.editor,
                cx.jobs,
                false,
                Some(PendingLaunch {
                    adapter: ad,
                    request: request.to_string(),
                    args: a,
                    socket,
                    build: Some(build.clone()),
                    language: language.clone(),
                }),
                Some(build),
            );
            return;
        }
    }

    // ② 客户端重启
    let (Some(args), Some(adapter), Some(kind)) = (args, adapter, kind) else {
        cx.editor.set_error(
            "无法重启：这条会话不是本编辑器起的（或没记住启动参数），用 :debug-start 重开",
        );
        return;
    };
    let request = match kind {
        dap::ConnectionType::Launch => "launch",
        dap::ConnectionType::Attach => "attach",
    };
    // 旧会话先留 handle：新会话起来之后再收尸，避免 terminate 的 terminated 事件抢在
    // 新会话的 stopped 之前清理旧的调试视图状态。
    let old = cx
        .editor
        .debug_adapters
        .get_active_client()
        .map(|c| c.handle());
    match start_session_with(
        cx.editor,
        cx.jobs,
        adapter,
        request.to_string(),
        args,
        socket,
        None, // 重启路径不带构建（要重建走上面 ①' 的分支）
        language,
    ) {
        Ok(()) => {
            cx.editor
                .set_status("重启中：新会话已启动（旧会话正在关闭）");
            if let Some(handle) = old {
                let job = Box::pin(async move {
                    let _ = handle
                        .call::<dap::requests::Disconnect>(Some(
                            dap::requests::DisconnectArguments {
                                restart: Some(false),
                                terminate_debuggee: Some(true),
                                suspend_debuggee: None,
                            },
                        ))
                        .await;
                    let call: Callback = Callback::EditorCompositor(Box::new(
                        |_editor: &mut Editor, _compositor: &mut Compositor, _js| {},
                    ));
                    Ok(call)
                });
                cx.jobs.callback(job);
            }
        }
        Err(err) => cx.editor.set_error(format!("重启失败: {err}")),
    }
}
pub(super) fn debug_parameter_prompt(
    completions: Vec<DebugConfigCompletion>,
    config_name: String,
    mut params: Vec<String>,
) -> Prompt {
    let completion = completions
        .get(params.len())
        .cloned()
        .unwrap_or_else(|| DebugConfigCompletion::Named("argument".into()));
    let field_type = if let DebugConfigCompletion::Advanced(cfg) = &completion {
        cfg.completion.as_deref().unwrap_or("")
    } else {
        ""
    };
    let name = match &completion {
        DebugConfigCompletion::Advanced(cfg) => cfg.name.as_deref().unwrap_or(field_type),
        DebugConfigCompletion::Named(name) => name.as_str(),
    };
    let default_val = match &completion {
        DebugConfigCompletion::Advanced(cfg) => cfg.default.as_deref().unwrap_or(""),
        _ => "",
    }
    .to_owned();

    let completer = match field_type {
        "filename" => |editor: &Editor, input: &str| {
            ui::completers::filename_with_git_ignore(editor, input, false)
        },
        "directory" => |editor: &Editor, input: &str| {
            ui::completers::directory_with_git_ignore(editor, input, false)
        },
        _ => ui::completers::none,
    };

    Prompt::new(
        format!("{}: ", name).into(),
        None,
        completer,
        move |cx, input: &str, event: PromptEvent| {
            if event != PromptEvent::Validate {
                return;
            }

            let mut value = input.to_owned();
            if value.is_empty() {
                value = default_val.clone();
            }
            params.push(value);

            if params.len() < completions.len() {
                let completions = completions.clone();
                let config_name = config_name.clone();
                let params = params.clone();
                let callback = Box::pin(async move {
                    let call: Callback = Callback::EditorCompositor(Box::new(
                        move |_editor, compositor, mut _js| {
                            let prompt = debug_parameter_prompt(completions, config_name, params);
                            compositor.push(Box::new(prompt));
                        },
                    ));
                    Ok(call)
                });
                cx.jobs.callback(callback);
            } else if let Err(err) = dap_start_impl(
                cx,
                Some(&config_name),
                None,
                Some(params.iter().map(|x| x.into()).collect()),
                false,
            ) {
                cx.editor.set_error(err.to_string());
            }
        },
    )
}
/// 把一个 stdout/stderr 逐行灌进流式通道（构建输出）。
pub(super) async fn stream_lines<R>(
    reader: R,
    category: &'static str,
    queue: crate::dap_output::DapOutputQueue,
) where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;
    let mut lines = tokio::io::BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        crate::dap_output::push(&queue, category, format!("[build] {line}"));
    }
}
#[cfg(test)]
mod compound_tests {
    use super::resolve_compound_children;
    use crate::dap_config::{LaunchConfig, Source};
    use serde_json::json;

    fn cfg(name: &str, source: Source) -> LaunchConfig {
        LaunchConfig {
            name: name.to_string(),
            request: "launch".to_string(),
            language: None,
            adapter: None,
            args: json!({}),
            build: None,
            source,
        }
    }

    #[test]
    fn resolves_named_children_and_reports_missing() {
        let configs = vec![
            cfg("server", Source::Toml),
            cfg("worker", Source::Json),
            cfg("all", Source::Compound),
        ];
        let names = vec!["server".into(), "worker".into(), "missing".into()];
        let (children, failures) = resolve_compound_children(&configs, &names);
        assert_eq!(
            children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["server", "worker"]
        );
        assert_eq!(failures.len(), 1);
        assert!(failures[0].contains("missing"));
        assert!(children.iter().all(|c| c.source != Source::Compound));
    }
}
#[cfg(test)]
mod launch_console_tests {
    use super::{prepare_launch_args, prepare_launch_args_for_request};
    use helix_core::syntax::config::DebugAdapterConfig;
    use serde_json::json;

    fn adapter(name: &str, default_console: Option<&str>) -> DebugAdapterConfig {
        DebugAdapterConfig {
            name: name.to_string(),
            transport: "stdio".to_string(),
            command: "x".to_string(),
            args: Vec::new(),
            port_arg: None,
            default_console: default_console.map(str::to_string),
            templates: Vec::new(),
            quirks: Default::default(),
        }
    }

    #[test]
    fn lldb_integrated_gets_legacy_run_in_terminal() {
        let args = prepare_launch_args(&adapter("lldb-dap", None), json!({"program": "a"}));
        assert_eq!(args["console"], "integratedTerminal");
        assert_eq!(args["runInTerminal"], true);
    }

    #[test]
    fn explicit_internal_console_wins_for_lldb() {
        let args = prepare_launch_args(
            &adapter("lldb-dap", Some("integratedTerminal")),
            json!({"program": "a", "console": "internalConsole"}),
        );
        assert_eq!(args["console"], "internalConsole");
        assert!(args.get("runInTerminal").is_none());
    }

    #[test]
    fn attach_does_not_get_launch_terminal_defaults() {
        let args = prepare_launch_args_for_request(
            "attach",
            &adapter("lldb-dap", Some("integratedTerminal")),
            json!({"pid": 1}),
        );
        assert!(args.get("console").is_none());
        assert!(args.get("runInTerminal").is_none());
    }

    #[test]
    fn non_lldb_is_not_forced_into_terminal() {
        let args = prepare_launch_args(&adapter("debugpy", None), json!({"program": "a"}));
        assert!(args.get("console").is_none());
        assert!(args.get("runInTerminal").is_none());
    }
}
#[cfg(test)]
mod build_tool_hint_tests {
    #[test]
    fn build_tool_hint_names_the_tool() {
        assert_eq!(
            super::build_tool("meson setup build && meson compile -C build"),
            "meson"
        );
        assert_eq!(super::build_tool("cargo build"), "cargo");
        let hint = super::toolchain_hint("meson compile -C build", "No such file or directory");
        assert!(hint.contains("meson"), "{hint}");
    }
}
#[cfg(all(test, unix))]
mod attach_process_tests {
    #[test]
    fn process_list_skips_self_and_sorts_by_name() {
        let list = super::list_processes().expect("ps 应可用");
        let me = std::process::id();
        assert!(
            !list.iter().any(|p| p.pid == me),
            "进程列表不应包含 hx 自身"
        );
        assert!(
            list.windows(2).all(|w| {
                let a = w[0].name.to_lowercase();
                let b = w[1].name.to_lowercase();
                a < b || (a == b && w[0].pid <= w[1].pid)
            }),
            "进程列表应按名字（同名按 PID）排序"
        );
    }

    #[test]
    fn parses_tasklist_csv_and_skips_system_and_self() {
        let text = concat!(
            "\"zeta.exe\",\"300\",\"Console\",\"1\",\"10,000 K\"\r\n",
            "\"Alpha.exe\",\"200\",\"Console\",\"1\",\"20,000 K\"\r\n",
            "\"System\",\"4\",\"Services\",\"0\",\"100 K\"\r\n",
            "\"hx.exe\",\"999\",\"Console\",\"1\",\"30,000 K\"\r\n",
            "\"broken line\r\n",
        );
        let list = super::parse_tasklist_csv(text, 999);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Alpha.exe");
        assert_eq!(list[0].pid, 200);
        assert_eq!(list[1].name, "zeta.exe");
        assert!(list.iter().all(|p| p.pid != 999), "应跳过自身");
        assert!(list.iter().all(|p| p.cmd.is_empty()), "tasklist 没有命令行");
    }
}
