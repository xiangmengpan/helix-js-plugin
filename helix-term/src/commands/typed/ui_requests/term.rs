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
    }: OpenTerminalReq,
) -> anyhow::Result<()> {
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
    // D-2:term-open 是唯一**从 UI 请求臂**发出的事件 ⇒ 有宿主时走泵入口
    if let Some(host) = js.as_mut() {
        host.emit_term_open(pty_id, &cmd);
    }
    if let Some(panel_id) = embed {
        job::dispatch_blocking(move |editor, compositor, js| {
            let host_state = js
                .as_deref()
                .map(|h| h.state_rc().clone())
                .or_else(|| crate::session_host::get(editor));
            let terminal = PluginTerminal::new(view_id, pty_id, size)
                .with_owner(owner)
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
        let host_state = js
            .as_deref()
            .map(|h| h.state_rc().clone())
            .or_else(|| crate::session_host::get(editor));
        let terminal = PluginTerminal::new(view_id, pty_id, size)
            .with_owner(owner)
            .with_host_state(host_state)
            .with_session_cache(editor);
        let (dir, first) = match side_enum {
            crate::ui::plugin_panel::PanelSide::Right => (SplitDir::H, false),
            crate::ui::plugin_panel::PanelSide::Left => (SplitDir::H, true),
            crate::ui::plugin_panel::PanelSide::Bottom => (SplitDir::V, false),
        };
        match at_target {
            // 缺省：切当前窗口（旧行为）
            None => {
                let _ = compositor.split_leaf_with_ratio(dir, first, size, Box::new(terminal), js);
            }
            // `at`：整窗 / 指定组 ⇒ 新终端跨满那个区域的宽或高
            Some(target) => {
                let _ = compositor.split_at_group(target, dir, first, size, Box::new(terminal), js);
            }
        }
    });
    Ok(())
}

pub(crate) fn handle_term_show(
    TermShowReq { view_id, visible }: TermShowReq,
) -> anyhow::Result<()> {
    job::dispatch_blocking(move |_editor, compositor, _js| {
        compositor.with_panel_with_terminal_mut(view_id, |panel| {
            panel.show_terminal(view_id, visible);
        });
    });
    Ok(())
}

pub(crate) fn handle_term_mode(TermModeReq { view_id, mode }: TermModeReq) -> anyhow::Result<()> {
    let Some(tm) = crate::ui::plugin_terminal::TermMode::from_str(&mode) else {
        bail!("set_terminal_mode: unknown mode '{mode}'");
    };
    job::dispatch_blocking(move |_editor, compositor, mut _js| {
        if compositor
            .with_terminal_mut(view_id, |term| term.set_mode(tm))
            .is_some()
        {
            // Floating：叶子浮动到视口中央浮窗（最上层）；其他模式取消浮动
            let leaf_id = compositor
                .layout_tree()
                .find_leaf_id::<crate::ui::plugin_terminal::PluginTerminal>(|t| {
                    t.view_id() == view_id
                });
            match (tm, leaf_id) {
                (crate::ui::plugin_terminal::TermMode::Floating, Some(id)) => {
                    compositor.set_float(id, _js.as_deref_mut());
                }
                _ => compositor.unfloat(_js),
            }
        }
    });
    Ok(())
}

pub(crate) fn handle_term_close(TermCloseReq { view_id }: TermCloseReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |_editor, compositor, mut _js| {
        // 嵌入终端没有独立 layout leaf：从 panel 摘掉，Drop 回收 pty。
        if let Some(detached) =
            compositor.with_panel_with_terminal_mut(view_id, |panel| panel.detach_terminal(view_id))
        {
            // 显式 drop：先回收 pty，再做布局缓存同步。
            drop(detached);
            compositor.set_layout_change_kind("close");
            compositor.sync_layout_cache(_js);
            return;
        }
        if let Some(id) = compositor
            .layout_tree()
            .find_leaf_id::<crate::ui::plugin_terminal::PluginTerminal>(|t| t.view_id() == view_id)
        {
            compositor.remove_leaf(id, _js.as_deref_mut());
            // 布局变更 ⇒ 同步 JS 快照并触发 layout-change(#47)。
            // 这一臂此前**漏了** sync ⇒ 关终端时 JS 侧快照会陈旧、layout-change 也不发 ✗
            // （与另 9 个臂对齐；关闭终端同样改变了布局）
            compositor.set_layout_change_kind("close");
            compositor.sync_layout_cache(_js);
        }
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
            .unwrap_or(false);
        compositor.with_terminal_mut(view_id, |terminal| terminal.feed(&chunk));
        // 隐藏的嵌入终端有输出 ⇒ 可能有 prompt/报错在等用户；由插件按需切回。
        // 普通终端叶子/已可见终端不发，避免事件噪声。
        if hidden {
            if let Some(st) = js.as_deref().map(|h| h.state_rc().clone()) {
                helix_js::emit_term_activity_in(&st, view_id);
            }
        }
    });
    Ok(())
}
