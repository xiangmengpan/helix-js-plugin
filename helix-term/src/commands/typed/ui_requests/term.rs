//! 终端请求(7 个 arm:打开/模式/关闭/清屏/保存/尺寸/喂数据)。
//!
//! 从 `typed.rs` 的 `apply_ui_requests` 拆出(G7):每个 arm 变成一个 handler,
//! 顶层只留分派。请求结构体的字段解构写在 handler 签名里,handler 体内是原 arm 的原文。

use super::*;

pub(crate) fn handle_open_terminal(
    js: &mut Option<&mut helix_js::host::JsHost>,
    OpenTerminalReq {
        view_id,
        pty_id,
        cmd,
        side,
        size,
        at,
        owner,
        embed,
        // Local plugins already spawned their pty; protocol workers route it
        // through the host pty bridge below. UI 侧只负责布局/挂载。
        argv,
        cwd,
        env,
        reuse_key,
    }: OpenTerminalReq,
) -> anyhow::Result<()> {
    // Validate every field before spawning a PTY so error paths never leave an
    // orphaned shell/PTY behind.
    // side 已在 JS 侧白名单校验，此处仅防御性映射（与 OpenPanel 同款）；
    // cmd 由 JS 侧 spawn 完成，这里只用于错误提示不真正执行
    match side.as_str() {
        "right" | "left" | "bottom" => {}
        other => bail!("open_terminal: unknown side '{other}'"),
    }
    if cmd.is_empty() {
        bail!("open_terminal: empty cmd");
    }
    let side_enum = match side.as_str() {
        "right" => crate::ui::plugin_panel::PanelSide::Right,
        "left" => crate::ui::plugin_panel::PanelSide::Left,
        _ => crate::ui::plugin_panel::PanelSide::Bottom,
    };
    // `at` 白名单：缺省/空 = 当前窗口；"root" = 整窗；数字 = 组（容器节点）id
    let at_target: Option<Option<u64>> = match at.as_deref() {
        None | Some("") | Some("active") => None,
        Some("root") => Some(None),
        Some(other) => match other.parse::<u64>() {
            Ok(id) => Some(Some(id)),
            Err(_) => {
                bail!("open_terminal: at must be 'root' or a numeric group id, got '{other}'")
            }
        },
    };
    // Local plugins already spawned their pty; protocol workers route the pty
    // here so the host terminal component can drive it with its own HostState.
    if let Some(host) = js.as_deref() {
        if let Err(error) = helix_js::ensure_terminal_pty_in(
            host.state(),
            view_id,
            pty_id,
            &cmd,
            argv.as_deref(),
            cwd.as_deref(),
            &env,
        ) {
            bail!("open_terminal: failed to start host pty: {error}");
        }
    }
    // D-2:term-open 是唯一**从 UI 请求臂**发出的事件 ⇒ 有宿主时走泵入口
    if let Some(host) = js.as_mut() {
        host.emit_term_open(pty_id, &cmd);
    }
    if let Some(panel_id) = embed {
        // 嵌入面板的终端不是布局叶子，不参与 reuse_key 槽位复用；key 仅随组件保存。
        job::dispatch_blocking(move |editor, compositor, js| {
            let host_state = js
                .as_deref()
                .map(|h| h.state_rc().clone())
                .or_else(|| crate::session_host::get(editor));
            let terminal = PluginTerminal::new(view_id, pty_id, size)
                .with_owner(owner)
                .with_cmd(cmd)
                .with_cwd(cwd)
                .with_reuse_key(reuse_key)
                .with_host_state(host_state)
                .with_session_cache(editor);
            let attached = compositor.with_panel_mut(panel_id, |panel| {
                panel.attach_terminal(terminal);
            });
            if attached.is_none() {
                // panel 已关/被替换：terminal 在这里 drop，Drop 会 kill pty，不留孤儿。
                editor.set_error(format!(
                    "open_terminal: panel {panel_id} not found; terminal closed"
                ));
            }
        });
        return Ok(());
    }
    job::dispatch_blocking(move |editor, compositor, js| {
        // 布局树：终端成为叶子
        use crate::ui::layout::SplitDir;
        use crate::ui::terminal_host::TerminalHost;
        let host_state = js
            .as_deref()
            .map(|h| h.state_rc().clone())
            .or_else(|| crate::session_host::get(editor));
        // 命中 reuse_key 时先记住目标叶子：先完成新 terminal 构造，再在同一叶子内替换，
        // 保留 leaf id、split ratio/位置与焦点；旧 component Drop 负责 kill 旧 pty。
        let reuse_is_dap = reuse_key.as_deref() == Some("dap");
        let normal_terminal = reuse_key.is_none();
        let reuse_leaf = reuse_key.as_deref().and_then(|key| {
            compositor
                .layout_tree()
                .find_terminal_leaf_by_reuse_key(key)
        });
        let terminal = PluginTerminal::new(view_id, pty_id, size)
            .with_owner(owner)
            .with_cmd(cmd)
            .with_cwd(cwd)
            .with_reuse_key(reuse_key)
            .with_host_state(host_state)
            .with_session_cache(editor);
        if let Some(leaf_id) = reuse_leaf {
            if !compositor.replace_terminal_leaf_component(leaf_id, Box::new(terminal), js) {
                editor.set_error(format!(
                    "open_terminal: failed to reuse terminal leaf {leaf_id}; terminal closed"
                ));
            } else if reuse_is_dap {
                crate::commands::dap::layout::sync_terminal_slot(editor, compositor);
            }
            return;
        }
        let mut terminal = Some(terminal);
        if normal_terminal {
            // 普通终端共享同一个 host pane：已存在 host 则挂进去并聚焦该叶子。
            let host_leaf = compositor
                .layout_tree()
                .find_leaf_id::<TerminalHost>(|_| true);
            if let Some(host_leaf) = host_leaf {
                let attached = compositor
                    .layout_tree()
                    .component_mut(host_leaf)
                    .and_then(|component| component.as_any_mut().downcast_mut::<TerminalHost>())
                    .is_some_and(|host| {
                        host.attach_terminal(terminal.take().expect("terminal available"));
                        true
                    });
                if attached {
                    compositor.focus_leaf(host_leaf, js);
                    return;
                }
            }
            // 仅有一个普通终端叶子时原地升级为 host（保留 leaf id/比例/位置/焦点），
            // 不 Drop 旧终端，避免迁移过程中误杀其 pty。
            let normal_leaf = {
                let tree = compositor.layout_tree();
                let mut normal = tree.leaf_ids().into_iter().filter(|leaf_id| {
                    tree.component(*leaf_id)
                        .and_then(|component| component.as_any().downcast_ref::<PluginTerminal>())
                        .is_some_and(|terminal| terminal.reuse_key().is_none())
                });
                match (normal.next(), normal.next()) {
                    (Some(leaf_id), None) => Some(leaf_id),
                    _ => None,
                }
            };
            if let Some(leaf_id) = normal_leaf {
                let old_component = compositor
                    .layout_tree()
                    .replace_leaf_component_preserve(leaf_id, Box::new(TerminalHost::new()));
                if let Some(old_component) = old_component {
                    let old_terminal = old_component
                        .as_boxed_any()
                        .downcast::<PluginTerminal>()
                        .expect("selected normal terminal leaf must be PluginTerminal");
                    let mut host = TerminalHost::new();
                    host.attach_terminal(*old_terminal);
                    host.attach_terminal(terminal.take().expect("terminal available"));
                    let _placeholder = compositor
                        .layout_tree()
                        .replace_leaf_component_preserve(leaf_id, Box::new(host));
                    compositor.focus_leaf(leaf_id, js);
                    return;
                }
            }
        }
        let terminal = terminal.expect("terminal still available");
        let (dir, first) = match side_enum {
            crate::ui::plugin_panel::PanelSide::Right => (SplitDir::H, false),
            crate::ui::plugin_panel::PanelSide::Left => (SplitDir::H, true),
            crate::ui::plugin_panel::PanelSide::Bottom => (SplitDir::V, false),
        };
        let placed = match at_target {
            // 缺省：切当前窗口（旧行为）
            None => compositor.split_leaf_with_ratio(dir, first, size, Box::new(terminal), js),
            // `at`：整窗 / 指定组 ⇒ 新终端跨满那个区域的宽或高
            Some(target) => {
                compositor.split_at_group(target, dir, first, size, Box::new(terminal), js)
            }
        };
        if placed.is_some() && reuse_is_dap {
            crate::commands::dap::layout::sync_terminal_slot(editor, compositor);
        }
    });
    Ok(())
}

