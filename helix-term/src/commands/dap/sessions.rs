use super::breakpoints;
use super::dispatch::dap_callback;
use crate::commands::Context;
use crate::dap_config;
use crate::job::{Callback, Jobs};
use helix_dap::registry::DebugAdapterId;
use helix_dap::requests::{DisconnectArguments, TerminateArguments};
use helix_dap::{self as dap};
use helix_view::Editor;
use serde_json::{to_value, Value};
use std::path::PathBuf;

fn finish_session_request(
    jobs: &mut Jobs,
    call: impl std::future::Future<Output = helix_dap::Result<serde_json::Value>> + Send + 'static,
    id: Option<DebugAdapterId>,
    what: &'static str,
) {
    let callback = Box::pin(async move {
        let result = call.await;
        let call: Callback =
            Callback::EditorCompositor(Box::new(move |editor, _compositor, _js| {
                if let Err(err) = result {
                    editor.set_error(format!("{what} failed: {err}"));
                }
                teardown_session(editor, id);
            }));
        Ok(call)
    });
    jobs.callback(callback);
}

pub fn dap_terminate(cx: &mut Context) {
    cx.editor.set_status("Terminating debug session...");
    // 我们**主动**结束会话时，adapter 未必再回 `terminated` 事件（有的直接断连接）。
    // 所以这里自己发一条 `dap-terminated`：核心据此收起旧会话状态，
    // 核心据此关掉"本次会话打开的文档"。早先漏了 ⇒ 按 `T` 之后面板/多余 buffer 一直留着。
    // 注意顺序：`debugger!` 会拿走 `&mut`，所有只读查询都要在它之前做完。
    let active = cx.editor.debug_adapters.active_id();
    let Some(active) = active else {
        cx.editor.set_error("没有活动调试会话");
        return;
    };
    if let Some(public) = cx.editor.debug_adapters.public_id(active) {
        cx.editor.emit_dap_event(
            "dap-terminated",
            serde_json::json!({ "id": public, "restart": serde_json::Value::Null }),
        );
    }
    cx.editor.close_debug_opened_docs();
    let debugger = debugger!(cx.editor);

    if debugger
        .caps
        .as_ref()
        .is_some_and(|c| c.supports_terminate_request.unwrap_or_default())
    {
        let terminate_arguments = Some(TerminateArguments {
            restart: Some(false),
        });

        let request = debugger.terminate(terminate_arguments);
        finish_session_request(cx.jobs, request, Some(active), "terminate");
    } else {
        teardown_session(cx.editor, Some(active));
    }
}
/// `D` / `:debug-detach`：断开调试器，但**不终止被调试进程**（attach 场景）。
///
/// 与 `dap_terminate` 的区别只在 `terminateDebuggee: false`；会话本身仍从 registry 移除，
/// UI 走同一条 `dap-terminated` 收尾。
pub fn dap_detach(cx: &mut Context) {
    dap_detach_impl(cx.editor, cx.jobs);
}
/// `dap_detach` 的 editor/jobs 版：typed command（compositor::Context）与静态命令共用。
pub fn dap_detach_impl(editor: &mut Editor, jobs: &mut Jobs) {
    let active = match editor.debug_adapters.active_id() {
        Some(id) => id,
        None => {
            editor.set_status("没有活动调试会话");
            return;
        }
    };
    if let Some(public) = editor.debug_adapters.public_id(active) {
        editor.emit_dap_event(
            "dap-terminated",
            serde_json::json!({ "id": public, "restart": serde_json::Value::Null }),
        );
    }
    editor.close_debug_opened_docs();
    let Some(debugger) = editor.debug_adapters.get_client_mut(active) else {
        return;
    };
    let request = debugger.disconnect(Some(DisconnectArguments {
        restart: Some(false),
        terminate_debuggee: Some(false),
        suspend_debuggee: None,
    }));
    editor.set_status("Detached (process keeps running)");
    // detach 保留终端继续运行，但要清掉 DAP 固定槽位的 reuse_key：
    // 后续调试会话不应替换并杀掉这个 detached 进程。命令没有 compositor，排队到主循环处理。
    crate::job::dispatch_blocking(|editor, compositor, js| {
        crate::commands::dap::layout::on_detach_debug_session(editor, compositor, js);
    });
    finish_session_request(jobs, request, Some(active), "detach");
}
/// 结束一条会话后的统一收尾（`T` 与 Terminated 两条路径一致）。
pub(super) fn teardown_session(editor: &mut Editor, id: Option<DebugAdapterId>) {
    let public = id.and_then(|id| editor.debug_adapters.public_id(id));
    if let Some(id) = id {
        editor.debug_adapters.remove_client(id);
    } else {
        editor.debug_adapters.unset_active_client();
    }
    // 只清这个会话的回填；还有别的会话时它们的 ● 不该跟着变 ◯
    match public {
        Some(public) => {
            editor.breakpoints.invalidate_session(public);
        }
        None => {
            editor.breakpoints.invalidate_all();
        }
    }
    breakpoints::emit_breakpoints_changed(editor);
}
pub fn dap_enable_exceptions(cx: &mut Context) {
    let debugger = debugger!(cx.editor);

    let filters: Vec<String> = match &debugger.capabilities().exception_breakpoint_filters {
        Some(filters) => filters.iter().map(|f| f.filter.clone()).collect(),
        None => return,
    };

    let request = debugger.set_exception_breakpoints(filters.clone());
    if let Some(debugger) = cx.editor.debug_adapters.get_active_client_mut() {
        debugger.exception_filters = filters;
    }

    dap_callback(
        cx.jobs,
        request,
        |_editor, _compositor, _response: dap::requests::SetExceptionBreakpointsResponse| {
            // editor.set_error(format!("Failed to set up exception breakpoints: {}", e));
        },
    )
}
pub fn dap_disable_exceptions(cx: &mut Context) {
    let debugger = debugger!(cx.editor);

    let request = debugger.set_exception_breakpoints(Vec::new());
    if let Some(debugger) = cx.editor.debug_adapters.get_active_client_mut() {
        debugger.exception_filters.clear();
    }

    dap_callback(
        cx.jobs,
        request,
        |_editor, _compositor, _response: dap::requests::SetExceptionBreakpointsResponse| {
            // editor.set_error(format!("Failed to set up exception breakpoints: {}", e));
        },
    )
}
// ============================ `helix.dap.*` 的派发面 ============================

/// 从参数里取会话：显式 `id`（对外数字 id）优先，否则活动会话。
pub(super) fn dap_client_handle(
    editor: &Editor,
    params: &Value,
) -> Result<helix_dap::DapHandle, String> {
    let registry = &editor.debug_adapters;
    let id = match params.get("id").and_then(|v| v.as_u64()) {
        Some(public) => registry
            .by_public_id(public)
            .ok_or_else(|| format!("没有 id={public} 的调试会话")),
        None => registry
            .active_id()
            .ok_or_else(|| "没有活动调试会话（先 helix.dap.launch 或 :debug-start）".to_string()),
    }?;
    registry
        .get_client(id)
        .map(|c| c.handle())
        .ok_or_else(|| "调试会话还没就绪（adapter 启动中）".to_string())
}
/// 当前文档上下文：`(workspace, language)`。没有文档/焦点时 `None`（快照退化成空列表）。
/// 当前缓冲的文件路径（检测项目类型用）。
pub(super) fn current_doc_file(editor: &Editor) -> Option<PathBuf> {
    let view = editor.views.try_get(editor.views.focus)?;
    editor
        .documents
        .get(&view.doc)
        .and_then(|d| d.path().map(ToOwned::to_owned))
}
pub(super) fn doc_ctx(editor: &Editor) -> Option<(PathBuf, Option<String>)> {
    let view = editor.views.try_get(editor.views.focus)?;
    let doc = editor.documents.get(&view.doc)?;
    Some((
        doc.workspace_root().to_path_buf(),
        doc.language_name().map(str::to_string),
    ))
}
/// `dap_configs_json` 的缓存指纹：工作区 + 语言 + 两个配置文件的 mtime。
///
/// 为什么需要缓存：`refresh_dap_snapshots` 在 `pump_term_events` 里**每帧**跑，而配置快照要
/// 读 + 解析两个磁盘文件。每帧两次 `open`+`parse` 是纯白烧（且每次都要重新分配一堆 String）。
/// 用 mtime 做钥匙：内容没变就复用（两次 `stat` 是微秒级，且不分配）。
#[derive(PartialEq, Eq, Clone)]
pub(super) struct ConfigsFingerprint {
    pub(super) workspace: PathBuf,
    pub(super) language: Option<String>,
    pub(super) toml: Option<std::time::SystemTime>,
    pub(super) json: Option<std::time::SystemTime>,
}
/// 会话级 DAP 配置快照缓存（挂在 `Editor` 扩展槽里）。
#[derive(Default)]
pub(super) struct DapConfigsCache(pub(super) Option<(ConfigsFingerprint, String)>);
pub(super) fn file_mtime(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}
/// 读三级启动配置（`launch.toml` → `launch.json` → `languages.toml` 模板）。
///
/// 返回 `(配置列表, 告警)`。告警**只在用户主动开 Picker / 起会话时**显示 —— 这个函数也会被
/// 每帧的快照刷新调用，每帧弹告警等于刷屏。
pub fn load_launch_configs(editor: &Editor) -> (Vec<dap_config::LaunchConfig>, Vec<String>) {
    load_launch_configs_inner(editor, false)
}
/// compounds 可以跨语言引用配置，因此查找子配置时不按当前文档语言过滤。
pub(super) fn load_launch_configs_inner(
    editor: &Editor,
    all_languages: bool,
) -> (Vec<dap_config::LaunchConfig>, Vec<String>) {
    let Some((workspace, language)) = doc_ctx(editor) else {
        return (Vec::new(), Vec::new());
    };
    let language = if all_languages { None } else { language };
    let Some(view) = editor.views.try_get(editor.views.focus) else {
        return (Vec::new(), Vec::new());
    };
    let Some(doc) = editor.documents.get(&view.doc) else {
        return (Vec::new(), Vec::new());
    };
    let file = doc.path().map(ToOwned::to_owned);
    let templates: Vec<dap_config::LangTemplate> = doc
        .language_config()
        .and_then(|c| c.debugger.as_ref())
        .map(|d| {
            d.templates
                .iter()
                .map(|t| dap_config::LangTemplate {
                    name: t.name.clone(),
                    request: t.request.clone(),
                    args: to_value(&t.args).unwrap_or(Value::Null),
                })
                .collect()
        })
        .unwrap_or_default();
    // 检测项目类型：`${cargoBin}` / `${cargoProfile}` 靠它，`build` 缺省也靠它
    let detected = crate::dap_build::detect(file.as_deref(), &workspace, false);
    let ctx = dap_config::VarCtx {
        workspace: workspace.clone(),
        file: file.clone(),
        cwd: std::env::current_dir().unwrap_or_else(|_| workspace.clone()),
        cargo_bin: detected
            .program
            .as_ref()
            .filter(|_| detected.reason.starts_with("Cargo.toml"))
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned()),
        cargo_profile: "debug".to_string(),
        program: None,
    };
    dap_config::load(&workspace, language.as_deref(), &templates, &ctx)
}
/// 按 `type`（= adapter 名）找 `[language.debugger]`：先看当前文档，再全语言搜。
///
/// `launch.json` 的 `type` 是 adapter 名（`lldb-dap` / `codelldb`），与"当前文档的语言"未必
/// 一致（比如在 `main.rs` 里跑一条 `type: "codelldb"` 的配置）。
/// 找 `dapDebugServer.js`（js-debug 的 DAP 入口）的常见安装位置。
///
/// 为什么要这个:javascript 的 `[language.debugger]` 模板**不带 command**（adapter 不随
/// 编辑器分发），早先报「Command not provided」。这里按常见位置探测，探测到就等于
/// node 也零配置了；探测不到仍旧给"怎么配"的提示。
pub(super) fn find_js_debug_server() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    find_js_debug_server_in(&home)
}
/// 同上，但显式给 home（单测用，避免改进程级 HOME）。
pub(super) fn find_js_debug_server_in(home: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut roots = vec![
        home.join(".vscode/extensions"),
        home.join(".vscode-server/extensions"),
        home.join(".vscode-insiders/extensions"),
    ];
    roots.push(home.join("vscode-js-debug")); // 手动 git clone 的常见位置
    for root in roots {
        // `vscode-js-debug` checkout：直接 src/dapDebugServer.js
        let direct = root.join("src/dapDebugServer.js");
        if direct.is_file() {
            return Some(direct);
        }
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut best: Option<(std::path::PathBuf, std::time::SystemTime)> = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("ms-vscode.js-debug") {
                continue;
            }
            let candidate = entry.path().join("src/dapDebugServer.js");
            if !candidate.is_file() {
                continue;
            }
            // 多版本并存时取"最近修改"的那个
            let mtime = candidate
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            if best.as_ref().map(|(_, t)| mtime > *t).unwrap_or(true) {
                best = Some((candidate, mtime));
            }
        }
        if let Some((path, _)) = best {
            return Some(path);
        }
    }
    None
}
/// 给"没配 command"的 adapter 填上探测到的启动命令（目前只有 js-debug-dap）。
pub(super) fn fill_missing_command(
    mut cfg: helix_core::syntax::config::DebugAdapterConfig,
) -> helix_core::syntax::config::DebugAdapterConfig {
    if !cfg.command.is_empty() {
        return cfg;
    }
    if cfg.name == "js-debug-dap" {
        if let Some(server) = find_js_debug_server() {
            cfg.command = "node".to_string();
            cfg.args = vec![server.to_string_lossy().into_owned()];
        }
    }
    cfg
}
pub(super) fn debugger_for(
    editor: &Editor,
    adapter: Option<&str>,
) -> Option<helix_core::syntax::config::DebugAdapterConfig> {
    let current = editor
        .documents
        .get(&editor.views.try_get(editor.views.focus)?.doc)
        .and_then(|d| d.language_config())
        .and_then(|c| c.debugger.clone());
    let Some(want) = adapter else {
        return current.map(fill_missing_command);
    };
    if current.as_ref().is_some_and(|c| c.name == want) {
        return current.map(fill_missing_command);
    }
    let loader = editor.syn_loader.load();
    let found = loader
        .language_configs()
        .filter_map(|cfg| cfg.debugger.clone())
        .find(|d| d.name == want);
    found.or(current).map(fill_missing_command)
}
#[cfg(test)]
mod js_debug_probe_tests {
    use super::find_js_debug_server_in;

    /// 按 VS Code 扩展目录结构探测；多版本取最近修改。
    #[test]
    fn finds_dap_debug_server_in_vscode_extensions() {
        let root = std::env::temp_dir().join(format!("hx-jsdebug-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ext = root.join(".vscode/extensions/ms-vscode.js-debug-9.9.9/src");
        std::fs::create_dir_all(&ext).unwrap();
        let server = ext.join("dapDebugServer.js");
        std::fs::write(&server, "// fake").unwrap();

        let got = find_js_debug_server_in(&root).expect("应探测到 dapDebugServer.js");
        assert_eq!(got, server);

        // 没有扩展目录 ⇒ None（不 panic）
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(find_js_debug_server_in(&empty).is_none());

        let _ = std::fs::remove_dir_all(&root);
    }
}