pub(crate) fn handle_term_show(
    TermShowReq { view_id, visible }: TermShowReq,
) -> anyhow::Result<()> {
    job::dispatch_blocking(move |editor, compositor, js| {
        if compositor
            .with_panel_with_terminal_mut(view_id, |panel| {
                panel.show_terminal(view_id, visible);
            })
            .is_some()
        {
            return;
        }
        let Some(()) = compositor.with_host_with_terminal_mut(view_id, |host| {
            host.show_terminal(view_id, visible);
        }) else {
            return;
        };
        if visible {
            compositor.focus_terminal_by_view_id(editor, view_id, js);
        }
    });
    Ok(())
}

pub(crate) fn handle_term_close(TermCloseReq { view_id }: TermCloseReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |_editor, compositor, _js| {
        // 嵌入终端没有独立 layout leaf：从 panel 摘掉，Drop 回收 pty；
        // 叶子终端走 remove_leaf。两条路径都同步布局缓存与 layout-change。
        compositor.close_terminal_by_view_id(view_id, _js);
    });
    Ok(())
}

pub(crate) fn handle_term_clear(TermClearReq { view_id }: TermClearReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |_editor, compositor, mut _js| {
        compositor.with_terminal_mut(view_id, |term| term.clear());
    });
    Ok(())
}

pub(crate) fn handle_term_save(TermSaveReq { view_id, path }: TermSaveReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |editor, compositor, mut _js| {
        let Some(text) = compositor.with_terminal_mut(view_id, |term| term.full_text()) else {
            editor.set_error(format!("term_save: no terminal with view_id {view_id}"));
            return;
        };
        let path = if path.is_empty() {
            // 跨平台取 home:`HOME` 只在 Unix 有(Windows 是 `USERPROFILE`),直接读环境
            // 变量会在 Windows 上拼出 `/.cache/helix/…`。路径形状保持原样。
            helix_stdx::path::home_dir()
                .unwrap_or_default()
                .join(".cache/helix")
                .join(format!("term-{view_id}.log"))
                .to_string_lossy()
                .into_owned()
        } else {
            path
        };
        if let Some(parent) = std::path::Path::new(&path).parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&path, text) {
            Ok(()) => editor.set_status(format!("终端已保存到 {path}")),
            Err(e) => editor.set_error(format!("term_save: {e}")),
        }
    });
    Ok(())
}

pub(crate) fn handle_term_resize(
    TermResizeReq { view_id, size }: TermResizeReq,
) -> anyhow::Result<()> {
    job::dispatch_blocking(move |_editor, compositor, mut _js| {
        compositor.with_terminal_mut(view_id, |term| term.set_size(size));
    });
    Ok(())
}

pub(crate) fn handle_term_feed(TermFeedReq { view_id, chunk }: TermFeedReq) -> anyhow::Result<()> {
    // 按 view_id 找对应终端层喂进网格；层不存在（feed 早于层 push 的竞态）→ 丢弃。
    // find_where 按实例的 view_id 字段匹配，不在热路径上每次 leak 一个 id 字符串。
    // ⚠️ D-3(第一类:worker/通道) —— 这里是 `job::dispatch_blocking` 的
    // **Send 闭包**(喂网格发生在 job 里,可能不在主线程)⇒ `&mut JsHost`(!Send)
    // **不能**跨进来。所以 `term-title`(在 `feed` 里发)永久走 legacy 隐式解析:
    // 这不是"还没做",是这条边界的存在理由。
    job::dispatch_blocking(move |_editor, compositor, js| {
        let hidden = compositor
            .with_panel_with_terminal_mut(view_id, |panel| !panel.terminal_visible_for(view_id))
            .or_else(|| {
                compositor.with_host_with_terminal_mut(view_id, |host| {
                    !host.terminal_visible_for(view_id)
                })
            })
            .unwrap_or(false);
        compositor.with_terminal_mut(view_id, |terminal| terminal.feed(&chunk));
        // 隐藏的嵌入终端 / host 中非活动终端有输出 ⇒ 可能有 prompt/报错在等用户；
        // 普通终端叶子与当前可见终端不发，避免事件噪声。
        if hidden {
            if let Some(st) = js.as_deref().map(|h| h.state_rc().clone()) {
                helix_js::emit_term_activity_in(&st, view_id);
            }
        }
    });
    Ok(())
}
