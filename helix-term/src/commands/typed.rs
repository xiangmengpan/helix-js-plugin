use std::fmt::Write;
use std::io::BufReader;
use std::ops::{self, Deref};
use std::sync::Mutex;

use crate::job::Job;

use super::*;

use crate::ui::plugin_terminal::PluginTerminal;
use helix_core::command_line::{Args, Flag, Signature, Token, TokenKind};

/// 从指定宿主取走 UI 请求队列（无宿主 ⇒ 空队列）。
pub(crate) fn take_ui_requests_for(
    js: Option<&helix_js::host::JsHost>,
) -> Vec<helix_js::UiRequest> {
    js.map(|host| helix_js::take_ui_requests_in(host.state()))
        .unwrap_or_default()
}

/// 从指定宿主取走 echo 消息队列（无宿主 ⇒ 空队列）。
pub(crate) fn take_messages_for(js: Option<&helix_js::host::JsHost>) -> Vec<String> {
    js.map(|host| helix_js::take_messages_in(host.state()))
        .unwrap_or_default()
}
use helix_core::fuzzy::fuzzy_match;
use helix_core::indent::MAX_INDENT;
use helix_core::line_ending;
use helix_js::CommandContext;
use helix_js::{
    CacheLayoutReq, CloseLeafReq, ClosePanelReq, ClosePopupReq, EqualizeLeafReq, FocusBufferReq,
    FocusLeafDirReq, FocusLeafReq, FocusPanelReq, LayoutFixReq, MapKeyReq, MinimizeLeafReq,
    MoveBufferReq, MovePanelReq, OpenBufferLeafReq, OpenFileReq, OpenPanelReq, OpenPickerReq,
    OpenPopupReq, OpenScratchFileReq, OpenTerminalReq, PaneEmbedReq, PaneFloatReq, PaneMoveIntoReq,
    PanePinReq, PaneRaiseReq, ResizeLeafDirReq, ResizeLeafReq, ServerListRowsReq, ServerOpReq,
    ServerTaskReq, SetReadonlyReq, SetRegisterReq, SetThemeReq, SplitLeafReq, StackActivateReq,
    StackCreateReq, StackRemoveReq, SwapLeafDirReq, SwapLeavesReq, TermClearReq, TermCloseReq,
    TermFeedReq, TermResizeReq, TermSaveReq, TermShowReq, ZoomLeafReq,
};
use helix_stdx::path::home_dir;
use helix_view::document::{read_to_string, DEFAULT_LANGUAGE_NAME};
use helix_view::editor::{CloseError, ConfigEvent};
use helix_view::expansion;
use serde_json::Value;
use ui::completers::{self, Completer};

/// 当前生效主题快照（get_style/theme_info 查询用；:theme/apply_theme_overrides 更新）。
/// 进程级静态 + 多 app 并行（integration 测试）会互相覆盖——真实环境单 app 正确；
/// 测试里样式值的精确断言走 app 局部的 editor.theme，不依赖此快照。
static CURRENT_THEME: Mutex<Option<helix_view::theme::Theme>> = Mutex::new(None);

/// 当前主题快照（sync_theme_snapshot 维护）；未同步过 → None。
/// 渲染钩子（如补全行自定义）在无 Editor 上下文处解析 scope 用。
pub(crate) fn current_theme_snapshot() -> Option<helix_view::theme::Theme> {
    CURRENT_THEME.lock().expect("theme snapshot lock").clone()
}

/// 可用主题名列表（list_themes 用；初始化时从 loader 扫描）
static AVAILABLE_THEMES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 把当前主题同步进快照 + 注册 JS 查询回调（get_style/theme_info）
pub(crate) fn sync_theme_snapshot(editor: &Editor) {
    *CURRENT_THEME.lock().expect("theme snapshot lock") = Some(editor.theme.clone());
    if AVAILABLE_THEMES.lock().expect("themes lock").is_empty() {
        *AVAILABLE_THEMES.lock().expect("themes lock") = editor.theme_loader.names();
    }
    let Some(st) = crate::session_host::get(editor) else {
        return;
    };
    helix_js::bump_theme_revision_in(&st);
    // 回调**捕获这个 app 的主题**（`Rc<Theme>`），不读进程级 `CURRENT_THEME`：
    // 集成测试并行跑多个 app 时，读全局等于读到别人的主题（`get_style` 时对时错）。
    // 回调装在**本会话宿主**里，每 app 一份。
    let theme = std::rc::Rc::new(editor.theme.clone());
    {
        let theme = theme.clone();
        helix_js::set_theme_style_cb_in(
            &st,
            Box::new(move |scope| {
                let st = theme.get(scope);
                Some(helix_js::StyleInfo {
                    fg: st.fg.and_then(color_to_hex),
                    bg: st.bg.and_then(color_to_hex),
                    modifiers: style_modifiers(&st),
                })
            }),
        );
    }
    {
        let name = theme.name().to_string();
        let themes = AVAILABLE_THEMES.lock().expect("themes lock").clone();
        helix_js::set_theme_info_cb_in(&st, Box::new(move || (name.clone(), themes.clone())));
    }
}

/// Color → hex 字符串（named/Reset → None）
fn color_to_hex(c: helix_view::graphics::Color) -> Option<String> {
    match c {
        helix_view::graphics::Color::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
        _ => None,
    }
}

/// Style 的 modifiers → 名字数组（tui bitflag 子集）
fn style_modifiers(st: &helix_view::graphics::Style) -> Vec<String> {
    use helix_view::graphics::Modifier;
    let mut out = Vec::new();
    if st.add_modifier.contains(Modifier::BOLD) {
        out.push("bold".into());
    }
    if st.add_modifier.contains(Modifier::DIM) {
        out.push("dim".into());
    }
    if st.add_modifier.contains(Modifier::ITALIC) {
        out.push("italic".into());
    }
    if st.underline_style.is_some() {
        out.push("underline".into());
    }
    if st.add_modifier.contains(Modifier::REVERSED) {
        out.push("reversed".into());
    }
    if st.add_modifier.contains(Modifier::CROSSED_OUT) {
        out.push("strikethrough".into());
    }
    if st.underline_style.is_some() {
        out.push("underline".into());
    }
    out
}

/// 覆盖集 → toml 值 `{ scope: { fg?, bg?, modifiers? } }`（merge_themes 的 child 形状）
fn theme_overrides_value(overrides: &HashMap<String, helix_js::StyleOverride>) -> toml::Value {
    let mut map = toml::map::Map::new();
    for (scope, style) in overrides {
        let mut s = toml::map::Map::new();
        if let Some(fg) = &style.fg {
            s.insert("fg".to_string(), toml::Value::String(fg.clone()));
        }
        if let Some(bg) = &style.bg {
            s.insert("bg".to_string(), toml::Value::String(bg.clone()));
        }
        if !style.modifiers.is_empty() {
            let mods: Vec<toml::Value> = style
                .modifiers
                .iter()
                .map(|m| toml::Value::String(m.clone()))
                .collect();
            s.insert("modifiers".to_string(), toml::Value::Array(mods));
        }
        map.insert(scope.clone(), toml::Value::Table(s));
    }
    toml::Value::Table(map)
}

/// 把插件覆盖集合并进基准主题并应用（None/空 → 还原基准）。
/// 走 Editor::set_theme：更新 syn_loader scope 集（新 scope 高亮索引）、
/// 刷新并广播 ConfigEvent::ThemeChanged（终端背景）与 ui.selection 校验。
pub(crate) fn apply_theme_overrides(
    editor: &mut Editor,
    overrides: Option<&HashMap<String, helix_js::StyleOverride>>,
) {
    // 基准从当前主题名现场加载（app 局部，避免全局静态在多 app 并行时互相覆盖）；
    // load_resolved 特判 default/base16_default，含 inherits 的主题解析父样式。
    let name = editor.theme.name().to_string();
    let base = editor
        .theme_loader
        .load_resolved(&name)
        .unwrap_or_else(|_| helix_view::theme::DEFAULT_THEME_DATA.clone());
    let merged = match overrides {
        Some(ov) if !ov.is_empty() => editor
            .theme_loader
            .merge_themes(base, theme_overrides_value(ov)),
        _ => base,
    };
    let mut theme = helix_view::theme::Theme::from(merged);
    // Theme::from(toml) 不保留名字：补回基准名（current_theme 查询依赖）
    theme.set_name(&name);
    let _ = editor.set_theme(theme);
    sync_theme_snapshot(editor);
    emit_plugin_event(editor, "theme-change", None);
}

#[derive(Clone)]
pub struct TypableCommand {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub doc: &'static str,
    // params, flags, helper, completer
    pub fun: fn(&mut compositor::Context, Args, PromptEvent) -> anyhow::Result<()>,
    /// What completion methods, if any, does this command have?
    pub completer: CommandCompleter,
    pub signature: Signature,
}

#[derive(Clone)]
pub struct CommandCompleter {
    // Arguments with specific completion methods based on their position.
    positional_args: &'static [Completer],

    // All remaining arguments will use this completion method, if set.
    var_args: Completer,
}

impl CommandCompleter {
    const fn none() -> Self {
        Self {
            positional_args: &[],
            var_args: completers::none,
        }
    }

    const fn positional(completers: &'static [Completer]) -> Self {
        Self {
            positional_args: completers,
            var_args: completers::none,
        }
    }

    const fn all(completer: Completer) -> Self {
        Self {
            positional_args: &[],
            var_args: completer,
        }
    }

    fn for_argument_number(&self, n: usize) -> &Completer {
        match self.positional_args.get(n) {
            Some(completer) => completer,
            _ => &self.var_args,
        }
    }
}

fn exit(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    if doc!(cx.editor).is_modified() {
        write_impl(
            cx,
            args.first(),
            WriteOptions {
                force: false,
                auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
                code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
            },
        )?;
    }
    cx.block_try_flush_writes()?;
    quit(cx, Args::default(), event)
}

fn force_exit(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    if doc!(cx.editor).is_modified() {
        write_impl(
            cx,
            args.first(),
            WriteOptions {
                force: true,
                auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
                code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
            },
        )?;
    }
    cx.block_try_flush_writes()?;
    quit(cx, Args::default(), event)
}

fn quit(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    log::debug!("quitting...");

    if event != PromptEvent::Validate {
        return Ok(());
    }

    // last view and we have unsaved changes
    if cx.editor.views.views().count() == 1 {
        buffers_remaining_impl(cx.editor)?
    }

    cx.block_try_flush_writes()?;
    // JS 插件 buffer-close 钩子（quit/force_quit 都汇聚到这里；
    // 文档在此刻仍是当前文档，序列化上下文有效）
    emit_plugin_event_with(cx.js.as_deref_mut(), cx.editor, "buffer-close", None);
    let view_id = view!(cx.editor).id;
    if let Err(orphans) = cx.editor.remove_view_and_reclaim_for_quit(view_id, false) {
        let names: Vec<String> = orphans
            .modified
            .iter()
            .map(|(_, name)| name.clone())
            .collect();
        bail!(
            "{} unsaved buffer{} remaining: {:?}",
            names.len(),
            if names.len() == 1 { "" } else { "s" },
            names,
        );
    }

    Ok(())
}

fn force_quit(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    cx.block_try_flush_writes()?;
    // force_quit 不保存直接关：钩子同样先于 close 触发
    emit_plugin_event_with(cx.js.as_deref_mut(), cx.editor, "buffer-close", None);
    let view_id = view!(cx.editor).id;
    let _ = cx.editor.remove_view_and_reclaim_for_quit(view_id, true);

    Ok(())
}

fn open(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    open_impl(cx, args, Action::Replace)
}

fn open_impl(cx: &mut compositor::Context, args: Args, action: Action) -> anyhow::Result<()> {
    // 叶=窗口:分裂动作 → 每个文件开新叶(dispatch 到 compositor);目录仍开 picker(默认 Replace)
    if matches!(action, Action::VerticalSplit | Action::HorizontalSplit) {
        for arg in args {
            let (path, _pos) = crate::args::parse_file(&arg);
            let path = helix_stdx::path::expand_tilde(path);
            if let Ok(true) = std::fs::canonicalize(&path).map(|p| p.is_dir()) {
                let path2 = path.clone();
                let callback = async move {
                    let call: job::Callback = job::Callback::EditorCompositor(Box::new(
                        move |editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                            let picker = ui::file_picker(editor, path2.into())
                                .with_default_action(Action::Replace);
                            compositor.push(Box::new(overlaid(picker)));
                        },
                    ));
                    Ok(call)
                };
                cx.jobs.callback(callback);
            } else {
                let dir = if matches!(action, Action::VerticalSplit) {
                    crate::ui::layout::SplitDir::H
                } else {
                    crate::ui::layout::SplitDir::V
                };
                crate::job::dispatch_blocking(move |editor, compositor, mut _js| {
                    compositor.open_doc_in_new_leaf(editor, path.into_owned(), dir, false);
                });
            }
        }
        return Ok(());
    }
    for arg in args {
        let (path, pos) = crate::args::parse_file(&arg);
        let path = helix_stdx::path::expand_tilde(path);
        // If the path is a directory, open a file picker on that directory and update the status
        // message
        if let Ok(true) = std::fs::canonicalize(&path).map(|p| p.is_dir()) {
            let callback = async move {
                let call: job::Callback = job::Callback::EditorCompositor(Box::new(
                    move |editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                        let picker =
                            ui::file_picker(editor, path.into_owned()).with_default_action(action);
                        compositor.push(Box::new(overlaid(picker)));
                    },
                ));
                Ok(call)
            };
            cx.jobs.callback(callback);
        } else {
            // Otherwise, just open the file
            let _ = cx.editor.open(&path, action)?;
            let (view, doc) = current!(cx.editor);
            let pos = Selection::point(pos_at_coords(doc.text().slice(..), pos, true));
            doc.set_selection(view.id, pos);
            // does not affect opening a buffer without pos
            align_view(doc, view, Align::Center);
            // JS 插件 buffer-open 钩子（仅 :open/:o 命令路径；file picker 选择文件
            // 走 ui/mod.rs 直接调 editor.open，不经此处，不触发）
            emit_plugin_event_with(cx.js.as_deref_mut(), cx.editor, "buffer-open", None);
        }
    }
    Ok(())
}

fn buffer_close_by_ids_impl(
    cx: &mut compositor::Context,
    doc_ids: &[DocumentId],
    force: bool,
) -> anyhow::Result<()> {
    cx.block_try_flush_writes()?;

    let (modified_ids, modified_names): (Vec<_>, Vec<_>) = doc_ids
        .iter()
        .filter_map(|&doc_id| {
            if let Err(CloseError::BufferModified(name)) = cx.editor.close_document(doc_id, force) {
                Some((doc_id, name))
            } else {
                None
            }
        })
        .unzip();

    // `:buffer-close-global` 只关 Document；布局树里的 BufferLeaf 由渲染前的
    // `prune_stale_buffer_contents` 统一回收（见 Application::render）。

    if let Some(first) = modified_ids.first() {
        let current = doc!(cx.editor);
        // If the current document is unmodified, and there are modified
        // documents, switch focus to the first modified doc.
        if !modified_ids.contains(&current.id()) {
            cx.editor.switch(*first, Action::Replace);
        }
        bail!(
            "{} unsaved buffer{} remaining: {:?}",
            modified_names.len(),
            if modified_names.len() == 1 { "" } else { "s" },
            modified_names,
        );
    }

    Ok(())
}

/// 当前 pane 局部关闭：只从活动 view 的 `pane_buffers` 移除目标；
/// 仍被其他 pane 列表引用的 doc 保持打开，最后引用才真正关闭 Document。
fn buffer_close_in_pane_by_ids_impl(
    cx: &mut compositor::Context,
    doc_ids: &[DocumentId],
    force: bool,
) -> anyhow::Result<usize> {
    // Queueing `:w!` then `:buffer-close` must let pending saves settle before the
    // modified check, matching the old global-close path.
    cx.block_try_flush_writes()?;
    let view_id = view!(cx.editor).id;
    let Some(view) = cx.editor.views.try_get(view_id) else {
        return Ok(0);
    };
    let pane_ids = view.pane_buffers.clone();
    let mut targets: Vec<DocumentId> = Vec::new();
    for &doc_id in doc_ids {
        if !cx.editor.documents.contains_key(&doc_id) {
            continue;
        }
        if pane_ids.contains(&doc_id) && !targets.contains(&doc_id) {
            targets.push(doc_id);
        }
    }
    if targets.is_empty() {
        if !doc_ids.is_empty() {
            cx.editor
                .set_error("buffer is not in the current pane".to_string());
        }
        return Ok(0);
    }

    let mut modified_ids = Vec::new();
    let mut modified_names = Vec::new();
    let mut closed = 0usize;

    for doc_id in targets {
        let referenced_elsewhere = cx
            .editor
            .views
            .views()
            .any(|(v, _)| v.id != view_id && v.pane_buffers.contains(&doc_id));
        let modified = cx
            .editor
            .document(doc_id)
            .map(|doc| doc.is_modified())
            .unwrap_or(false);
        if !referenced_elsewhere && modified && !force {
            let name = cx
                .editor
                .document(doc_id)
                .map(|doc| doc.display_name().into_owned())
                .unwrap_or_default();
            modified_ids.push(doc_id);
            modified_names.push(name);
            continue;
        }
        if !cx.editor.remove_doc_from_view_pane(view_id, doc_id) {
            continue;
        }
        closed += 1;
        if !cx.editor.doc_referenced_by_any_pane(doc_id) {
            if let Err(CloseError::BufferModified(name)) = cx.editor.close_document(doc_id, force) {
                modified_ids.push(doc_id);
                modified_names.push(name);
            }
        }
    }

    if !modified_ids.is_empty() {
        cx.block_try_flush_writes()?;
        bail!(
            "{} unsaved buffer{} remaining: {:?}",
            modified_names.len(),
            if modified_names.len() == 1 { "" } else { "s" },
            modified_names,
        );
    }

    Ok(closed)
}

fn buffer_gather_paths_impl(editor: &mut Editor, args: Args) -> Vec<DocumentId> {
    // No arguments implies current document
    if args.is_empty() {
        let doc_id = view!(editor).doc;
        return vec![doc_id];
    }

    let mut nonexistent_buffers = vec![];
    let mut document_ids = vec![];
    for arg in args {
        let doc_id = editor.documents().find_map(|doc| {
            let arg_path = Some(Path::new(arg.as_ref()));
            if doc.path() == arg_path || doc.relative_path() == arg_path {
                Some(doc.id())
            } else {
                None
            }
        });

        match doc_id {
            Some(doc_id) => document_ids.push(doc_id),
            None => nonexistent_buffers.push(format!("'{}'", arg)),
        }
    }

    if !nonexistent_buffers.is_empty() {
        editor.set_error(format!(
            "cannot close non-existent buffers: {}",
            nonexistent_buffers.join(", ")
        ));
    }

    document_ids
}

fn buffer_close(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let document_ids = buffer_gather_paths_impl(cx.editor, args);
    let _ = buffer_close_in_pane_by_ids_impl(cx, &document_ids, false)?;
    Ok(())
}

fn force_buffer_close(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let document_ids = buffer_gather_paths_impl(cx.editor, args);
    let _ = buffer_close_in_pane_by_ids_impl(cx, &document_ids, true)?;
    Ok(())
}

fn buffer_close_global(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let document_ids = buffer_gather_paths_impl(cx.editor, args);
    buffer_close_by_ids_impl(cx, &document_ids, false)
}

fn force_buffer_close_global(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let document_ids = buffer_gather_paths_impl(cx.editor, args);
    buffer_close_by_ids_impl(cx, &document_ids, true)
}

fn buffer_gather_others_impl(editor: &mut Editor, skip_visible: bool) -> Vec<DocumentId> {
    let view_id = editor.views.focus;
    let Some(view) = editor.views.try_get(view_id) else {
        return Vec::new();
    };
    let current_document = view.doc;
    let pane_ids = view.pane_buffers.clone();
    let visible_document_ids: HashSet<DocumentId> = if skip_visible {
        editor.views.views().map(|(view, _)| view.doc).collect()
    } else {
        HashSet::new()
    };
    pane_ids
        .into_iter()
        .filter(|doc_id| {
            *doc_id != current_document && (!skip_visible || !visible_document_ids.contains(doc_id))
        })
        .collect()
}

fn buffer_close_others(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let document_ids = buffer_gather_others_impl(cx.editor, args.has_flag("skip-visible"));
    let _ = buffer_close_in_pane_by_ids_impl(cx, &document_ids, false)?;
    Ok(())
}

fn force_buffer_close_others(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let document_ids = buffer_gather_others_impl(cx.editor, args.has_flag("skip-visible"));
    let _ = buffer_close_in_pane_by_ids_impl(cx, &document_ids, true)?;
    Ok(())
}

/// 当前 pane 的全部 buffer（`:buffer-close-all` 的局部语义）。
fn buffer_gather_all_impl(editor: &mut Editor) -> Vec<DocumentId> {
    let view_id = editor.views.focus;
    editor
        .views
        .try_get(view_id)
        .map(|view| view.pane_buffers.clone())
        .unwrap_or_default()
}

fn buffer_close_all(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let document_ids = buffer_gather_all_impl(cx.editor);
    let _ = buffer_close_in_pane_by_ids_impl(cx, &document_ids, false)?;
    Ok(())
}

fn force_buffer_close_all(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let document_ids = buffer_gather_all_impl(cx.editor);
    let _ = buffer_close_in_pane_by_ids_impl(cx, &document_ids, true)?;
    Ok(())
}

/// 位置类 buffer 命令的计数参数（`:buffer-close-left` / `:buffer-move-right` …）。
///
/// 缺省 / `0` = 极端：关掉该侧**全部**、或移到**最左/最右**；
/// `N > 0` = 只动**最近** N 个 buffer、或朝该方向挪 N 格。
fn buffer_side_count(args: &Args) -> anyhow::Result<usize> {
    match args.first() {
        None => Ok(0),
        Some(raw) => raw.parse::<usize>().map_err(|_| {
            anyhow!("count must be a number (0 = all / far end, N = nearest N / N slots): {raw}")
        }),
    }
}

/// 当前文档在当前 pane 的 `pane_buffers` 里的位置。
/// 当前文档不在里面（理论上不会）⇒ `None`，调用方直接当作无操作。
fn buffer_side_position(editor: &Editor) -> Option<(Vec<DocumentId>, usize)> {
    let view_id = editor.views.focus;
    let view = editor.views.try_get(view_id)?;
    let ids = view.pane_buffers.clone();
    let current = view.doc;
    let index = ids.iter().position(|&id| id == current)?;
    Some((ids, index))
}

/// `:buffer-close-left/right [N]` 的共同实现。当前文档**永不**被关；
/// 脏 buffer 与现有 `:buffer-close-others` 一致：默认拒绝（`!` 才强关）。
fn buffer_close_side_impl(
    cx: &mut compositor::Context,
    left: bool,
    count: usize,
    force: bool,
) -> anyhow::Result<()> {
    let Some((ids, index)) = buffer_side_position(cx.editor) else {
        return Ok(());
    };
    let targets: Vec<DocumentId> = if left {
        let start = if count == 0 {
            0
        } else {
            index.saturating_sub(count)
        };
        ids[start..index].to_vec()
    } else {
        let end = if count == 0 {
            ids.len()
        } else {
            (index + 1 + count).min(ids.len())
        };
        ids[index + 1..end].to_vec()
    };
    let (side, target) = if left {
        ("left", "left")
    } else {
        ("right", "right")
    };
    if targets.is_empty() {
        cx.editor
            .set_status(format!("no buffers to the {side} of the current one"));
        return Ok(());
    }
    let n = targets.len();
    let closed = buffer_close_in_pane_by_ids_impl(cx, &targets, force)?;
    cx.editor.set_status(format!(
        "closed {} buffer{} to the {target} in current pane",
        closed,
        if n == 1 { "" } else { "s" }
    ));
    Ok(())
}

/// `:buffer-move-left/right [N]` 的共同实现：只动当前 pane 的 bufferline 顺序，不动文档内容。
fn buffer_move_side_impl(
    cx: &mut compositor::Context,
    left: bool,
    count: usize,
) -> anyhow::Result<()> {
    let Some((ids, index)) = buffer_side_position(cx.editor) else {
        return Ok(());
    };
    let last = ids.len().saturating_sub(1);
    let to = if left {
        if count == 0 {
            0
        } else {
            index.saturating_sub(count)
        }
    } else if count == 0 {
        last
    } else {
        (index + count).min(last)
    };
    if to == index {
        cx.editor.set_status(if left {
            "buffer is already leftmost"
        } else {
            "buffer is already rightmost"
        });
        return Ok(());
    }
    let view_id = view!(cx.editor).id;
    let current = view!(cx.editor).doc;
    cx.editor.move_in_view_list(view_id, current, to);
    cx.editor
        .set_status(format!("buffer moved to position {}/{}", to + 1, ids.len()));
    Ok(())
}

fn buffer_close_left(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let count = buffer_side_count(&args)?;
    buffer_close_side_impl(cx, true, count, false)
}

fn force_buffer_close_left(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let count = buffer_side_count(&args)?;
    buffer_close_side_impl(cx, true, count, true)
}

fn buffer_close_right(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let count = buffer_side_count(&args)?;
    buffer_close_side_impl(cx, false, count, false)
}

fn force_buffer_close_right(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let count = buffer_side_count(&args)?;
    buffer_close_side_impl(cx, false, count, true)
}

fn buffer_move_left(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let count = buffer_side_count(&args)?;
    buffer_move_side_impl(cx, true, count)
}

fn buffer_move_right(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let count = buffer_side_count(&args)?;
    buffer_move_side_impl(cx, false, count)
}

#[derive(Debug, Clone, Copy)]
enum PaneTarget {
    Id(u64),
    Left,
    Right,
    Up,
    Down,
    Next,
}

fn parse_pane_target(raw: &str) -> anyhow::Result<PaneTarget> {
    match raw {
        "left" => Ok(PaneTarget::Left),
        "right" => Ok(PaneTarget::Right),
        "up" => Ok(PaneTarget::Up),
        "down" => Ok(PaneTarget::Down),
        "next" => Ok(PaneTarget::Next),
        other => other
            .parse::<u64>()
            .map(PaneTarget::Id)
            .map_err(|_| anyhow!("target must be a pane id or left/right/up/down/next")),
    }
}

fn resolve_pane_target(
    compositor: &mut crate::compositor::Compositor,
    editor: &Editor,
    target: &PaneTarget,
) -> Result<u64, String> {
    let leaf = {
        let lt = compositor.layout_tree();
        match target {
            PaneTarget::Id(id) => {
                if lt.component(*id).is_none() {
                    return Err(format!("pane {id} does not exist"));
                }
                Some(*id)
            }
            PaneTarget::Left => lt.neighbor_leaf(lt.active(), crate::ui::layout::SplitDir::H, true),
            PaneTarget::Right => {
                lt.neighbor_leaf(lt.active(), crate::ui::layout::SplitDir::H, false)
            }
            PaneTarget::Up => lt.neighbor_leaf(lt.active(), crate::ui::layout::SplitDir::V, true),
            PaneTarget::Down => {
                lt.neighbor_leaf(lt.active(), crate::ui::layout::SplitDir::V, false)
            }
            PaneTarget::Next => {
                let leaves = lt.leaf_ids();
                let active = lt.active();
                let pos = leaves.iter().position(|id| *id == active).unwrap_or(0);
                let mut found = None;
                for step in 1..leaves.len() {
                    let id = leaves[(pos + step) % leaves.len()];
                    if id == 0 || lt.view_id_of(id).is_some() {
                        found = Some(id);
                        break;
                    }
                }
                found
            }
        }
    }
    .ok_or_else(|| "no target pane found".to_string())?;
    if compositor.leaf_buffer_view(editor, leaf).is_none() {
        return Err(format!("pane {leaf} is not a buffer pane"));
    }
    Ok(leaf)
}

fn buffer_copy_list_impl(
    _cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
    replace: bool,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let Some(raw) = args.first() else {
        bail!("usage: :buffer-copy-list[!] TARGET (pane id or left/right/up/down/next)");
    };
    let target = parse_pane_target(raw)?;
    crate::job::dispatch_blocking(move |editor, compositor, js| {
        match resolve_pane_target(compositor, editor, &target) {
            Ok(leaf) => {
                let source_view = editor.views.focus;
                match compositor.copy_list_to_pane(editor, source_view, leaf, replace, js) {
                    Ok(()) => editor.set_status(format!("copied buffer list to pane {leaf}")),
                    Err(err) => editor.set_error(format!("buffer-copy-list: {err}")),
                }
            }
            Err(err) => editor.set_error(format!("buffer-copy-list: {err}")),
        }
    });
    Ok(())
}

fn buffer_copy_list(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    buffer_copy_list_impl(cx, args, event, false)
}

fn force_buffer_copy_list(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    buffer_copy_list_impl(cx, args, event, true)
}

fn buffer_move_or_copy_to_pane_impl(
    _cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
    move_it: bool,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let Some(raw_target) = args.first() else {
        bail!(
            "usage: :buffer-{}-to-pane TARGET [doc-id]",
            if move_it { "move" } else { "copy" }
        );
    };
    let target = parse_pane_target(raw_target)?;
    let doc_raw = args.get(1).map(|s| s.to_string());
    crate::job::dispatch_blocking(move |editor, compositor, js| {
        let label = if move_it {
            "buffer-move-to-pane"
        } else {
            "buffer-copy-to-pane"
        };
        let leaf = match resolve_pane_target(compositor, editor, &target) {
            Ok(leaf) => leaf,
            Err(err) => {
                editor.set_error(format!("{label}: {err}"));
                return;
            }
        };
        let source_view = editor.views.focus;
        let doc_id = match doc_raw {
            Some(raw) => match raw.parse::<u64>().ok().and_then(|id| {
                editor
                    .documents
                    .keys()
                    .copied()
                    .find(|did| did.as_u64() == id)
            }) {
                Some(doc_id) => doc_id,
                None => {
                    editor.set_error(format!("{label}: no buffer with id {raw}"));
                    return;
                }
            },
            None => match editor.views.try_get(source_view).map(|view| view.doc) {
                Some(doc_id) => doc_id,
                None => {
                    editor.set_error(format!("{label}: no active buffer view"));
                    return;
                }
            },
        };
        match compositor.move_or_copy_buffer_to_pane(editor, source_view, leaf, doc_id, move_it, js)
        {
            Ok(()) => editor.set_status(format!(
                "{} buffer to pane {leaf}",
                if move_it { "moved" } else { "copied" }
            )),
            Err(err) => editor.set_error(format!("{label}: {err}")),
        }
    });
    Ok(())
}

fn buffer_move_to_pane(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    buffer_move_or_copy_to_pane_impl(cx, args, event, true)
}

fn buffer_copy_to_pane(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    buffer_move_or_copy_to_pane_impl(cx, args, event, false)
}

fn vsplit_list(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::job::dispatch_blocking(|editor, compositor, js| {
        if compositor
            .split_active_leaf_copying_list(editor, crate::ui::layout::SplitDir::H, js)
            .is_none()
        {
            editor.set_error("vsplit-list: no active buffer view");
        }
    });
    Ok(())
}

fn hsplit_list(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::job::dispatch_blocking(|editor, compositor, js| {
        if compositor
            .split_active_leaf_copying_list(editor, crate::ui::layout::SplitDir::V, js)
            .is_none()
        {
            editor.set_error("hsplit-list: no active buffer view");
        }
    });
    Ok(())
}

fn buffer_next(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    goto_buffer(cx.editor, Direction::Forward, 1);
    Ok(())
}

fn buffer_previous(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    goto_buffer(cx.editor, Direction::Backward, 1);
    Ok(())
}

fn write_impl(
    cx: &mut compositor::Context,
    path: Option<&str>,
    options: WriteOptions,
) -> anyhow::Result<()> {
    let config = cx.editor.config();
    let (view, doc) = current!(cx.editor);
    let doc_id = doc.id();
    let view_id = view.id;

    // 只读闸门（`:read-only` / 调试态自动置位）：写入也不许
    if doc.readonly_forced {
        bail!("Buffer is read-only (`:read-only` 解除)");
    }

    if doc.trim_trailing_whitespace() {
        trim_trailing_whitespace(doc, view_id);
    }
    if config.trim_final_newlines {
        trim_final_newlines(doc, view_id);
    }
    if doc.insert_final_newline() {
        insert_final_newline(doc, view_id);
    }

    // JS 插件 save 钩子：编辑先应用再保存（与预处理改动同属保存前变更，
    // 同一次撤销可回到保存前状态）。重取 current 以释放上文的 view/doc 借用。
    emit_plugin_event_with(cx.js.as_deref_mut(), cx.editor, "save", None);

    // Save an undo checkpoint for any outstanding changes.
    let (view, doc) = current!(cx.editor);
    doc.append_changes_to_history(view);

    let auto_format = config.auto_format && options.auto_format;
    let force = options.force;
    let path: Option<PathBuf> = path.map(Into::into);

    // Does the document configure any code actions to run on save?
    let run_code_actions = options.code_actions
        && doc!(cx.editor, &doc_id)
            .language_config()
            .and_then(|c| c.code_actions_on_save.as_deref())
            .is_some_and(|kinds| !kinds.is_empty());

    // The tail of the on-save chain: re-build the auto-format job against the
    // latest document (so it formats after any code-action edits), or save
    // directly when there's no formatter. Deferred via `Followup`, and always
    // saves, so code-actions-on-save works even with auto-format off. Only
    // built when there is pre-save work. A plain `:w` saves synchronously below.
    let tail = (auto_format || run_code_actions).then(|| {
        let path = path.clone();
        let callback = Callback::Followup(Box::new(move |editor| {
            // The document could have been closed mid-chain
            if !editor.documents.contains_key(&doc_id) {
                return None;
            }
            let doc = doc!(editor, &doc_id);
            let fmt_job = auto_format
                .then(|| doc.auto_format(editor))
                .flatten()
                .map(|fmt| {
                    let call = make_format_callback(
                        doc_id,
                        doc.version(),
                        view_id,
                        fmt,
                        Some((path.clone(), force)),
                    );
                    Job::with_callback(call).wait_before_exiting()
                });
            if fmt_job.is_none() {
                match editor.save(doc_id, path, force) {
                    Ok(()) => {
                        // 保存后刷新 LSP 折叠范围（foldingRange 没有 push，见 handlers/lsp_folds.rs）
                        crate::handlers::lsp_folds::request_lsp_folds(editor, doc_id);
                    }
                    Err(err) => editor.set_error(format!("Error saving: {}", err)),
                }
            }
            fmt_job
        }));
        Job::with_callback(async { Ok(callback) }).wait_before_exiting()
    });

    let job = if run_code_actions {
        code_actions_on_save(cx, doc_id, tail)
    } else {
        tail
    };

    if let Some(job) = job {
        cx.jobs.add(job);
    } else {
        cx.editor.save(doc_id, path, force)?;
        // 保存后刷新 LSP 折叠范围（同上）
        crate::handlers::lsp_folds::request_lsp_folds(cx.editor, doc_id);
    }

    Ok(())
}

/// Trim all whitespace preceding line-endings in a document.
fn trim_trailing_whitespace(doc: &mut Document, view_id: ViewId) {
    let text = doc.text();
    let mut pos = 0;
    let transaction = Transaction::delete(
        text,
        text.lines().filter_map(|line| {
            let line_end_len_chars = line_ending::get_line_ending(&line)
                .map(|le| le.len_chars())
                .unwrap_or_default();
            // Char after the last non-whitespace character or the beginning of the line if the
            // line is all whitespace:
            let first_trailing_whitespace =
                pos + line.last_non_whitespace_char().map_or(0, |idx| idx + 1);
            pos += line.len_chars();
            // Char before the line ending character(s), or the final char in the text if there
            // is no line-ending on this line:
            let line_end = pos - line_end_len_chars;
            if first_trailing_whitespace != line_end {
                Some((first_trailing_whitespace, line_end))
            } else {
                None
            }
        }),
    );
    doc.apply(&transaction, view_id);
}

/// Trim any extra line-endings after the final line-ending.
fn trim_final_newlines(doc: &mut Document, view_id: ViewId) {
    let rope = doc.text();
    let mut text = rope.slice(..);
    let mut total_char_len = 0;
    let mut final_char_len = 0;
    while let Some(line_ending) = line_ending::get_line_ending(&text) {
        total_char_len += line_ending.len_chars();
        final_char_len = line_ending.len_chars();
        text = text.slice(..text.len_chars() - line_ending.len_chars());
    }
    let chars_to_delete = total_char_len - final_char_len;
    if chars_to_delete != 0 {
        let transaction = Transaction::delete(
            rope,
            [(rope.len_chars() - chars_to_delete, rope.len_chars())].into_iter(),
        );
        doc.apply(&transaction, view_id);
    }
}

/// Ensure that the document is terminated with a line ending.
fn insert_final_newline(doc: &mut Document, view_id: ViewId) {
    let text = doc.text();
    if text.len_chars() > 0 && line_ending::get_line_ending(&text.slice(..)).is_none() {
        let eof = Selection::point(text.len_chars());
        let insert = Transaction::insert(text, &eof, doc.line_ending.as_str().into());
        doc.apply(&insert, view_id);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WriteOptions {
    pub force: bool,
    pub auto_format: bool,
    pub code_actions: bool,
}

/// `:read-only [all]`：切换**强制只读**（当前 buffer / 全部打开的 buffer）。
///
/// 与 `readonly`（文件权限位）无关：这是编辑闸门（`Document::apply` + `:write` 都检查）。
/// `:fold-open` / `:fold-close` / `:fold-toggle` / `:fold-open-all` / `:fold-close-all`
/// —— 与 `z o/f/a/R/M` 同一份实现（`fold_*_impl`），只是入口不同。
fn fold_open_typed(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::commands::fold_open_impl(cx.editor);
    Ok(())
}

fn fold_close_typed(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::commands::fold_close_impl(cx.editor);
    Ok(())
}

fn fold_toggle_typed(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::commands::fold_toggle_impl(cx.editor);
    Ok(())
}

fn fold_open_all_typed(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::commands::fold_open_all_impl(cx.editor);
    Ok(())
}

fn fold_close_all_typed(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::commands::fold_close_all_impl(cx.editor);
    Ok(())
}

fn set_read_only(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let all = args.first().is_some_and(|a| a == "all");
    let ids: Vec<_> = if all {
        cx.editor.documents.keys().copied().collect()
    } else {
        vec![helix_view::current_ref!(cx.editor).0.doc]
    };
    if ids.is_empty() {
        bail!("没有打开的 buffer");
    }
    // 目标状态：当前是否全都只读 ⇒ 取反
    let all_on = ids
        .iter()
        .filter_map(|id| cx.editor.documents.get(id))
        .all(|d| d.readonly_forced);
    let target = !all_on;
    for id in &ids {
        if let Some(doc) = cx.editor.documents.get_mut(id) {
            doc.readonly_forced = target;
        }
    }
    cx.editor.set_status(if target {
        "只读（编辑被拦；`:read-only` 解除）"
    } else {
        "只读已解除"
    });
    Ok(())
}

fn write(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    write_impl(
        cx,
        args.first(),
        WriteOptions {
            force: false,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )
}

fn force_write(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    write_impl(
        cx,
        args.first(),
        WriteOptions {
            force: true,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )
}

fn write_buffer_close(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    write_impl(
        cx,
        args.first(),
        WriteOptions {
            force: false,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )?;

    let document_ids = buffer_gather_paths_impl(cx.editor, args);
    buffer_close_by_ids_impl(cx, &document_ids, false)
}

fn force_write_buffer_close(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    write_impl(
        cx,
        args.first(),
        WriteOptions {
            force: true,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )?;

    let document_ids = buffer_gather_paths_impl(cx.editor, args);
    buffer_close_by_ids_impl(cx, &document_ids, false)
}

fn new_file(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    cx.editor.new_file(Action::Replace);

    Ok(())
}

fn format(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let (view, doc) = current_ref!(cx.editor);
    let format = doc.format(cx.editor).context(
        "A formatter isn't available, and no language server provides formatting capabilities",
    )?;
    let callback = make_format_callback(doc.id(), doc.version(), view.id, format, None);
    cx.jobs.callback(callback);

    Ok(())
}

fn set_indent_style(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    use IndentStyle::*;

    // If no argument, report current indent style.
    if args.is_empty() {
        let style = doc!(cx.editor).indent_style;
        cx.editor.set_status(match style {
            Tabs => "tabs".to_owned(),
            Spaces(1) => "1 space".to_owned(),
            Spaces(n) => format!("{} spaces", n),
        });
        return Ok(());
    }

    // Attempt to parse argument as an indent style.
    let style = match args.first() {
        Some(arg) if "tabs".starts_with(&arg.to_lowercase()) => Some(Tabs),
        Some("0") => Some(Tabs),
        Some(arg) => arg
            .parse::<u8>()
            .ok()
            .filter(|n| (1..=MAX_INDENT).contains(n))
            .map(Spaces),
        _ => None,
    };

    let style = style.context("invalid indent style")?;
    let doc = doc_mut!(cx.editor);
    doc.indent_style = style;

    Ok(())
}

/// Sets or reports the current document's line ending setting.
fn set_line_ending(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    use LineEnding::*;

    // If no argument, report current line ending setting.
    if args.is_empty() {
        let line_ending = doc!(cx.editor).line_ending;
        cx.editor.set_status(match line_ending {
            Crlf => "crlf",
            LF => "line feed",
            #[cfg(feature = "unicode-lines")]
            FF => "form feed",
            #[cfg(feature = "unicode-lines")]
            CR => "carriage return",
            #[cfg(feature = "unicode-lines")]
            Nel => "next line",

            // These should never be a document's default line ending.
            #[cfg(feature = "unicode-lines")]
            VT | LS | PS => "error",
        });

        return Ok(());
    }

    let arg = args
        .first()
        .context("argument missing")?
        .to_ascii_lowercase();

    // Attempt to parse argument as a line ending.
    let line_ending = match arg {
        arg if arg.starts_with("crlf") => Crlf,
        arg if arg.starts_with("lf") => LF,
        #[cfg(feature = "unicode-lines")]
        arg if arg.starts_with("cr") => CR,
        #[cfg(feature = "unicode-lines")]
        arg if arg.starts_with("ff") => FF,
        #[cfg(feature = "unicode-lines")]
        arg if arg.starts_with("nel") => Nel,
        _ => bail!("invalid line ending"),
    };
    let (view, doc) = current!(cx.editor);
    doc.line_ending = line_ending;

    let mut pos = 0;
    let transaction = Transaction::change(
        doc.text(),
        doc.text().lines().filter_map(|line| {
            pos += line.len_chars();
            match helix_core::line_ending::get_line_ending(&line) {
                Some(ending) if ending != line_ending => {
                    let start = pos - ending.len_chars();
                    let end = pos;
                    Some((start, end, Some(line_ending.as_str().into())))
                }
                _ => None,
            }
        }),
    );
    doc.apply(&transaction, view.id);
    doc.append_changes_to_history(view);

    Ok(())
}
fn earlier(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let uk = args.join(" ").parse::<UndoKind>().map_err(|s| anyhow!(s))?;

    let (view, doc) = current!(cx.editor);
    let success = doc.earlier(view, uk);
    if !success {
        cx.editor.set_status("Already at oldest change");
    }

    Ok(())
}

fn later(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let uk = args.join(" ").parse::<UndoKind>().map_err(|s| anyhow!(s))?;
    let (view, doc) = current!(cx.editor);
    let success = doc.later(view, uk);
    if !success {
        cx.editor.set_status("Already at newest change");
    }

    Ok(())
}

fn write_quit(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    write_impl(
        cx,
        args.first(),
        WriteOptions {
            force: false,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )?;
    cx.block_try_flush_writes()?;
    quit(cx, Args::default(), event)
}

fn force_write_quit(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    write_impl(
        cx,
        args.first(),
        WriteOptions {
            force: true,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )?;
    cx.block_try_flush_writes()?;
    force_quit(cx, Args::default(), event)
}

/// Results in an error if there are modified buffers remaining and sets editor
/// error, otherwise returns `Ok(())`. If the current document is unmodified,
/// and there are modified documents, switches focus to one of them.
pub(super) fn buffers_remaining_impl(editor: &mut Editor) -> anyhow::Result<()> {
    let modified_ids: Vec<_> = editor
        .documents()
        .filter(|doc| doc.is_modified())
        .map(|doc| doc.id())
        .collect();

    if let Some(first) = modified_ids.first() {
        let current = doc!(editor);
        // If the current document is unmodified, and there are modified
        // documents, switch focus to the first modified doc.
        if !modified_ids.contains(&current.id()) {
            editor.switch(*first, Action::Replace);
        }

        let modified_names: Vec<_> = modified_ids
            .iter()
            .map(|doc_id| doc!(editor, doc_id).display_name())
            .collect();

        bail!(
            "{} unsaved buffer{} remaining: {:?}",
            modified_names.len(),
            if modified_names.len() == 1 { "" } else { "s" },
            modified_names,
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct WriteAllOptions {
    pub force: bool,
    pub write_scratch: bool,
    pub auto_format: bool,
    pub code_actions: bool,
}

pub fn write_all_impl(
    cx: &mut compositor::Context,
    options: WriteAllOptions,
) -> anyhow::Result<()> {
    let mut errors: Vec<&'static str> = Vec::new();
    let config = cx.editor.config();
    let saves: Vec<_> = cx
        .editor
        .documents
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|id| {
            let doc = doc!(cx.editor, &id);
            if !doc.is_modified() {
                return None;
            }
            if doc.path().is_none() {
                if options.write_scratch {
                    errors.push("cannot write a buffer without a filename");
                }
                return None;
            }

            // Look for a view to apply the formatting change to.
            let target_view = cx.editor.get_synced_view_id(doc.id());
            Some((id, target_view))
        })
        .collect();

    for (doc_id, target_view) in saves {
        let doc = doc_mut!(cx.editor, &doc_id);
        let view = view_mut!(cx.editor, target_view);

        if doc.trim_trailing_whitespace() {
            trim_trailing_whitespace(doc, target_view);
        }
        if config.trim_final_newlines {
            trim_final_newlines(doc, target_view);
        }
        if doc.insert_final_newline() {
            insert_final_newline(doc, target_view);
        }

        // Save an undo checkpoint for any outstanding changes.
        doc.append_changes_to_history(view);

        let auto_format = config.auto_format && options.auto_format;
        let force = options.force;

        let run_code_actions = options.code_actions
            && doc!(cx.editor, &doc_id)
                .language_config()
                .and_then(|c| c.code_actions_on_save.as_deref())
                .is_some_and(|kinds| !kinds.is_empty());

        // See `write_impl`: deferred format-or-save tail that always saves, only
        // built when there is pre-save work; otherwise a synchronous save below.
        let tail = (auto_format || run_code_actions).then(|| {
            let callback: job::Callback = Callback::Followup(Box::new(move |editor| {
                // The document could have been closed mid-chain
                if !editor.documents.contains_key(&doc_id) {
                    return None;
                }
                let doc = doc!(editor, &doc_id);
                let fmt_job = auto_format
                    .then(|| doc.auto_format(editor))
                    .flatten()
                    .map(|fmt| {
                        let call = make_format_callback(
                            doc_id,
                            doc.version(),
                            target_view,
                            fmt,
                            Some((None, force)),
                        );
                        Job::with_callback(call).wait_before_exiting()
                    });
                if fmt_job.is_none() {
                    if let Err(err) = editor.save::<PathBuf>(doc_id, None, force) {
                        editor.set_error(format!("Error saving: {}", err));
                    }
                }
                fmt_job
            }));
            Job::with_callback(async { Ok(callback) }).wait_before_exiting()
        });

        let job = if run_code_actions {
            code_actions_on_save(cx, doc_id, tail)
        } else {
            tail
        };

        if let Some(job) = job {
            cx.jobs.add(job);
        } else {
            cx.editor.save::<PathBuf>(doc_id, None, force)?;
        }
    }

    if !errors.is_empty() && !options.force {
        bail!("{:?}", errors);
    }

    Ok(())
}

fn write_all(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    write_all_impl(
        cx,
        WriteAllOptions {
            force: false,
            write_scratch: true,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )
}

fn force_write_all(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    write_all_impl(
        cx,
        WriteAllOptions {
            force: true,
            write_scratch: true,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )
}

fn write_all_quit(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    write_all_impl(
        cx,
        WriteAllOptions {
            force: false,
            write_scratch: true,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    )?;
    quit_all_impl(cx, false)
}

fn force_write_all_quit(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let _ = write_all_impl(
        cx,
        WriteAllOptions {
            force: true,
            write_scratch: true,
            auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
            code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
        },
    );
    quit_all_impl(cx, true)
}

fn quit_all_impl(cx: &mut compositor::Context, force: bool) -> anyhow::Result<()> {
    cx.block_try_flush_writes()?;
    if !force {
        buffers_remaining_impl(cx.editor)?;
    }

    // close all views
    let views: Vec<_> = cx.editor.views.views().map(|(view, _)| view.id).collect();
    for view_id in views {
        if !cx.editor.views.contains(view_id) {
            continue;
        }
        if let Err(orphans) = cx.editor.remove_view_and_reclaim_for_quit(view_id, force) {
            let names: Vec<String> = orphans
                .modified
                .iter()
                .map(|(_, name)| name.clone())
                .collect();
            bail!(
                "{} unsaved buffer{} remaining: {:?}",
                names.len(),
                if names.len() == 1 { "" } else { "s" },
                names,
            );
        }
    }

    Ok(())
}

fn quit_all(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    quit_all_impl(cx, false)
}

fn force_quit_all(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    quit_all_impl(cx, true)
}

fn cquit(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let exit_code = args
        .first()
        .and_then(|code| code.parse::<i32>().ok())
        .unwrap_or(1);

    cx.editor.exit_code = exit_code;
    quit_all_impl(cx, false)
}

fn force_cquit(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let exit_code = args
        .first()
        .and_then(|code| code.parse::<i32>().ok())
        .unwrap_or(1);
    cx.editor.exit_code = exit_code;

    quit_all_impl(cx, true)
}

fn theme(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    let true_color = cx.editor.config.load().true_color || crate::true_color();
    match event {
        PromptEvent::Abort => {
            cx.editor.unset_theme_preview()?;
        }
        PromptEvent::Update => {
            if args.is_empty() {
                // Ensures that a preview theme gets cleaned up if the user backspaces until the prompt is empty.
                cx.editor.unset_theme_preview()?;
            } else if let Some(theme_name) = args.first() {
                if let Ok(theme) = cx.editor.theme_loader.load(theme_name) {
                    if !(true_color || theme.is_16_color()) {
                        bail!("Unsupported theme: theme requires true color support");
                    }
                    cx.editor.set_theme_preview(theme)?;
                };
            };
        }
        PromptEvent::Validate => {
            if let Some(theme_name) = args.first() {
                let theme = cx
                    .editor
                    .theme_loader
                    .load(theme_name)
                    .map_err(|err| anyhow::anyhow!("Could not load theme: {}", err))?;
                if !(true_color || theme.is_16_color()) {
                    bail!("Unsupported theme: theme requires true color support");
                }
                cx.editor.set_theme(theme)?;
                sync_theme_snapshot(cx.editor);
                emit_plugin_event_with(cx.js.as_deref_mut(), cx.editor, "theme-change", None);
            } else {
                let name = cx.editor.theme.name().to_string();

                cx.editor.set_status(name);
            }
        }
    };

    Ok(())
}

fn yank_main_selection_to_clipboard(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    yank_main_selection_to_register(cx.editor, '+');
    Ok(())
}

fn yank_joined(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let doc = doc!(cx.editor);
    let default_sep = Cow::Borrowed(doc.line_ending.as_str());
    let separator = args.first().unwrap_or(&default_sep);
    let register = cx
        .editor
        .selected_register
        .unwrap_or(cx.editor.config().default_yank_register);
    yank_joined_impl(cx.editor, separator, register);
    Ok(())
}

fn yank_joined_to_clipboard(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let doc = doc!(cx.editor);
    let default_sep = Cow::Borrowed(doc.line_ending.as_str());
    let separator = args.first().unwrap_or(&default_sep);
    yank_joined_impl(cx.editor, separator, '+');
    Ok(())
}

fn yank_main_selection_to_primary_clipboard(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    yank_main_selection_to_register(cx.editor, '*');
    Ok(())
}

fn yank_joined_to_primary_clipboard(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let doc = doc!(cx.editor);
    let default_sep = Cow::Borrowed(doc.line_ending.as_str());
    let separator = args.first().unwrap_or(&default_sep);
    yank_joined_impl(cx.editor, separator, '*');
    Ok(())
}

fn paste_clipboard_after(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    paste(cx.editor, '+', Paste::After, 1);
    Ok(())
}

fn paste_clipboard_before(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    paste(cx.editor, '+', Paste::Before, 1);
    Ok(())
}

fn paste_primary_clipboard_after(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    paste(cx.editor, '*', Paste::After, 1);
    Ok(())
}

fn paste_primary_clipboard_before(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    paste(cx.editor, '*', Paste::Before, 1);
    Ok(())
}

fn replace_selections_with_clipboard(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    replace_selections_with_register(cx.editor, '+', 1);
    Ok(())
}

fn replace_selections_with_primary_clipboard(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    replace_selections_with_register(cx.editor, '*', 1);
    Ok(())
}

fn show_clipboard_provider(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    cx.editor
        .set_status(cx.editor.registers.clipboard_provider_name());
    Ok(())
}

/// Helper function to parse the first argument as a directory
#[inline]
fn parse_first_arg_as_dir(args: &Args, last_cwd: Option<PathBuf>) -> anyhow::Result<PathBuf> {
    match args.first().map(AsRef::as_ref) {
        Some("-") => last_cwd.ok_or_else(|| anyhow!("No previous working directory")),
        Some(path) => Ok(helix_stdx::path::expand_tilde(Path::new(path)).into_owned()),
        None => Ok(home_dir()?),
    }
}

/// Helper function to apply a directory change for an already-parsed Path ref
#[inline]
fn apply_directory_change(cx: &mut compositor::Context, dir: &Path) -> anyhow::Result<()> {
    // 旧值只能在这里取：`set_cwd` 只回结果，不回上一个 cwd
    let prev = helix_stdx::env::current_working_dir();
    cx.editor.set_cwd(dir).map_err(|err| {
        anyhow!(
            "Could not change working directory to '{}': {err}",
            dir.display()
        )
    })?;
    let cwd = helix_stdx::env::current_working_dir();

    cx.editor.set_status(format!(
        "Current working directory is now {}",
        cwd.display()
    ));

    // 必须在**真 chdir 之后**发：处理器里会立刻 `helix.cwd()` / 用相对路径读目录
    emit_plugin_cwd_change(cx.js.as_deref_mut(), cx.editor, &prev, &cwd);

    Ok(())
}

fn change_current_directory(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let dir = parse_first_arg_as_dir(&args, cx.editor.get_last_cwd().map(|p| p.to_path_buf()))?;

    apply_directory_change(cx, &dir)
}

fn show_directory_stack(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let serialized_stack = cx
        .editor
        .dir_stack
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(" ");

    if !serialized_stack.is_empty() {
        cx.editor.set_status(serialized_stack);
    } else {
        cx.editor.set_error("Stack is empty");
    }

    Ok(())
}

fn push_directory(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    // avoid an unbounded directory stack and reallocs for perf
    if cx.editor.dir_stack.len() == cx.editor.dir_stack.capacity() {
        cx.editor.dir_stack.pop_back();
    }

    cx.editor
        .dir_stack
        .push_front(helix_stdx::env::current_working_dir());

    change_current_directory(cx, args, event)
}

fn pop_directory(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    if let Some(dir) = cx.editor.dir_stack.pop_front() {
        apply_directory_change(cx, &dir)?;
    } else {
        cx.editor.set_error("Stack is empty");
    }

    Ok(())
}

fn show_current_directory(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let cwd = helix_stdx::env::current_working_dir();
    let message = format!("Current working directory is {}", cwd.display());

    if cwd.exists() {
        cx.editor.set_status(message);
    } else {
        cx.editor.set_error(format!("{} (deleted)", message));
    }
    Ok(())
}

/// Sets the [`Document`]'s encoding..
fn set_encoding(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let doc = doc_mut!(cx.editor);
    if let Some(label) = args.first() {
        doc.set_encoding(label)
    } else {
        let encoding = doc.encoding().name().to_owned();
        cx.editor.set_status(encoding);
        Ok(())
    }
}

/// Shows info about the character under the primary cursor.
fn get_character_info(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let (view, doc) = current_ref!(cx.editor);
    let text = doc.text().slice(..);

    let grapheme_start = doc.selection(view.id).primary().cursor(text);
    let grapheme_end = graphemes::next_grapheme_boundary(text, grapheme_start);

    if grapheme_start == grapheme_end {
        return Ok(());
    }

    let grapheme = text.slice(grapheme_start..grapheme_end).to_string();
    let encoding = doc.encoding();

    let printable = grapheme.chars().fold(String::new(), |mut s, c| {
        match c {
            '\0' => s.push_str("\\0"),
            '\t' => s.push_str("\\t"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            _ => s.push(c),
        }

        s
    });

    // Convert to Unicode codepoints if in UTF-8
    let unicode = if encoding == encoding::UTF_8 {
        let mut unicode = " (".to_owned();

        for (i, char) in grapheme.chars().enumerate() {
            if i != 0 {
                unicode.push(' ');
            }

            unicode.push_str("U+");

            let codepoint: u32 = if char.is_ascii() {
                char.into()
            } else {
                // Not ascii means it will be multi-byte, so strip out the extra
                // bits that encode the length & mark continuation bytes

                let s = String::from(char);
                let bytes = s.as_bytes();

                // First byte starts with 2-4 ones then a zero, so strip those off
                let first = bytes[0];
                let codepoint = first & (0xFF >> (first.leading_ones() + 1));
                let mut codepoint = u32::from(codepoint);

                // Following bytes start with 10
                for byte in bytes.iter().skip(1) {
                    codepoint <<= 6;
                    codepoint += u32::from(*byte) & 0x3F;
                }

                codepoint
            };

            write!(unicode, "{codepoint:0>4x}").unwrap();
        }

        unicode.push(')');
        unicode
    } else {
        String::new()
    };

    // Give the decimal value for ascii characters
    let dec = if encoding.is_ascii_compatible() && grapheme.len() == 1 {
        format!(" Dec {}", grapheme.as_bytes()[0])
    } else {
        String::new()
    };

    let hex = {
        let mut encoder = encoding.new_encoder();
        let max_encoded_len = encoder
            .max_buffer_length_from_utf8_without_replacement(grapheme.len())
            .unwrap();
        let mut bytes = Vec::with_capacity(max_encoded_len);
        let mut current_byte = 0;
        let mut hex = String::new();

        for (i, char) in grapheme.chars().enumerate() {
            if i != 0 {
                hex.push_str(" +");
            }

            let (result, _input_bytes_read) = encoder.encode_from_utf8_to_vec_without_replacement(
                &char.to_string(),
                &mut bytes,
                true,
            );

            if let encoding::EncoderResult::Unmappable(char) = result {
                bail!("{char:?} cannot be mapped to {}", encoding.name());
            }

            for byte in &bytes[current_byte..] {
                write!(hex, " {byte:0>2x}").unwrap();
            }

            current_byte = bytes.len();
        }

        hex
    };

    cx.editor
        .set_status(format!("\"{printable}\"{unicode}{dec} Hex{hex}"));

    Ok(())
}

/// Reload the [`Document`] from its source file.
fn reload(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let scrolloff = cx.editor.config().scrolloff;
    let trust_full = doc_trust_full(cx.editor);
    let (view, doc) = current!(cx.editor);
    doc.reload(view, &cx.editor.diff_providers, trust_full)
        .map(|_| {
            view.ensure_cursor_in_view(doc, scrolloff);
        })?;
    if let Some(path) = doc.path().map(ToOwned::to_owned) {
        cx.editor
            .language_servers
            .file_event_handler
            .file_changed(path);
    }
    Ok(())
}

fn reload_all(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let scrolloff = cx.editor.config().scrolloff;
    let view_id = view!(cx.editor).id;

    let docs_view_ids: Vec<(DocumentId, Vec<ViewId>)> = cx
        .editor
        .documents_mut()
        .map(|doc| {
            let mut view_ids: Vec<_> = doc.selections().keys().cloned().collect();

            if view_ids.is_empty() {
                doc.ensure_view_init(view_id);
                view_ids.push(view_id);
            };

            (doc.id(), view_ids)
        })
        .collect();

    for (doc_id, view_ids) in docs_view_ids {
        let doc = doc_mut!(cx.editor, &doc_id);

        // Every doc is guaranteed to have at least 1 view at this point.
        let view = view_mut!(cx.editor, view_ids[0]);

        // Ensure that the view is synced with the document's history.
        view.sync_changes(doc);

        // Per-document trust: each doc's workspace may differ.
        let trust_full = cx
            .editor
            .workspace_trust
            .query(
                doc.workspace_root(),
                helix_loader::workspace_trust::TrustQuery::Git,
            )
            .is_trusted();
        if let Err(error) = doc.reload(view, &cx.editor.diff_providers, trust_full) {
            cx.editor.set_error(format!("{}", error));
            continue;
        }

        if let Some(path) = doc.path().map(ToOwned::to_owned) {
            cx.editor
                .language_servers
                .file_event_handler
                .file_changed(path);
        }

        for view_id in view_ids {
            let view = view_mut!(cx.editor, view_id);
            if view.doc.eq(&doc_id) {
                // Reloading commits the diff against disk through the first view
                // only (above). Any other view onto this document is left
                // pointing at the pre-reload revision, so sync it now; otherwise
                // its jumplist entries keep referencing the old (e.g. larger)
                // text and a later commit panics when mapping them through a
                // changeset whose pre-image no longer contains them.
                view.sync_changes(doc);
                view.ensure_cursor_in_view(doc, scrolloff);
            }
        }
    }

    Ok(())
}

/// Update the [`Document`] if it has been modified.
fn update(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let (_view, doc) = current!(cx.editor);
    if doc.is_modified() {
        write_impl(
            cx,
            None,
            WriteOptions {
                force: false,
                auto_format: !args.has_flag(WRITE_NO_FORMAT_FLAG.name),
                code_actions: !args.has_flag(WRITE_NO_CODE_ACTIONS_FLAG.name),
            },
        )
    } else {
        Ok(())
    }
}

fn lsp_workspace_command(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let doc = doc!(cx.editor);
    let ls_id_commands = doc
        .language_servers_with_feature(LanguageServerFeature::WorkspaceCommand)
        .flat_map(|ls| {
            ls.capabilities()
                .execute_command_provider
                .iter()
                .flat_map(|options| options.commands.iter())
                .map(|command| (ls.id(), command))
        });

    if args.is_empty() {
        let commands = ls_id_commands
            .map(|(ls_id, command)| {
                (
                    ls_id,
                    helix_lsp::lsp::Command {
                        title: command.clone(),
                        command: command.clone(),
                        arguments: None,
                    },
                )
            })
            .collect::<Vec<_>>();
        let callback = async move {
            let call: job::Callback = Callback::EditorCompositor(Box::new(
                move |_editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                    let columns = [ui::PickerColumn::new(
                        "title",
                        |(_ls_id, command): &(_, helix_lsp::lsp::Command), _| {
                            command.title.as_str().into()
                        },
                    )];
                    let picker = ui::Picker::new(
                        columns,
                        0,
                        commands,
                        (),
                        move |cx, (ls_id, command), _action| {
                            cx.editor.execute_lsp_command(command.clone(), *ls_id);
                        },
                    )
                    .with_title("commands");
                    compositor.push(Box::new(overlaid(picker)))
                },
            ));
            Ok(call)
        };
        cx.jobs.callback(callback);
    } else {
        let command = args[0].to_string();
        let matches: Vec<_> = ls_id_commands
            .filter(|(_ls_id, c)| *c == &command)
            .collect();

        match matches.as_slice() {
            [(ls_id, _command)] => {
                let arguments = args
                    .get(1)
                    .map(|rest| {
                        serde_json::Deserializer::from_str(rest)
                            .into_iter()
                            .collect::<Result<Vec<Value>, _>>()
                            .map_err(|err| anyhow!("failed to parse arguments: {err}"))
                    })
                    .transpose()?
                    .filter(|args| !args.is_empty());

                cx.editor.execute_lsp_command(
                    helix_lsp::lsp::Command {
                        title: command.clone(),
                        arguments,
                        command,
                    },
                    *ls_id,
                );
            }
            [] => {
                cx.editor.set_status(format!(
                    "`{command}` is not supported for any language server"
                ));
            }
            _ => {
                cx.editor.set_status(format!(
                    "`{command}` supported by multiple language servers"
                ));
            }
        }
    }
    Ok(())
}

fn lsp_restart(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let editor_config = cx.editor.config.load();
    let doc = doc!(cx.editor);
    let config = doc
        .language_config()
        .context("LSP not defined for the current document")?;

    let language_servers: Vec<_> = config
        .language_servers
        .iter()
        .map(|ls| ls.name.as_str())
        .collect();
    let language_servers = if args.is_empty() {
        language_servers
    } else {
        let (valid, invalid): (Vec<_>, Vec<_>) = args
            .iter()
            .map(|arg| arg.as_ref())
            .partition(|name| language_servers.contains(name));
        if !invalid.is_empty() {
            let s = if invalid.len() == 1 { "" } else { "s" };
            bail!("Unknown language server{s}: {}", invalid.join(", "));
        }
        valid
    };

    let mut errors = Vec::new();
    for server in language_servers.iter() {
        match cx
            .editor
            .language_servers
            .restart_server(
                server,
                config,
                doc.path(),
                &editor_config.workspace_lsp_roots,
                editor_config.lsp.snippets,
            )
            .transpose()
        {
            // Ignore the executable-not-found error unless the server was explicitly requested
            // in the arguments.
            Err(helix_lsp::Error::ExecutableNotFound(_))
                if !args.iter().any(|arg| arg == server) => {}
            Err(err) => errors.push(err.to_string()),
            _ => (),
        }
    }

    // This collect is needed because refresh_language_server would need to re-borrow editor.
    let document_ids_to_refresh: Vec<DocumentId> = cx
        .editor
        .documents()
        .filter_map(|doc| match doc.language_config() {
            Some(config)
                if config.language_servers.iter().any(|ls| {
                    language_servers
                        .iter()
                        .any(|restarted_ls| restarted_ls == &ls.name)
                }) =>
            {
                Some(doc.id())
            }
            _ => None,
        })
        .collect();

    for document_id in document_ids_to_refresh {
        cx.editor.refresh_language_servers(document_id);
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            "Error restarting language servers: {}",
            errors.join(", ")
        ))
    }
}

fn lsp_stop(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let doc = doc!(cx.editor);

    let language_servers: Vec<_> = doc
        .language_servers()
        .map(|ls| ls.name().to_string())
        .collect();
    let language_servers = if args.is_empty() {
        language_servers
    } else {
        let (valid, invalid): (Vec<_>, Vec<_>) = args
            .iter()
            .map(|arg| arg.to_string())
            .partition(|name| language_servers.contains(name));
        if !invalid.is_empty() {
            let s = if invalid.len() == 1 { "" } else { "s" };
            bail!("Unknown language server{s}: {}", invalid.join(", "));
        }
        valid
    };

    for ls_name in &language_servers {
        cx.editor.language_servers.stop(ls_name);

        for doc in cx.editor.documents_mut() {
            if let Some(client) = doc.remove_language_server_by_name(ls_name) {
                doc.clear_diagnostics_for_language_server(client.id());
                doc.reset_all_inlay_hints();
                doc.inlay_hints_oudated = true;
            }
        }
    }

    Ok(())
}

fn tree_sitter_scopes(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let (view, doc) = current!(cx.editor);
    let text = doc.text().slice(..);

    let pos = doc.selection(view.id).primary().cursor(text);
    let scopes = indent::get_scopes(doc.syntax(), text, pos);

    let contents = format!("```json\n{:?}\n````", scopes);

    let callback = async move {
        let call: job::Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                let contents = ui::Markdown::new(contents, editor.syn_loader.clone());
                let popup = Popup::new("hover", contents).auto_close(true);
                compositor.replace_or_push("hover", popup);
            },
        ));
        Ok(call)
    };

    cx.jobs.callback(callback);

    Ok(())
}

fn tree_sitter_highlight_name(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let (view, doc) = current_ref!(cx.editor);
    let Some(syntax) = doc.syntax() else {
        return Ok(());
    };
    let text = doc.text().slice(..);
    let cursor = doc.selection(view.id).primary().cursor(text);
    let byte = text.char_to_byte(cursor) as u32;
    // Query the same range as the one used in syntax highlighting.
    let range = {
        // Calculate viewport byte ranges:
        let row = text.char_to_line(doc.view_offset(view.id).anchor.min(text.len_chars()));
        // Saturating subs to make it inclusive zero indexing.
        let last_line = text.len_lines().saturating_sub(1);
        let height = view.inner_area(doc).height;
        let last_visible_line = (row + height as usize).saturating_sub(1).min(last_line);
        let start = text.line_to_byte(row.min(last_line)) as u32;
        let end = text.line_to_byte(last_visible_line + 1) as u32;

        start..end
    };

    let loader = cx.editor.syn_loader.load();
    let mut highlighter = syntax.highlighter(text, &loader, range);
    let mut highlights = Vec::new();

    while highlighter.next_event_offset() <= byte {
        let (event, new_highlights) = highlighter.advance();
        if event == helix_core::syntax::HighlightEvent::Refresh {
            highlights.clear();
        }
        highlights.extend(new_highlights);
    }

    let content = highlights
        .into_iter()
        .fold(String::new(), |mut acc, highlight| {
            if !acc.is_empty() {
                acc.push_str(", ");
            }
            acc.push_str(cx.editor.theme.scope(highlight));
            acc
        });

    let callback = async move {
        let call: job::Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                let content = ui::Markdown::new(content, editor.syn_loader.clone());
                let popup = Popup::new("hover", content).auto_close(true);
                compositor.replace_or_push("hover", popup);
            },
        ));
        Ok(call)
    };

    cx.jobs.callback(callback);

    Ok(())
}

fn tree_sitter_layers(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let (view, doc) = current_ref!(cx.editor);
    let Some(syntax) = doc.syntax() else {
        bail!("Syntax information is not available");
    };

    let loader: &helix_core::syntax::Loader = &cx.editor.syn_loader.load();
    let text = doc.text().slice(..);
    let cursor = doc.selection(view.id).primary().cursor(text);
    let byte = text.char_to_byte(cursor) as u32;
    let languages =
        syntax
            .layers_for_byte_range(byte, byte)
            .fold(String::new(), |mut acc, layer| {
                if !acc.is_empty() {
                    acc.push_str(", ");
                }
                acc.push_str(
                    &loader
                        .language(syntax.layer(layer).language)
                        .config()
                        .language_id,
                );
                acc
            });

    let callback = async move {
        let call: job::Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                let content = ui::Markdown::new(languages, editor.syn_loader.clone());
                let popup = Popup::new("hover", content).auto_close(true);
                compositor.replace_or_push("hover", popup);
            },
        ));
        Ok(call)
    };

    cx.jobs.callback(callback);

    Ok(())
}

fn vsplit(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    if args.is_empty() {
        // 叶=窗口:无参分裂 → 在活动叶旁开同 doc 新叶(不再走 core view-tree 分裂)
        crate::job::dispatch_blocking(move |editor, compositor, mut _js| {
            compositor.split_active_leaf(
                editor,
                crate::ui::layout::SplitDir::H,
                crate::compositor::SplitKind::CurrentDoc,
                _js,
            );
        });
    } else {
        open_impl(cx, args, Action::VerticalSplit)?;
    }

    Ok(())
}

fn hsplit(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    if args.is_empty() {
        // 叶=窗口:无参分裂 → 下侧同 doc 新叶
        crate::job::dispatch_blocking(move |editor, compositor, mut _js| {
            compositor.split_active_leaf(
                editor,
                crate::ui::layout::SplitDir::V,
                crate::compositor::SplitKind::CurrentDoc,
                _js,
            );
        });
    } else {
        open_impl(cx, args, Action::HorizontalSplit)?;
    }

    Ok(())
}

fn vsplit_new(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    crate::commands::new_scratch_leaf(crate::ui::layout::SplitDir::H);

    Ok(())
}

fn hsplit_new(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    crate::commands::new_scratch_leaf(crate::ui::layout::SplitDir::V);

    Ok(())
}

// ── DAP：把"只有键位"的动作接成 `:` 命令（`:` 补全能看见 = 找得到） ──

fn debug_output(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::job::dispatch_blocking(|editor, compositor, js| {
            crate::commands::dap::debug_output_open_in_layout(editor, compositor, js);
        });
    }
    Ok(())
}

fn debug_layout(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    crate::commands::dap::debug_layout_command(cx, args, event)
}

fn debug_output_clear(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::debug_output_clear(cx.editor);
    }
    Ok(())
}

fn debug_breakpoints(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::debug_breakpoints_picker(cx);
    }
    Ok(())
}

fn debug_exception_filters(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::debug_exception_filters_picker(cx);
    }
    Ok(())
}

fn debug_add_watch(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let expr = if args.is_empty() {
            None
        } else {
            Some(args.join(" "))
        };
        crate::commands::dap::add_watch(cx, expr);
    }
    Ok(())
}

fn debug_clear_watches(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::clear_watches(cx);
    }
    Ok(())
}

fn debug_copy_value(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::copy_value(cx);
    }
    Ok(())
}

fn debug_set_value(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let value = args.join(" ");
        if value.trim().is_empty() {
            bail!("debug-set-value: 需要一个值");
        }
        crate::commands::dap::set_value(cx, value);
    }
    Ok(())
}

fn debug_expand(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::set_expanded(cx, true);
    }
    Ok(())
}

fn debug_collapse(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::set_expanded(cx, false);
    }
    Ok(())
}

fn debug_disassemble(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let args: Vec<String> = args.into_iter().map(|s| s.to_string()).collect();
        crate::commands::dap::disassemble(cx, &args);
    }
    Ok(())
}

fn debug_memory(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let args: Vec<String> = args.into_iter().map(|s| s.to_string()).collect();
        crate::commands::dap::memory(cx, &args);
    }
    Ok(())
}

fn debug_modules(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::modules_picker(cx, false);
    }
    Ok(())
}

fn debug_loaded_sources(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::modules_picker(cx, true);
    }
    Ok(())
}

fn debug_exception_info(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::exception_info(cx);
    }
    Ok(())
}

fn debug_function_breakpoint(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::function_breakpoint(cx, args.join(" "));
    }
    Ok(())
}

fn debug_pause(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_pause(&mut c);
    }
    Ok(())
}

fn debug_step_back(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_step_back(&mut c);
    }
    Ok(())
}

fn debug_reverse_continue(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_reverse_continue(&mut c);
    }
    Ok(())
}

fn debug_terminate_thread(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_terminate_thread(&mut c);
    }
    Ok(())
}

fn debug_restart_frame(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_restart_frame(&mut c);
    }
    Ok(())
}

fn debug_switch_thread(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_switch_thread(&mut c);
    }
    Ok(())
}

fn debug_switch_stack_frame(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_switch_stack_frame(&mut c);
    }
    Ok(())
}

fn debug_edit_condition(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_edit_condition(&mut c);
    }
    Ok(())
}

fn debug_edit_log(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_edit_log(&mut c);
    }
    Ok(())
}

fn debug_enable_exceptions(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_enable_exceptions(&mut c);
    }
    Ok(())
}

fn debug_disable_exceptions(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        let mut c = crate::commands::Context {
            editor: cx.editor,
            count: None,
            register: None,
            callback: Vec::new(),
            on_next_key_callback: None,
            jobs: cx.jobs,
            js: cx.js.as_deref_mut(),
        };
        crate::commands::dap::dap_disable_exceptions(&mut c);
    }
    Ok(())
}

fn debug_toggle_breakpoint(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_toggle_breakpoint(cx);
    }
    Ok(())
}

fn debug_continue(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_request(cx, "continue");
    }
    Ok(())
}

fn debug_next(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_request(cx, "next");
    }
    Ok(())
}

fn debug_step_in(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_request(cx, "step_in");
    }
    Ok(())
}

fn debug_step_out(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_request(cx, "step_out");
    }
    Ok(())
}

fn debug_terminate(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_request(cx, "terminate");
    }
    Ok(())
}

fn debug_detach(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::dap_detach_impl(cx.editor, cx.jobs);
    }
    Ok(())
}

fn debug_restart(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_request(cx, "restart");
    }
    Ok(())
}

fn debug_variables(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_variables(cx);
    }
    Ok(())
}

fn debug_sessions(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::dap::typed_sessions(cx);
    }
    Ok(())
}

/// `:debug-eval <expr>`：在当前栈帧求值，结果显示在状态栏。
///
/// **不阻塞**：请求丢后台任务，回主线程再写状态栏。以前这里是 `helix_lsp::block_on(...)`
/// —— 求值要等 adapter 一来一回，而 `debug-eval` 又是最常用的手输命令，卡的就是它。
fn parse_step_granularity(raw: &str) -> anyhow::Result<Option<String>> {
    match raw.to_lowercase().as_str() {
        "default" | "auto" | "none" => Ok(None),
        "line" | "statement" | "instruction" => Ok(Some(raw.to_lowercase())),
        _ => bail!("用法: :debug-step-granularity [line|statement|instruction|default]"),
    }
}

fn debug_step_granularity(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let Some(debugger) = cx.editor.debug_adapters.get_active_client_mut() else {
        bail!("没有活动调试会话（先 :debug-start）");
    };
    if args.is_empty() {
        let current = debugger
            .stepping_granularity()
            .unwrap_or_else(|| "default".to_string());
        cx.editor.set_status(format!("step granularity: {current}"));
        return Ok(());
    }
    let granularity = parse_step_granularity(&args[0])?;
    if granularity.is_some()
        && !debugger
            .caps
            .as_ref()
            .and_then(|c| c.supports_stepping_granularity)
            .unwrap_or(false)
    {
        bail!("这个 adapter 不支持 steppingGranularity");
    }
    debugger.set_stepping_granularity(granularity.clone());
    cx.editor.set_status(format!(
        "step granularity: {}",
        granularity.unwrap_or_else(|| "default".to_string())
    ));
    Ok(())
}

fn debug_eval(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let expr = args.join(" ");
    if expr.trim().is_empty() {
        crate::commands::dap::eval_prompt(cx);
    } else {
        crate::commands::dap::eval_expression(cx, expr);
    }
    Ok(())
}

fn debug_start(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let mut args: Vec<_> = args.into_iter().collect();
    // `:debug-start --release` 只对**语言模板 / 项目检测**那条路生效
    // （launch.toml 的 build 请自己写 profile；要 `${cargoProfile}` 就写 --release 的 build）
    let release = args.first().is_some_and(|a| a == "--release");
    if release {
        args.remove(0);
    }
    let name = match args.len() {
        0 => None,
        _ => Some(args.remove(0)),
    };
    dap_start_impl(cx, name.as_deref(), None, Some(args), release)
}

/// `:debug-build [--release]`：按项目检测 / launch 配置里的 `build` 跑一次构建（不启动会话）。
fn debug_build(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let release = args.first().is_some_and(|a| a == "--release");
    crate::commands::dap::dap_build_run(cx.editor, cx.jobs, release, None, None);
    Ok(())
}

/// `:debug-log [n|clear]`：把最近 n 条（默认全部）DAP 协议流水开成临时 buffer。
///
/// 比翻 `~/.cache/helix/helix.log` 快得多：`-vv` 才有日志，而这条命令当场就能看。
/// `:lint [name]`：跑已装的 linter 配方（gcc 风格输出 → 编辑器诊断）。
fn lint_cmd(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    match crate::lint::run(cx.editor, args.first()) {
        Ok(msg) => cx.editor.set_status(msg),
        Err(e) => cx.editor.set_error(format!("lint: {e:#}")),
    }
    Ok(())
}

/// `:keys`：当前层键位表的 picker 浮窗（which-key 提示里"还有 N 个（:keys 看全部）"的落点）。
fn keys_help_cmd(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        // typed 命令没有 Compositor，交给 job 回调里 push picker。
        let callback: crate::job::Callback =
            crate::job::Callback::EditorCompositor(Box::new(|editor, compositor, js| {
                let picker = crate::commands::keymap_help_picker(editor, js);
                compositor.push(Box::new(overlaid(picker)));
            }));
        cx.jobs.callback(async move { Ok(callback) });
    }
    Ok(())
}

/// `:keys-buffer`：把当前层完整键位表开成可搜索/可复制的 buffer。
fn keys_help_buffer_cmd(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event == PromptEvent::Validate {
        crate::commands::keys_help_buffer(cx.editor, cx.js.as_deref_mut());
    }
    Ok(())
}

fn debug_log(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let arg = args.first();
    if arg == Some("clear") {
        helix_dap::transcript::clear();
        cx.editor.set_status("DAP 流水已清空");
        return Ok(());
    }
    let n = arg.and_then(|a| a.parse::<usize>().ok()).unwrap_or(0);
    let lines = helix_dap::transcript::tail(n);
    if lines.is_empty() {
        bail!("DAP 流水为空（还没有调试会话，或者已经被 clear）");
    }
    let mut text = String::from("// DAP transcript (newest last) — `:debug-log N` 只看最近 N 条\n");
    for l in &lines {
        text.push_str(l);
        text.push('\n');
    }
    // 用一个**无路径的临时文档**装流水（`:new` 同款；不会被自动保存）。
    // **复用**同一个 buffer：早先每次都 `new_file` ⇒ 敲三次就有三个无名 buffer。
    let reuse = cx
        .editor
        .debug_log_doc
        .filter(|id| cx.editor.documents.contains_key(id));
    match reuse {
        Some(id) => cx.editor.switch(id, helix_view::editor::Action::Replace),
        None => {
            cx.editor.new_file(helix_view::editor::Action::Replace);
            let (_, doc) = helix_view::current!(cx.editor);
            cx.editor.debug_log_doc = Some(doc.id());
        }
    }
    {
        let (view, doc) = helix_view::current!(cx.editor);
        let transaction = helix_core::Transaction::change(
            doc.text(),
            std::iter::once((0, 0, Some(text.as_str().into()))),
        );
        doc.apply(&transaction, view.id);
        doc.mark_saved_now(); // 生成的内容不算"未保存修改"（不然 `:q` 会拦）
    }
    cx.editor.set_status(format!("DAP 流水 {} 条", lines.len()));
    Ok(())
}

/// `:debug-source`：取 adapter 提供的源码（JIT/反汇编/远程）到临时 buffer。
///
/// 正常本地文件直接打开；只有 `sourceReference`（或本地路径不存在）才发 DAP `source`
/// 请求。内容复用同一个无名 buffer，避免每敲一次多一个窗口。
fn debug_source(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let Some(debugger) = cx.editor.debug_adapters.get_active_client() else {
        bail!("没有活动调试会话（先 :debug-start）");
    };
    let Some(frame) = debugger.current_stack_frame().cloned() else {
        bail!("当前没有停止的栈帧");
    };
    let Some(source) = frame.source.clone() else {
        bail!("当前帧没有源码信息（adapter 未提供 source）");
    };
    // 本地有真实文件且 adapter 没有要求 sourceReference ⇒ 直接打开本地文件。
    if source.source_reference.is_none() {
        if let Some(path) = source.path.clone() {
            if path.exists() {
                cx.editor.open(&path, helix_view::editor::Action::Replace)?;
                return Ok(());
            }
        }
    }
    let handle = debugger.handle();
    let line = Some(frame.line);
    let column = Some(frame.column);
    let job = Box::pin(async move {
        let response = handle.source(source, line, column).await?;
        let call: crate::job::Callback =
            crate::job::Callback::EditorCompositor(Box::new(move |editor, _compositor, _js| {
                let text = response.content;
                let reuse = editor
                    .debug_source_doc
                    .filter(|id| editor.documents.contains_key(id));
                match reuse {
                    Some(id) => editor.switch(id, helix_view::editor::Action::Replace),
                    None => {
                        editor.new_file(helix_view::editor::Action::Replace);
                        let (_, doc) = helix_view::current!(editor);
                        editor.debug_source_doc = Some(doc.id());
                    }
                }
                {
                    let (view, doc) = helix_view::current!(editor);
                    let transaction = helix_core::Transaction::change(
                        doc.text(),
                        std::iter::once((0, 0, Some(text.as_str().into()))),
                    );
                    doc.apply(&transaction, view.id);
                    doc.mark_saved_now();
                }
                editor.set_status(format!("DAP source: {} 行", text.lines().count()));
            }));
        Ok(call)
    });
    cx.jobs.callback(job);
    Ok(())
}

/// `:debug-breakpoint-locations`：查询当前行所有可打断点的位置并选择。
fn debug_breakpoint_locations(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let mut c = crate::commands::Context {
        editor: cx.editor,
        count: None,
        register: None,
        callback: Vec::new(),
        on_next_key_callback: None,
        jobs: cx.jobs,
        js: cx.js.as_deref_mut(),
    };
    crate::commands::dap::dap_breakpoint_locations(&mut c);
    Ok(())
}

/// `:debug-run-to-cursor`：跑到光标所在行（临时断点 + continue）。
fn debug_run_to_cursor(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let mut c = crate::commands::Context {
        editor: cx.editor,
        count: None,
        register: None,
        callback: Vec::new(),
        on_next_key_callback: None,
        jobs: cx.jobs,
        js: cx.js.as_deref_mut(),
    };
    crate::commands::dap::dap_run_to_cursor(&mut c);
    Ok(())
}

/// `:debug-eval-under-cursor`：对光标下的标识符求值（结果进状态栏）。
fn debug_eval_under_cursor(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let mut c = crate::commands::Context {
        editor: cx.editor,
        count: None,
        register: None,
        callback: Vec::new(),
        on_next_key_callback: None,
        jobs: cx.jobs,
        js: cx.js.as_deref_mut(),
    };
    crate::commands::dap::dap_eval_under_cursor(&mut c);
    Ok(())
}

fn debug_step_in_targets(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let mut c = crate::commands::Context {
        editor: cx.editor,
        count: None,
        register: None,
        callback: Vec::new(),
        on_next_key_callback: None,
        jobs: cx.jobs,
        js: cx.js.as_deref_mut(),
    };
    crate::commands::dap::dap_step_in_targets(&mut c);
    Ok(())
}

fn debug_goto_targets(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let mut c = crate::commands::Context {
        editor: cx.editor,
        count: None,
        register: None,
        callback: Vec::new(),
        on_next_key_callback: None,
        jobs: cx.jobs,
        js: cx.js.as_deref_mut(),
    };
    crate::commands::dap::dap_goto_targets(&mut c);
    Ok(())
}

fn debug_remote(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let mut args: Vec<_> = args.into_iter().collect();
    let address = match args.len() {
        0 => None,
        _ => Some(args.remove(0).parse()?),
    };
    let name = match args.len() {
        0 => None,
        _ => Some(args.remove(0)),
    };
    dap_start_impl(cx, name.as_deref(), address, Some(args), false)
}

fn abort_goto_line_number_preview(cx: &mut compositor::Context) {
    if let Some(last_selection) = cx.editor.last_selection.take() {
        let scrolloff = cx.editor.config().scrolloff;

        let (view, doc) = current!(cx.editor);
        doc.set_selection(view.id, last_selection);
        view.ensure_cursor_in_view(doc, scrolloff);
    }
}

fn update_goto_line_number_preview(cx: &mut compositor::Context, args: Args) -> anyhow::Result<()> {
    cx.editor.last_selection.get_or_insert_with(|| {
        let (view, doc) = current!(cx.editor);
        doc.selection(view.id).clone()
    });

    let scrolloff = cx.editor.config().scrolloff;
    let line = args[0].parse::<usize>()?;
    goto_line_without_jumplist(
        cx.editor,
        NonZeroUsize::new(line),
        if cx.editor.mode == Mode::Select {
            Movement::Extend
        } else {
            Movement::Move
        },
    );

    let (view, doc) = current!(cx.editor);
    view.ensure_cursor_in_view(doc, scrolloff);

    Ok(())
}

pub(super) fn goto_line_number(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    match event {
        PromptEvent::Abort => abort_goto_line_number_preview(cx),
        PromptEvent::Validate => {
            // If we are invoked directly via a keybinding, Validate is
            // sent without any prior Update events. Ensure the cursor
            // is moved to the appropriate location.
            update_goto_line_number_preview(cx, args)?;

            let last_selection = cx
                .editor
                .last_selection
                .take()
                .expect("update_goto_line_number_preview should always set last_selection");

            let (view, doc) = current!(cx.editor);
            view.push_jump(doc, (doc.id(), last_selection));
        }

        // When a user hits backspace and there are no numbers left,
        // we can bring them back to their original selection. If they
        // begin typing numbers again, we'll start a new preview session.
        PromptEvent::Update if args.is_empty() => abort_goto_line_number_preview(cx),
        PromptEvent::Update => update_goto_line_number_preview(cx, args)?,
    }

    Ok(())
}

// Fetch the current value of a config option and output as status.
fn get_option(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let key = &args[0].to_lowercase();
    let key_error = || anyhow::anyhow!("Unknown key `{}`", key);

    let config = serde_json::json!(cx.editor.config().deref());
    let pointer = format!("/{}", key.replace('.', "/"));
    let value = config.pointer(&pointer).ok_or_else(key_error)?;

    cx.editor.set_status(value.to_string());
    Ok(())
}

/// Change config at runtime. Access nested values by dot syntax, for
/// example to disable smart case search, use `:set search.smart-case false`.
fn set_option(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let (key, arg) = (&args[0].to_lowercase(), args[1].trim());

    let key_error = || anyhow::anyhow!("Unknown key `{}`", key);
    let field_error = |_| anyhow::anyhow!("Could not parse field `{}`", arg);

    let mut config = serde_json::json!(&cx.editor.config().deref());
    let pointer = format!("/{}", key.replace('.', "/"));
    let value = config.pointer_mut(&pointer).ok_or_else(key_error)?;

    *value = if value.is_string() {
        // JSON strings require quotes, so we can't .parse() directly
        Value::String(arg.to_string())
    } else {
        arg.parse().map_err(field_error)?
    };
    let config = serde_json::from_value(config).map_err(field_error)?;

    cx.editor
        .config_events
        .0
        .send(ConfigEvent::Update(config))?;
    Ok(())
}

fn plugin_target(input: &str) -> anyhow::Result<(&str, &str)> {
    let (plugin, key) = input
        .split_once('.')
        .ok_or_else(|| anyhow::anyhow!("用法: <plugin>.<key>（例如 demo.inline_values）"))?;
    if plugin.is_empty() || key.is_empty() || key.contains('.') {
        bail!("用法: <plugin>.<key>（例如 demo.inline_values）");
    }
    Ok((plugin, key))
}

fn plugin_value(raw: &str, ftype: &str) -> anyhow::Result<Value> {
    match ftype {
        "boolean" => match raw {
            "true" | "1" | "on" => Ok(Value::Bool(true)),
            "false" | "0" | "off" => Ok(Value::Bool(false)),
            _ => bail!("期望 boolean（true/false），得到 {raw:?}"),
        },
        "number" => {
            let n = raw
                .parse::<f64>()
                .map_err(|_| anyhow!("期望 number，得到 {raw:?}"))?;
            serde_json::Number::from_f64(n)
                .map(Value::Number)
                .ok_or_else(|| anyhow!("期望 number，得到 {raw:?}"))
        }
        "array" => serde_json::from_str::<Value>(raw)
            .ok()
            .filter(Value::is_array)
            .or_else(|| {
                Some(Value::Array(
                    raw.split(',')
                        .map(|s| Value::String(s.trim().to_string()))
                        .collect(),
                ))
            })
            .ok_or_else(|| anyhow!("期望 array，得到 {raw:?}")),
        _ => Ok(Value::String(raw.to_string())),
    }
}

/// 运行时修改插件配置：`:plugin-set demo.inline_values true`。
fn plugin_set(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let (plugin, key) = plugin_target(&args[0])?;
    let raw = args.get(1).map(|s| s.trim()).unwrap_or_default();
    if raw.is_empty() {
        bail!("用法: :plugin-set {plugin}.{key} <value>");
    }
    let host = cx
        .js
        .as_deref_mut()
        .ok_or_else(|| anyhow!("没有 JS 宿主，插件配置不可用"))?;
    let schema = host
        .plugin_config_schema(plugin)
        .ok_or_else(|| anyhow!("没有插件配置 {plugin}"))?;
    let ftype = schema
        .get(key)
        .and_then(|v| v.as_object())
        .and_then(|v| v.get("type"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("没有插件配置 {plugin}.{key}"))?;
    let value = plugin_value(raw, ftype)?;
    host.set_plugin_config(plugin, key, value.clone())
        .map_err(anyhow::Error::msg)?;
    cx.editor.set_status(format!("{plugin}.{key} = {value}"));
    Ok(())
}

/// 切换布尔插件配置：`:plugin-toggle demo.inline_values`。
fn plugin_toggle(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let (plugin, key) = plugin_target(&args[0])?;
    let host = cx
        .js
        .as_deref_mut()
        .ok_or_else(|| anyhow!("没有 JS 宿主，插件配置不可用"))?;
    let current = host
        .plugin_config_value(plugin, key)
        .ok_or_else(|| anyhow!("没有插件配置 {plugin}.{key}"))?;
    let Some(flag) = current.as_bool() else {
        bail!("{plugin}.{key} 不是 boolean，不能用 :plugin-toggle");
    };
    host.set_plugin_config(plugin, key, Value::Bool(!flag))
        .map_err(anyhow::Error::msg)?;
    cx.editor.set_status(format!("{plugin}.{key} = {}", !flag));
    Ok(())
}

/// Toggle boolean config option at runtime. Access nested values by dot
/// syntax, for example to toggle smart case search, use `:toggle search.smart-
/// case`.
fn toggle_option(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let key = &args[0].to_lowercase();

    let key_error = || anyhow::anyhow!("Unknown key `{}`", key);

    let mut config = serde_json::json!(&cx.editor.config().deref());
    let pointer = format!("/{}", key.replace('.', "/"));
    let value = config.pointer_mut(&pointer).ok_or_else(key_error)?;

    *value = match value {
        Value::Bool(ref value) => {
            ensure!(
                args.len() == 1,
                "Bad arguments. For boolean configurations use: `:toggle {key}`"
            );
            Value::Bool(!value)
        }
        Value::String(ref value) => {
            ensure!(
                args.len() == 2,
                "Bad arguments. For string configurations use: `:toggle {key} val1 val2 ...`",
            );
            // For string values, parse the input according to normal command line rules.
            let values: Vec<_> = command_line::Tokenizer::new(&args[1], true)
                .map(|res| res.map(|token| token.content))
                .collect::<Result<_, _>>()
                .map_err(|err| anyhow!("failed to parse values: {err}"))?;

            Value::String(
                values
                    .iter()
                    .skip_while(|e| *e != value)
                    .nth(1)
                    .map(AsRef::as_ref)
                    .unwrap_or_else(|| &values[0])
                    .to_string(),
            )
        }
        Value::Null => bail!("Configuration {key} cannot be toggled"),
        Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            ensure!(
                args.len() == 2,
                "Bad arguments. For {kind} configurations use: `:toggle {key} val1 val2 ...`",
                kind = match value {
                    Value::Number(_) => "number",
                    Value::Array(_) => "array",
                    Value::Object(_) => "object",
                    _ => unreachable!(),
                }
            );
            // For numbers, arrays and objects, parse each argument with
            // `serde_json::StreamDeserializer`.
            let values: Vec<Value> = serde_json::Deserializer::from_str(&args[1])
                .into_iter()
                .collect::<Result<_, _>>()
                .map_err(|err| anyhow!("failed to parse value: {err}"))?;

            if let Some(wrongly_typed_value) = values
                .iter()
                .find(|v| std::mem::discriminant(*v) != std::mem::discriminant(&*value))
            {
                bail!("value '{wrongly_typed_value}' has a different type than '{value}'");
            }

            values
                .iter()
                .skip_while(|e| *e != value)
                .nth(1)
                .unwrap_or(&values[0])
                .clone()
        }
    };

    let status = format!("'{key}' is now set to {value}");
    let config = serde_json::from_value(config)
        .map_err(|err| anyhow::anyhow!("Failed to parse config: {err}"))?;

    cx.editor
        .config_events
        .0
        .send(ConfigEvent::Update(config))?;
    cx.editor.set_status(status);
    Ok(())
}

/// Change the language of the current buffer at runtime.
fn language(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    if args.is_empty() {
        let doc = doc!(cx.editor);
        let language = &doc.language_name().unwrap_or(DEFAULT_LANGUAGE_NAME);
        cx.editor.set_status(language.to_string());
        return Ok(());
    }

    let doc = doc_mut!(cx.editor);

    let loader = cx.editor.syn_loader.load();
    if &args[0] == DEFAULT_LANGUAGE_NAME {
        doc.set_language(None, &loader)
    } else {
        doc.set_language_by_language_id(&args[0], &loader)?;
    }
    doc.detect_indent_and_line_ending();

    let id = doc.id();
    cx.editor.refresh_language_servers(id);
    let doc = doc_mut!(cx.editor);
    let diagnostics =
        Editor::doc_diagnostics(&cx.editor.language_servers, &cx.editor.diagnostics, doc);
    doc.replace_diagnostics(diagnostics, &[], None);
    Ok(())
}

fn sort(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let scrolloff = cx.editor.config().scrolloff;
    let (view, doc) = current!(cx.editor);
    let text = doc.text().slice(..);

    let selection = doc.selection(view.id);

    if selection.len() == 1 {
        bail!("Sorting requires multiple selections. Hint: split selection first");
    }

    let mut fragments: Vec<_> = selection
        .slices(text)
        .map(|fragment| fragment.chunks().collect())
        .collect();

    fragments.sort_by(
        match (args.has_flag("insensitive"), args.has_flag("reverse")) {
            (true, true) => |a: &Tendril, b: &Tendril| b.to_lowercase().cmp(&a.to_lowercase()),
            (true, false) => |a: &Tendril, b: &Tendril| a.to_lowercase().cmp(&b.to_lowercase()),
            (false, true) => |a: &Tendril, b: &Tendril| b.cmp(a),
            (false, false) => |a: &Tendril, b: &Tendril| a.cmp(b),
        },
    );

    let transaction = Transaction::change(
        doc.text(),
        selection
            .into_iter()
            .zip(fragments)
            .map(|(s, fragment)| (s.from(), s.to(), Some(fragment))),
    );

    doc.apply(&transaction, view.id);
    doc.append_changes_to_history(view);
    view.ensure_cursor_in_view(doc, scrolloff);

    Ok(())
}

fn reflow(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let scrolloff = cx.editor.config().scrolloff;
    let (view, doc) = current!(cx.editor);

    // Find the text_width by checking the following sources in order:
    //   - The passed argument in `args`
    //   - The configured text-width for this language in languages.toml
    //   - The configured text-width in the config.toml
    let text_width: usize = args
        .first()
        .map(|num| num.parse::<usize>())
        .transpose()?
        .unwrap_or_else(|| doc.text_width());

    let rope = doc.text();

    let selection = doc.selection(view.id);
    let transaction = Transaction::change_by_selection(rope, selection, |range| {
        let fragment = range.fragment(rope.slice(..));
        let reflowed_text = helix_core::wrap::reflow_hard_wrap(&fragment, text_width);

        (range.from(), range.to(), Some(reflowed_text))
    });

    doc.apply(&transaction, view.id);
    doc.append_changes_to_history(view);
    view.ensure_cursor_in_view(doc, scrolloff);

    Ok(())
}

fn tree_sitter_subtree(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let (view, doc) = current!(cx.editor);

    if let Some(syntax) = doc.syntax() {
        let primary_selection = doc.selection(view.id).primary();
        let text = doc.text();
        let from = text.char_to_byte(primary_selection.from()) as u32;
        let to = text.char_to_byte(primary_selection.to()) as u32;
        if let Some(selected_node) = syntax.descendant_for_byte_range(from, to) {
            let mut contents = String::from("```tsq\n");
            helix_core::syntax::pretty_print_tree(&mut contents, selected_node)?;
            contents.push_str("\n```");

            let callback = async move {
                let call: job::Callback = Callback::EditorCompositor(Box::new(
                    move |editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                        let contents = ui::Markdown::new(contents, editor.syn_loader.clone());
                        let popup = Popup::new("hover", contents).auto_close(true);
                        compositor.replace_or_push("hover", popup);
                    },
                ));
                Ok(call)
            };

            cx.jobs.callback(callback);
        }
    }

    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum ConfigOpenTarget {
    Init(std::path::PathBuf),
    Legacy(std::path::PathBuf),
    CreateInit(std::path::PathBuf),
}

fn config_open_target(
    init: std::path::PathBuf,
    legacy: Option<std::path::PathBuf>,
) -> ConfigOpenTarget {
    if init.is_file() {
        return ConfigOpenTarget::Init(init);
    }
    // 有 legacy config.toml 时不要创建空 init.js：init.js 一旦存在就会成为唯一入口，
    // 原来的 config.toml 会被整体忽略。让用户显式 :config-migrate write。
    if let Some(config) = legacy.filter(|p| p.is_file()) {
        return ConfigOpenTarget::Legacy(config);
    }
    ConfigOpenTarget::CreateInit(init)
}

fn open_config(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let init = helix_loader::config_dir().join("init.js");
    match config_open_target(init, helix_loader::config_file_opt()) {
        ConfigOpenTarget::Init(path) => {
            cx.editor.open(&path, Action::Replace)?;
        }
        ConfigOpenTarget::Legacy(path) => {
            cx.editor.open(&path, Action::Replace)?;
            cx.editor.set_status(
                "init.js 不存在；:config-migrate write 可从当前配置生成（直接创建空 init.js 会忽略 config.toml）",
            );
        }
        ConfigOpenTarget::CreateInit(path) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(
                &path,
                "// ~/.config/helix/init.js\n\
                 // 启动期声明式配置（可选）：\n\
                 // helix.setup({ editor: { scrolloff: 8 }, theme: \"onedark\" });\n\
                 \n\
                 // 运行期插件入口：\n\
                 // helix.load(\"filetree\");\n\
                 // helix.load(\"statusline\");\n",
            )?;
            cx.editor.open(&path, Action::Replace)?;
            cx.editor.set_status("已创建 init.js");
        }
    }
    Ok(())
}

fn open_workspace_config(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    cx.editor
        .open(&helix_loader::workspace_config_file(), Action::Replace)?;
    Ok(())
}

/// 把一段文本放进新的无名 buffer（scratch）。与 `:read` 同一套事务写法 ——
/// 不走临时文件，`:js-log` 看完直接丢弃即可。
fn show_scratch(cx: &mut compositor::Context, text: &str) -> anyhow::Result<()> {
    cx.editor.new_file(Action::Replace);
    let (view, doc) = current!(cx.editor);
    let text = Tendril::from(text);
    let transaction = Transaction::insert(doc.text(), doc.selection(view.id), text);
    doc.apply(&transaction, view.id);
    doc.append_changes_to_history(view);
    Ok(())
}

/// `:js-log [level]` —— 插件日志（最近 500 条：插件自己 `helix.log()` 的 + 所有插件失败）。
///
/// 为什么是**核心命令**而不是插件：插件坏了才最需要看日志。用无依赖的 scratch buffer，
/// 内容是纯文本（`:w` 即可落盘）。
///
/// `level` = `error|warn|info|debug`，语义是"**至少**这么严重"（`:js-log warn` = warn + error，
/// 日志的通行惯例）；省略 = 全部。认不出的级别**报错**而不是静默退化成"全部"
/// —— 否则用户会以为过滤生效了、只是恰好没有条目。
fn js_log(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let min = match args.first() {
        None => None,
        Some(raw) => match helix_js::log::Level::parse(raw) {
            Some(level) => Some(level),
            None => {
                return Err(anyhow!(
                    "级别要 error / warn / info / debug（省略 = 全部），收到 '{}'",
                    raw
                ))
            }
        },
    };
    let text = cx
        .session_state()
        .map(|st| helix_js::log::format_filtered_in(&st, min))
        .unwrap_or_else(|| "（无 JS 宿主）\n".to_string());
    show_scratch(cx, &text)
}

fn js_log_clear(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let n = cx
        .session_state()
        .map(|st| helix_js::log::clear_in(&st))
        .unwrap_or(0);
    cx.editor.set_status(format!("插件日志已清空（{n} 条）"));
    Ok(())
}

/// `:js <expr>` —— 在活动插件宿主里求值，结果写状态栏。
///
/// 用户手输 ⇒ 信任上下文（`permissions::with_user_context`），fs/process 不询问。
/// 引擎不能已借出 ⇒ 只在命令边界执行（命令行本来就是）。
fn js_eval(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let expr = args.first().unwrap_or("").trim();
    if expr.is_empty() {
        return Err(anyhow!("用法: :js <expression>（例 :js helix.cwd()）"));
    }
    let out = match cx.js.as_deref_mut() {
        Some(host) => {
            let st = host.state_rc().clone();
            helix_js::with_user_context(&st, || host.eval(expr))
        }
        None => Err("没有 JS 宿主".to_string()),
    };
    match out {
        Ok(text) => cx.editor.set_status(format!("= {text}")),
        Err(err) => return Err(anyhow!("{err}")),
    }
    Ok(())
}

/// `:js-advice` —— 列出当前的 native advice / override（谁 advise 了谁）。
fn js_advice(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let rows = match cx.js.as_deref() {
        Some(host) => helix_js::advice::summary(host.state()),
        None => Vec::new(),
    };
    if rows.is_empty() {
        cx.editor.set_status("js-advice: 没有 advice / override");
        return Ok(());
    }
    let mut text = String::from("native command advice\n");
    for (command, phase, owner) in rows {
        text.push_str(&format!(
            "  {command:<28} {phase:<9} {}\n",
            owner.as_deref().unwrap_or("<no owner>")
        ));
    }
    show_scratch(cx, &text)
}

fn open_log(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    cx.editor.open(&helix_loader::log_file(), Action::Replace)?;
    Ok(())
}

fn parse_config_reload_arg(arg: &str) -> anyhow::Result<bool> {
    match arg.trim() {
        "" => Ok(false),
        "all" => Ok(true),
        other => anyhow::bail!("用法: :config-reload [all]（当前参数: {other}）"),
    }
}

fn refresh_config(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let full = parse_config_reload_arg(&args.join(" "))?;
    let event = if full {
        ConfigEvent::RefreshAndReloadPlugins
    } else {
        ConfigEvent::Refresh
    };
    cx.editor.config_events.0.send(event)?;
    Ok(())
}

/// 为 `:config-explain` / `:config-migrate` 重新加载一份配置视图。
///
/// 完整 `Config` 只存在 `Application` 里，`compositor::Context` 拿不到；
/// 这两个命令本来就是“看磁盘上的最终配置”，重新加载最直接。
fn config_for_inspection() -> anyhow::Result<crate::config::Config> {
    match crate::config::Config::load_default() {
        Ok(config) => Ok(config),
        Err(crate::config::ConfigLoadError::Error(err))
            if err.kind() == std::io::ErrorKind::NotFound =>
        {
            Ok(crate::config::Config::default())
        }
        Err(err) => Err(anyhow::anyhow!("{err}")),
    }
}

/// `:config-check` —— 重新走一遍 config.toml + init.js setup + 语言 loader，
/// 只报告结果，不替换当前运行中的配置。
fn pane_close(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::job::dispatch_blocking(|editor, compositor, js| {
        compositor.close_active_leaf(editor, false, js);
    });
    Ok(())
}

fn force_pane_close(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::job::dispatch_blocking(|editor, compositor, js| {
        compositor.close_active_leaf(editor, true, js);
    });
    Ok(())
}

fn content_hide(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::job::dispatch_blocking(|editor, compositor, js| {
        compositor.hide_active_pane(editor, js);
    });
    Ok(())
}

fn content_close(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::job::dispatch_blocking(|editor, compositor, js| {
        compositor.kill_active_content(editor, js);
    });
    Ok(())
}

fn config_check(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    match crate::config::Config::load_default() {
        Ok(config) => {
            match helix_core::config::user_lang_loader_with_setup(
                &cx.editor.workspace_trust,
                config.init_language_setup.as_ref(),
            ) {
                Ok(_) => {
                    let mut msg = String::from("config OK");
                    if config.init_setup.is_some() {
                        msg.push_str("; init.js setup 已应用");
                    }
                    if config.init_language_setup.is_some() {
                        msg.push_str("; init.js languages/grammars 已应用");
                    }
                    let init_exists = helix_loader::config_dir().join("init.js").is_file();
                    let toml_exists =
                        helix_loader::config_file_opt().is_some_and(|path| path.is_file());
                    if init_exists && toml_exists {
                        msg.push_str("; config.toml 已忽略（init.js 为唯一入口）");
                    } else if toml_exists {
                        msg.push_str("; 正在使用兼容 config.toml，建议 :config-migrate write");
                    }
                    cx.editor.set_status(msg);
                }
                Err(err) => cx
                    .editor
                    .set_error(format!("config check: language loader: {err}")),
            }
        }
        Err(crate::config::ConfigLoadError::Error(err))
            if err.kind() == std::io::ErrorKind::NotFound =>
        {
            // 与启动路径一致：没有 config.toml / init.js 时用默认配置。
            cx.editor
                .set_status("config OK (defaults; no config.toml/init.js)");
        }
        Err(err) => cx.editor.set_error(format!("config check: {err}")),
    }

    Ok(())
}

/// `:config-explain <路径>` —— 显示最终值以及它是否来自 init.js。
fn config_explain(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let path = args.join(" ");
    let config = config_for_inspection()?;
    let text = config.explain_path(&path).map_err(anyhow::Error::msg)?;
    show_scratch(cx, &text)
}

/// `:config-migrate` —— 把当前生效配置导出成 `helix.setup({...})`。
///
/// 默认只写 scratch buffer 供审阅；`:config-migrate write` 会写入
/// `~/.config/helix/init.js`，覆盖前自动备份为 `init.js.bak.<时间戳>`。
/// languages/grammar 目前仍留在 `languages.toml`，生成结果里会明确注明。
fn config_migrate(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let arg = args.join(" ");
    let write = match arg.trim() {
        "" => false,
        "write" | "--write" => true,
        other => anyhow::bail!("用法: :config-migrate [write]（当前参数: {other}）"),
    };

    let config = config_for_inspection()?;
    if write {
        let outcome = config.migrate_to_init_js().map_err(anyhow::Error::msg)?;
        let msg = match outcome.backup {
            Some(backup) => format!(
                "已写入 {}；原文件备份到 {}",
                outcome.path.display(),
                backup.display()
            ),
            None => format!("已写入 {}", outcome.path.display()),
        };
        cx.editor.set_status(msg);
        Ok(())
    } else {
        let text = config.migration_script().map_err(anyhow::Error::msg)?;
        show_scratch(cx, &text)
    }
}

fn append_output(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    shell(cx, &args.join(" "), &ShellBehavior::Append);
    Ok(())
}

fn insert_output(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    shell(cx, &args.join(" "), &ShellBehavior::Insert);
    Ok(())
}

fn pipe_to(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    pipe_impl(cx, args, event, &ShellBehavior::Ignore)
}

fn pipe(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    pipe_impl(cx, args, event, &ShellBehavior::Replace)
}

fn pipe_impl(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
    behavior: &ShellBehavior,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    shell(cx, &args.join(" "), behavior);
    Ok(())
}

/// `:term` 与 `C-w T` 共用的默认交互 shell。
pub(crate) fn default_terminal_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "cmd".to_string()
            } else {
                "sh".to_string()
            }
        })
}

/// terminal 只读命令的公共执行器：在 job 边界访问 compositor 的活动终端。
fn terminal_readonly_op(
    event: PromptEvent,
    op: impl FnOnce(&mut PluginTerminal) + Send + 'static,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::job::dispatch_blocking(move |_editor, compositor, _js| {
        compositor.with_active_terminal_mut(op);
    });
    Ok(())
}

fn term_scroll_up(
    _cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let n = match args.first() {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| anyhow!("term-scroll-up: lines must be a non-negative integer"))?,
        None => 1,
    };
    terminal_readonly_op(event, move |term| {
        term.scroll_by(i32::try_from(n).unwrap_or(i32::MAX));
    })
}

fn term_scroll_down(
    _cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let n = match args.first() {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| anyhow!("term-scroll-down: lines must be a non-negative integer"))?,
        None => 1,
    };
    terminal_readonly_op(event, move |term| {
        term.scroll_by(-i32::try_from(n).unwrap_or(i32::MAX));
    })
}

fn term_scroll_page_up(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    terminal_readonly_op(event, |term| term.scroll_page(true))
}

fn term_scroll_page_down(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    terminal_readonly_op(event, |term| term.scroll_page(false))
}

fn term_scroll_top(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    terminal_readonly_op(event, |term| term.scroll_top())
}

fn term_scroll_bottom(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    terminal_readonly_op(event, |term| term.scroll_bottom())
}

fn term_yank(_cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    crate::job::dispatch_blocking(|editor, compositor, _js| {
        let Some(text) = compositor.with_active_terminal_mut(|term| term.yank_visible_text())
        else {
            editor.set_status("当前 pane 不是终端");
            return;
        };
        let values = vec![text];
        let _ = editor.registers.write('"', values.clone());
        let _ = editor.registers.write('+', values);
        editor.set_status("终端可视区已复制（p 粘贴）");
    });
    Ok(())
}

const TERM_SIDE_FLAG: Flag = Flag {
    name: "side",
    doc: "split side: left, right, or bottom (default: bottom)",
    completions: Some(&["left", "right", "bottom"]),
    ..Flag::DEFAULT
};

const TERM_SIZE_FLAG: Flag = Flag {
    name: "size",
    doc: "split size in cells (default: 15)",
    completions: Some(&[]),
    ..Flag::DEFAULT
};

const TERM_AT_FLAG: Flag = Flag {
    name: "at",
    doc: "split target: root, active, or a numeric group id (default: active)",
    completions: Some(&["root", "active"]),
    ..Flag::DEFAULT
};

/// `:term [--side left|right|bottom] [--size N] [--at root|active|<group-id>] [cmd...]`
/// —— 打开核心原生终端（无需 terminal 插件）；首个命令词之后的参数按原样作为 shell 命令行。
fn terminal(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let side = match args.get_flag(TERM_SIDE_FLAG.name) {
        None => "bottom",
        Some(side @ ("left" | "right" | "bottom")) => side,
        Some(other) => bail!("term: --side must be left, right, or bottom (got '{other}')"),
    };
    let size = match args.get_flag(TERM_SIZE_FLAG.name) {
        None => 15,
        Some(raw) => {
            let size = raw.parse::<u16>().map_err(|_| {
                anyhow!(
                    "term: --size must be an integer in 1..={} (got '{raw}')",
                    u16::MAX
                )
            })?;
            if size == 0 {
                bail!("term: --size must be greater than 0 (got '0')");
            }
            size
        }
    };
    let at = match args.get_flag(TERM_AT_FLAG.name) {
        None => None,
        Some("root") => Some("root"),
        Some("active") => Some("active"),
        Some(raw) => {
            raw.parse::<u64>().map_err(|_| {
                anyhow!("term: --at must be root, active, or a numeric group id (got '{raw}')")
            })?;
            Some(raw)
        }
    };
    let host_state = cx
        .js
        .as_deref()
        .map(|host| host.state_rc().clone())
        .or_else(|| crate::session_host::get(cx.editor));
    let Some(st) = host_state else {
        bail!("term: 需要 JS 宿主");
    };
    let explicit = args.join(" ");
    let cmd = if explicit.trim().is_empty() {
        default_terminal_shell()
    } else {
        explicit
    };
    helix_js::open_terminal_in(&st, &cmd, side, size, at).map_err(|e| anyhow!("term: {e}"))?;
    let reqs = take_ui_requests_for(cx.js.as_deref());
    apply_ui_requests(cx.js.as_deref_mut(), reqs)?;
    Ok(())
}

fn run_shell_command(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let shell = cx.editor.config().shell.clone();
    let args = args.join(" ");

    let callback = async move {
        let output = shell_impl_async(&shell, &args, None).await?;
        let call: job::Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                if !output.trim().is_empty() {
                    let contents = ui::Markdown::new(
                        format!("```sh\n{}\n```", output.trim_end()),
                        editor.syn_loader.clone(),
                    );
                    let popup = Popup::new("shell", contents).position(Some(
                        helix_core::Position::new(editor.cursor().0.unwrap_or_default().row, 2),
                    ));
                    compositor.replace_or_push("shell", popup);
                }
                editor.set_status("Command run");
            },
        ));
        Ok(call)
    };
    cx.jobs.callback(callback);

    Ok(())
}

fn reset_diff_change(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let editor = &mut cx.editor;
    let scrolloff = editor.config().scrolloff;

    let (view, doc) = current!(editor);
    let Some(handle) = doc.diff_handle() else {
        bail!("Diff is not available in the current buffer")
    };

    let diff = handle.load();
    let doc_text = doc.text().slice(..);
    let diff_base = diff.diff_base();
    let mut changes = 0;

    let transaction = Transaction::change(
        doc.text(),
        diff.hunks_intersecting_line_ranges(doc.selection(view.id).line_ranges(doc_text))
            .map(|hunk| {
                changes += 1;
                let start = diff_base.line_to_char(hunk.before.start as usize);
                let end = diff_base.line_to_char(hunk.before.end as usize);
                let text: Tendril = diff_base.slice(start..end).chunks().collect();
                (
                    doc_text.line_to_char(hunk.after.start as usize),
                    doc_text.line_to_char(hunk.after.end as usize),
                    (!text.is_empty()).then_some(text),
                )
            }),
    );
    if changes == 0 {
        bail!("There are no changes under any selection");
    }

    drop(diff); // make borrow check happy
    doc.apply(&transaction, view.id);
    doc.append_changes_to_history(view);
    view.ensure_cursor_in_view(doc, scrolloff);
    cx.editor.set_status(format!(
        "Reset {changes} change{}",
        if changes == 1 { "" } else { "s" }
    ));
    Ok(())
}

fn clear_register(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    if args.is_empty() {
        cx.editor.registers.clear();
        cx.editor.set_status("All registers cleared");
        return Ok(());
    }

    ensure!(
        args[0].chars().count() == 1,
        format!("Invalid register {}", &args[0])
    );
    let register = args[0].chars().next().unwrap_or_default();
    if cx.editor.registers.remove(register) {
        cx.editor
            .set_status(format!("Register {} cleared", register));
    } else {
        cx.editor
            .set_error(format!("Register {} not found", register));
    }
    Ok(())
}

fn set_register(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    ensure!(
        args[0].chars().count() == 1,
        format!("Invalid register {}", &args[0])
    );

    let register = args[0].chars().next().unwrap_or_default();
    cx.editor.registers.write(register, vec![args[1].into()])
}

fn redraw(cx: &mut compositor::Context, _args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let callback = Box::pin(async move {
        let call: job::Callback =
            job::Callback::EditorCompositor(Box::new(|_editor, compositor, mut _js| {
                compositor.need_full_redraw();
            }));

        Ok(call)
    });

    cx.jobs.callback(callback);

    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct MoveBufferOptions {
    pub force: bool,
}

fn move_buffer(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let new_path: PathBuf = args.first().unwrap().into();
    move_buffer_impl(cx, new_path, MoveBufferOptions { force: false })
}

fn force_move_buffer(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let new_path: PathBuf = args.first().unwrap().into();
    move_buffer_impl(cx, new_path, MoveBufferOptions { force: true })
}

fn move_buffer_impl(
    cx: &mut compositor::Context,
    new_path: PathBuf,
    options: MoveBufferOptions,
) -> anyhow::Result<()> {
    let doc = doc!(cx.editor);
    let old_path = doc
        .path()
        .map(ToOwned::to_owned)
        .context("Scratch buffer cannot be moved. Use :write instead")?;

    // if new_path is a directory, append the original file name
    // to move the file into that directory.
    let new_path = old_path
        .file_name()
        .filter(|_| new_path.is_dir())
        .map(|old_file_name| new_path.join(old_file_name))
        .unwrap_or(new_path);

    if old_path.exists() {
        if let Some(parent) = new_path.parent() {
            if !parent.exists() {
                if options.force {
                    std::fs::DirBuilder::new().recursive(true).create(parent)?;
                } else {
                    bail!(
                        "can't move file, parent directory does not exist (use :mv! to create it)"
                    )
                }
            }
        }
    }

    if let Err(err) = cx.editor.move_path(&old_path, new_path.as_ref()) {
        bail!("Could not move file: {err}");
    }
    Ok(())
}

fn yank_diagnostic(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let reg = match args.first() {
        Some(s) => {
            ensure!(s.chars().count() == 1, format!("Invalid register {s}"));
            s.chars().next().unwrap()
        }
        None => '+',
    };

    let (view, doc) = current_ref!(cx.editor);
    let primary = doc.selection(view.id).primary();

    // Look only for diagnostics that intersect with the primary selection
    let diag: Vec<_> = doc
        .diagnostics()
        .iter()
        .filter(|d| primary.overlaps(&helix_core::Range::new(d.range.start, d.range.end)))
        .map(|d| d.message.clone())
        .collect();
    let n = diag.len();
    if n == 0 {
        bail!("No diagnostics under primary selection");
    }

    cx.editor.registers.write(reg, diag)?;
    cx.editor.set_status(format!(
        "Yanked {n} diagnostic{} to register {reg}",
        if n == 1 { "" } else { "s" }
    ));
    Ok(())
}

fn yank_error(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let reg = match args.first() {
        Some(s) => {
            ensure!(s.chars().count() == 1, format!("Invalid register {s}"));
            s.chars().next().unwrap()
        }
        None => '+',
    };

    let Some(err) = cx.editor.last_error.clone() else {
        bail!("No error to yank");
    };
    cx.editor.registers.write(reg, vec![err.to_string()])?;
    cx.editor
        .set_status(format!("Yanked error to register {reg}"));
    Ok(())
}

fn read(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let scrolloff = cx.editor.config().scrolloff;
    let (view, doc) = current!(cx.editor);

    let filename = args.first().unwrap();
    let path = helix_stdx::path::expand_tilde(PathBuf::from(filename.to_string()));

    ensure!(
        path.exists() && path.is_file(),
        "path is not a file: {:?}",
        path
    );

    let file = std::fs::File::open(path).map_err(|err| anyhow!("error opening file: {}", err))?;
    let mut reader = BufReader::new(file);
    let (contents, _, _) = read_to_string(&mut reader, Some(doc.encoding()))
        .map_err(|err| anyhow!("error reading file: {}", err))?;
    let contents = Tendril::from(contents);
    let selection = doc.selection(view.id);
    let transaction = Transaction::insert(doc.text(), selection, contents);
    doc.apply(&transaction, view.id);
    doc.append_changes_to_history(view);
    view.ensure_cursor_in_view(doc, scrolloff);

    Ok(())
}

fn echo(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let output = args.into_iter().fold(String::new(), |mut acc, arg| {
        if !acc.is_empty() {
            acc.push(' ');
        }
        acc.push_str(&arg);
        acc
    });
    cx.editor.set_status(output);

    Ok(())
}

fn noop(_cx: &mut compositor::Context, _args: Args, _event: PromptEvent) -> anyhow::Result<()> {
    Ok(())
}

/// `:buffer-close-left/right [N]` 与 `:buffer-move-left/right [N]`：最多一个位置参数（计数）。
const BUFFER_SIDE_SIGNATURE: Signature = Signature {
    positionals: (0, Some(1)),
    ..Signature::DEFAULT
};

/// This command accepts a single boolean --skip-visible flag and no positionals.
const BUFFER_CLOSE_OTHERS_SIGNATURE: Signature = Signature {
    positionals: (0, Some(0)),
    flags: &[Flag {
        name: "skip-visible",
        alias: Some('s'),
        doc: "don't close buffers that are visible",
        ..Flag::DEFAULT
    }],
    ..Signature::DEFAULT
};

// TODO: SHELL_SIGNATURE should specify var args for arguments, so that just completers::filename can be used,
// but Signature does not yet allow for var args.

/// This command handles all of its input as-is with no quoting or flags.
pub const SHELL_SIGNATURE: Signature = Signature {
    positionals: (1, Some(2)),
    raw_after: Some(1),
    ..Signature::DEFAULT
};

pub const SHELL_COMPLETER: CommandCompleter = CommandCompleter::positional(&[
    // Command name
    completers::program,
    // Shell argument(s)
    completers::repeating_filenames,
]);

const WRITE_NO_FORMAT_FLAG: Flag = Flag {
    name: "no-format",
    doc: "skip auto-formatting",
    ..Flag::DEFAULT
};

const WRITE_NO_CODE_ACTIONS_FLAG: Flag = Flag {
    name: "no-code-actions",
    doc: "skip code actions on save",
    ..Flag::DEFAULT
};

/// 打开当前 buffer 的只读 Markdown 浮层预览（模态，初始滚动到光标所在块）。
fn markdown_preview_float(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let (view, doc) = current_ref!(cx.editor);
    let title = doc
        .path()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "[scratch]".into());
    let text = doc.text().to_string();
    let byte = doc.text().char_to_byte(
        doc.selection(view.id)
            .primary()
            .cursor(doc.text().slice(..)),
    );

    let call: job::Callback = Callback::EditorCompositor(Box::new(
        move |editor: &mut Editor, compositor: &mut Compositor, _js| {
            let mut content = ui::MarkdownPreview::new(
                title,
                text,
                editor.syn_loader.clone(),
                &editor.theme,
                "Esc 关闭 · j/k · PgUp/PgDn",
            )
            .with_session_cache(editor);
            content.scroll_to_source(byte);
            let popup = ui::Popup::new("markdown-preview-float", content)
                .floating(Some(124), None, None)
                .scrollable(true)
                .with_scrollbar(false);
            compositor.replace_or_push("markdown-preview-float", popup);
        },
    ));
    cx.jobs.callback(async move { Ok(call) });
    Ok(())
}

/// 打开/关闭右侧 Markdown 实时预览 pane（跟随焦点 buffer 的光标）。
fn markdown_preview_pane(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let call: job::Callback = Callback::EditorCompositor(Box::new(
        move |editor: &mut Editor, compositor: &mut Compositor, mut js| {
            let type_name = std::any::type_name::<ui::MarkdownPreviewPanel>();
            if compositor.has_component(type_name) {
                compositor.remove_type::<ui::MarkdownPreviewPanel>(js);
                return;
            }
            let view_id = editor.views.focus;
            if editor.views.try_get(view_id).is_none() {
                return;
            }
            let panel = ui::MarkdownPreviewPanel::new();
            let editor_leaf = compositor.active_leaf();
            let width = compositor.area().width;
            let size = (width as u32 * 40 / 100).max(20) as u16;
            compositor.split_leaf_with_ratio(
                crate::ui::layout::SplitDir::H,
                false,
                size,
                Box::new(panel),
                js.as_deref_mut(),
            );
            compositor.focus_leaf(editor_leaf, js);
        },
    ));
    cx.jobs.callback(async move { Ok(call) });
    Ok(())
}

pub const TYPABLE_COMMAND_LIST: &[TypableCommand] = &[
    TypableCommand {
        name: "exit",
        aliases: &["x", "xit"],
        doc: "Write changes to disk if the buffer is modified and then quit. Accepts an optional path (:exit some/path.txt).",
        fun: exit,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (0, Some(1)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "exit!",
        aliases: &["x!", "xit!"],
        doc: "Force write changes to disk, creating necessary subdirectories, if the buffer is modified and then quit. Accepts an optional path (:exit! some/path.txt).",
        fun: force_exit,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (0, Some(1)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "quit",
        aliases: &["q"],
        doc: "Close the current view.",
        fun: quit,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "quit!",
        aliases: &["q!"],
        doc: "Force close the current view, ignoring unsaved changes.",
        fun: force_quit,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "open",
        aliases: &["o", "edit", "e"],
        doc: "Open a file from disk into the current view.",
        fun: open,
        completer: CommandCompleter::all(completers::filename),
        signature: Signature {
            positionals: (1, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-close",
        aliases: &["bc", "bclose"],
        doc: "Close the current buffer in this pane's list (shared docs stay open in other panes).",
        fun: buffer_close,
        completer: CommandCompleter::all(completers::buffer),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "pane-close",
        aliases: &[],
        doc: "Close the active pane (buffer view closes, terminal/panel is destroyed). Refuses when it would discard modified buffers referenced only by this pane; use :pane-close! to force. Use :content-hide to keep a terminal.",
        fun: pane_close,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "pane-close!",
        aliases: &[],
        doc: "Force close the active pane, discarding modified buffers referenced only by this pane.",
        fun: force_pane_close,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "content-hide",
        aliases: &[],
        doc: "Hide the active non-buffer content (terminal/panel); buffers are refused.",
        fun: content_hide,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "content-close",
        aliases: &[],
        doc: "Destroy the active non-buffer content; buffers must use :buffer-close.",
        fun: content_close,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "buffer-close!",
        aliases: &["bc!", "bclose!"],
        doc: "Close the current buffer in this pane forcefully, ignoring unsaved changes.",
        fun: force_buffer_close,
        completer: CommandCompleter::all(completers::buffer),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-close-global",
        aliases: &[],
        doc: "Close buffer(s) globally from every pane list, refusing modified buffers unless forced.",
        fun: buffer_close_global,
        completer: CommandCompleter::all(completers::buffer),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-close-global!",
        aliases: &[],
        doc: "Force close buffer(s) globally from every pane list, ignoring unsaved changes.",
        fun: force_buffer_close_global,
        completer: CommandCompleter::all(completers::buffer),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-close-others",
        aliases: &["bco", "bcloseother"],
        doc: "Close all buffers in this pane's list except the current one.",
        fun: buffer_close_others,
        completer: CommandCompleter::none(),
        signature: BUFFER_CLOSE_OTHERS_SIGNATURE,
    },
    TypableCommand {
        name: "buffer-close-others!",
        aliases: &["bco!", "bcloseother!"],
        doc: "Force close all buffers in this pane's list except the current one, ignoring unsaved changes.",
        fun: force_buffer_close_others,
        completer: CommandCompleter::none(),
        signature: BUFFER_CLOSE_OTHERS_SIGNATURE,
    },
    TypableCommand {
        name: "buffer-close-all",
        aliases: &["bca", "bcloseall"],
        doc: "Close all buffers in this pane's list without quitting (the pane may be destroyed or become a scratch).",
        fun: buffer_close_all,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-close-all!",
        aliases: &["bca!", "bcloseall!"],
        doc: "Force close all buffers ignoring unsaved changes without quitting.",
        fun: force_buffer_close_all,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-close-left",
        aliases: &["bcl", "bcloseleft"],
        doc: "Close buffers to the left of the current one in this pane's list. No argument (or `0`) closes all of them, `N` closes the N nearest.",
        fun: buffer_close_left,
        completer: CommandCompleter::none(),
        signature: BUFFER_SIDE_SIGNATURE,
    },
    TypableCommand {
        name: "buffer-close-left!",
        aliases: &["bcl!", "bcloseleft!"],
        doc: "Force close buffers to the left of the current one, ignoring unsaved changes.",
        fun: force_buffer_close_left,
        completer: CommandCompleter::none(),
        signature: BUFFER_SIDE_SIGNATURE,
    },
    TypableCommand {
        name: "buffer-close-right",
        aliases: &["bcr", "bcloseright"],
        doc: "Close buffers to the right of the current one in this pane's list. No argument (or `0`) closes all of them, `N` closes the N nearest.",
        fun: buffer_close_right,
        completer: CommandCompleter::none(),
        signature: BUFFER_SIDE_SIGNATURE,
    },
    TypableCommand {
        name: "buffer-close-right!",
        aliases: &["bcr!", "bcloseright!"],
        doc: "Force close buffers to the right of the current one, ignoring unsaved changes.",
        fun: force_buffer_close_right,
        completer: CommandCompleter::none(),
        signature: BUFFER_SIDE_SIGNATURE,
    },
    TypableCommand {
        name: "buffer-move-left",
        aliases: &["bml", "bmoveleft"],
        doc: "Move the current buffer left in the bufferline. No argument (or `0`) moves it to the far left, `N` moves it N slots left.",
        fun: buffer_move_left,
        completer: CommandCompleter::none(),
        signature: BUFFER_SIDE_SIGNATURE,
    },
    TypableCommand {
        name: "buffer-move-right",
        aliases: &["bmr", "bmoveright"],
        doc: "Move the current buffer right in the current pane's bufferline. No argument (or `0`) moves it to the far right, `N` moves it N slots right.",
        fun: buffer_move_right,
        completer: CommandCompleter::none(),
        signature: BUFFER_SIDE_SIGNATURE,
    },
    TypableCommand {
        name: "buffer-move-to-pane",
        aliases: &[],
        doc: "Move a buffer from the current pane's list to another pane. TARGET is a pane id or left/right/up/down/next; optional DOC defaults to the current buffer.",
        fun: buffer_move_to_pane,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (1, Some(2)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-copy-to-pane",
        aliases: &[],
        doc: "Copy a buffer from the current pane's list into another pane without removing it here. TARGET is a pane id or left/right/up/down/next; optional DOC defaults to the current buffer.",
        fun: buffer_copy_to_pane,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (1, Some(2)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-copy-list",
        aliases: &[],
        doc: "Copy the current pane's ordered buffer list into another pane, appending missing entries. TARGET is a pane id or left/right/up/down/next.",
        fun: buffer_copy_list,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-copy-list!",
        aliases: &[],
        doc: "Replace another pane's buffer list with the current pane's ordered list and active buffer.",
        fun: force_buffer_copy_list,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-next",
        aliases: &["bn", "bnext"],
        doc: "Goto next buffer.",
        fun: buffer_next,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "buffer-previous",
        aliases: &["bp", "bprev"],
        doc: "Goto previous buffer.",
        fun: buffer_previous,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "fold-open",
        aliases: &[],
        doc: "Open the fold at the cursor (same as `z o`).",
        fun: fold_open_typed,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "fold-close",
        aliases: &[],
        doc: "Fold the block at the cursor (same as `z f`).",
        fun: fold_close_typed,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "fold-toggle",
        aliases: &[],
        doc: "Toggle the fold at the cursor (same as `z a`).",
        fun: fold_toggle_typed,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "fold-open-all",
        aliases: &[],
        doc: "Open all folds (same as `z R`).",
        fun: fold_open_all_typed,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "fold-close-all",
        aliases: &[],
        doc: "Fold every block `fold-method` finds (same as `z M`).",
        fun: fold_close_all_typed,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "read-only",
        aliases: &["readonly"],
        doc: "Toggle forced read-only (edits are blocked) for the current buffer, or `all` open buffers.",
        fun: set_read_only,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write",
        aliases: &["w"],
        doc: "Write changes to disk. Accepts an optional path (:write some/path.txt)",
        fun: write,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (0, Some(1)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write!",
        aliases: &["w!"],
        doc: "Force write changes to disk creating necessary subdirectories. Accepts an optional path (:write! some/path.txt)",
        fun: force_write,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (0, Some(1)),
            flags: &[WRITE_NO_FORMAT_FLAG,WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write-buffer-close",
        aliases: &["wbc"],
        doc: "Write changes to disk and closes the buffer. Accepts an optional path (:write-buffer-close some/path.txt)",
        fun: write_buffer_close,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (0, Some(1)),
            flags: &[WRITE_NO_FORMAT_FLAG,WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write-buffer-close!",
        aliases: &["wbc!"],
        doc: "Force write changes to disk creating necessary subdirectories and closes the buffer. Accepts an optional path (:write-buffer-close! some/path.txt)",
        fun: force_write_buffer_close,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (0, Some(1)),
            flags: &[WRITE_NO_FORMAT_FLAG,WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "new",
        aliases: &["n"],
        doc: "Create a new scratch buffer.",
        fun: new_file,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "format",
        aliases: &["fmt"],
        doc: "Format the file using an external formatter or language server.",
        fun: format,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "indent-style",
        aliases: &[],
        doc: "Set the indentation style for editing. ('t' for tabs or 1-16 for number of spaces.)",
        fun: set_indent_style,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "line-ending",
        aliases: &[],
        #[cfg(not(feature = "unicode-lines"))]
        doc: "Set the document's default line ending. Options: crlf, lf.",
        #[cfg(feature = "unicode-lines")]
        doc: "Set the document's default line ending. Options: crlf, lf, cr, ff, nel.",
        fun: set_line_ending,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "earlier",
        aliases: &["ear"],
        doc: "Jump back to an earlier point in edit history. Accepts a number of steps or a time span.",
        fun: earlier,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "later",
        aliases: &["lat"],
        doc: "Jump to a later point in edit history. Accepts a number of steps or a time span.",
        fun: later,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write-quit",
        aliases: &["wq"],
        doc: "Write changes to disk and close the current view. Accepts an optional path (:wq some/path.txt)",
        fun: write_quit,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (0, Some(1)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write-quit!",
        aliases: &["wq!"],
        doc: "Write changes to disk and close the current view forcefully. Accepts an optional path (:wq! some/path.txt)",
        fun: force_write_quit,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (0, Some(1)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write-all",
        aliases: &["wa"],
        doc: "Write changes from all buffers to disk.",
        fun: write_all,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write-all!",
        aliases: &["wa!"],
        doc: "Forcefully write changes from all buffers to disk creating necessary subdirectories.",
        fun: force_write_all,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write-quit-all",
        aliases: &["wqa", "xa"],
        doc: "Write changes from all buffers to disk and close all views.",
        fun: write_all_quit,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "write-quit-all!",
        aliases: &["wqa!", "xa!"],
        doc: "Forcefully write changes from all buffers to disk, creating necessary subdirectories, and close all views (ignoring unsaved changes).",
        fun: force_write_all_quit,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            flags: &[WRITE_NO_FORMAT_FLAG, WRITE_NO_CODE_ACTIONS_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "quit-all",
        aliases: &["qa"],
        doc: "Close all views.",
        fun: quit_all,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "quit-all!",
        aliases: &["qa!"],
        doc: "Force close all views ignoring unsaved changes.",
        fun: force_quit_all,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "cquit",
        aliases: &["cq"],
        doc: "Quit with exit code (default 1). Accepts an optional integer exit code (:cq 2).",
        fun: cquit,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "cquit!",
        aliases: &["cq!"],
        doc: "Force quit with exit code (default 1) ignoring unsaved changes. Accepts an optional integer exit code (:cq! 2).",
        fun: force_cquit,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "theme",
        aliases: &[],
        doc: "Change the editor theme (show current theme if no name specified).",
        fun: theme,
        completer: CommandCompleter::positional(&[completers::theme]),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "yank-join",
        aliases: &[],
        doc: "Yank joined selections. A separator can be provided as first argument. Default value is newline.",
        fun: yank_joined,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "clipboard-yank",
        aliases: &[],
        doc: "Yank main selection into system clipboard.",
        fun: yank_main_selection_to_clipboard,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "clipboard-yank-join",
        aliases: &[],
        doc: "Yank joined selections into system clipboard. A separator can be provided as first argument. Default value is newline.", // FIXME: current UI can't display long doc.
        fun: yank_joined_to_clipboard,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "primary-clipboard-yank",
        aliases: &[],
        doc: "Yank main selection into system primary clipboard.",
        fun: yank_main_selection_to_primary_clipboard,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "primary-clipboard-yank-join",
        aliases: &[],
        doc: "Yank joined selections into system primary clipboard. A separator can be provided as first argument. Default value is newline.", // FIXME: current UI can't display long doc.
        fun: yank_joined_to_primary_clipboard,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "clipboard-paste-after",
        aliases: &[],
        doc: "Paste system clipboard after selections.",
        fun: paste_clipboard_after,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "clipboard-paste-before",
        aliases: &[],
        doc: "Paste system clipboard before selections.",
        fun: paste_clipboard_before,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "clipboard-paste-replace",
        aliases: &[],
        doc: "Replace selections with content of system clipboard.",
        fun: replace_selections_with_clipboard,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "primary-clipboard-paste-after",
        aliases: &[],
        doc: "Paste primary clipboard after selections.",
        fun: paste_primary_clipboard_after,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "primary-clipboard-paste-before",
        aliases: &[],
        doc: "Paste primary clipboard before selections.",
        fun: paste_primary_clipboard_before,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "primary-clipboard-paste-replace",
        aliases: &[],
        doc: "Replace selections with content of system primary clipboard.",
        fun: replace_selections_with_primary_clipboard,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "show-clipboard-provider",
        aliases: &[],
        doc: "Show clipboard provider name in status bar.",
        fun: show_clipboard_provider,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "change-current-directory",
        aliases: &["cd"],
        doc: "Change the current working directory.",
        fun: change_current_directory,
        completer: CommandCompleter::positional(&[completers::directory]),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "show-directory-stack",
        aliases: &[],
        doc: "Show the directory stack as a <space> delimited string.",
        fun: show_directory_stack,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "push-directory",
        aliases: &["pushd"],
        doc: "Save and then change the current directory.",
        fun: push_directory,
        completer: CommandCompleter::positional(&[completers::directory]),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "pop-directory",
        aliases: &["popd"],
        doc: "Remove the top entry from the directory stack, and cd to the new top directory..",
        fun: pop_directory,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "show-directory",
        aliases: &["pwd"],
        doc: "Show the current working directory.",
        fun: show_current_directory,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "encoding",
        aliases: &[],
        doc: "Set encoding. Based on `https://encoding.spec.whatwg.org`.",
        fun: set_encoding,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "character-info",
        aliases: &["char"],
        doc: "Get info about the character under the primary cursor.",
        fun: get_character_info,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "reload",
        aliases: &["rl"],
        doc: "Discard changes and reload from the source file.",
        fun: reload,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "reload-all",
        aliases: &["rla"],
        doc: "Discard changes and reload all documents from the source files.",
        fun: reload_all,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "update",
        aliases: &["u"],
        doc: "Write changes only if the file has been modified.",
        fun: update,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            flags: &[WRITE_NO_FORMAT_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "lsp-workspace-command",
        aliases: &[],
        doc: "Open workspace command picker",
        fun: lsp_workspace_command,
        completer: CommandCompleter::positional(&[completers::lsp_workspace_command]),
        signature: Signature {
            positionals: (0, None),
            raw_after: Some(1),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "lsp-restart",
        aliases: &[],
        doc: "Restarts the given language servers, or all language servers that are used by the current file if no arguments are supplied",
        fun: lsp_restart,
        completer: CommandCompleter::all(completers::configured_language_servers),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "lsp-stop",
        aliases: &[],
        doc: "Stops the given language servers, or all language servers that are used by the current file if no arguments are supplied",
        fun: lsp_stop,
        completer: CommandCompleter::all(completers::active_language_servers),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "tree-sitter-scopes",
        aliases: &[],
        doc: "Display tree sitter scopes, primarily for theming and development.",
        fun: tree_sitter_scopes,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "tree-sitter-highlight-name",
        aliases: &[],
        doc: "Display name of tree-sitter highlight scope under the cursor.",
        fun: tree_sitter_highlight_name,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "tree-sitter-layers",
        aliases: &[],
        doc: "Display language names of tree-sitter injection layers under the cursor.",
        fun: tree_sitter_layers,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-toggle-breakpoint",
        aliases: &["dbgb"],
        doc: "Toggle a breakpoint on the current line.",
        fun: debug_toggle_breakpoint,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-continue",
        aliases: &["dbgc"],
        doc: "Continue the debuggee (resume execution).",
        fun: debug_continue,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-next",
        aliases: &["dbgn"],
        doc: "Step over (next).",
        fun: debug_next,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-step-in",
        aliases: &["dbgi"],
        doc: "Step in.",
        fun: debug_step_in,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-step-out",
        aliases: &["dbgo"],
        doc: "Step out.",
        fun: debug_step_out,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-terminate",
        aliases: &["dbgq"],
        doc: "Terminate the debug session.",
        fun: debug_terminate,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-detach",
        aliases: &["dbgd"],
        doc: "Detach the debugger but keep the debuggee running.",
        fun: debug_detach,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-restart",
        aliases: &[],
        doc: "Restart the debug session.",
        fun: debug_restart,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-variables",
        aliases: &["dbgv"],
        doc: "Show variables of the current stack frame.",
        fun: debug_variables,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-sessions",
        aliases: &[],
        doc: "Switch the active debug session.",
        fun: debug_sessions,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "lint",
        aliases: &[],
        doc: "Run installed linter recipes for the current file and show their diagnostics (`lint <name>` for one).",
        fun: lint_cmd,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "keys",
        aliases: &["keymap"],
        doc: "Open the full keymap of the current layer as a picker (same source as which-key hints; Enter copies a key sequence).",
        fun: keys_help_cmd,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "keys-buffer",
        aliases: &["keymap-buffer"],
        doc: "Open the full keymap of the current layer as a searchable buffer.",
        fun: keys_help_buffer_cmd,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-log",
        aliases: &[],
        doc: "Open the recent DAP protocol transcript in a scratch buffer (`debug-log 50`, `debug-log clear`).",
        fun: debug_log,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-run-to-cursor",
        aliases: &[],
        doc: "Continue until the line under the cursor (temporary breakpoint, auto-removed on hit).",
        fun: debug_run_to_cursor,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-eval-under-cursor",
        aliases: &[],
        doc: "Evaluate the identifier under the cursor and show the result in the status line.",
        fun: debug_eval_under_cursor,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "debug-build",
        aliases: &["dbgb"],
        doc: "Build the debug target (auto-detected: cargo/cmake/make/cc/go); no session is started.",
        fun: debug_build,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-start",
        aliases: &["dbg"],
        doc: "Start a debug session from a given template with given parameters.",
        fun: debug_start,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-remote",
        aliases: &["dbg-tcp"],
        doc: "Connect to a debug adapter by TCP address and start a debugging session from a given template with given parameters.",
        fun: debug_remote,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-eval",
        aliases: &[],
        doc: "Evaluate expression in current debug context; with no argument opens a prompt prefilled from the selection/word.",
        fun: debug_eval,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-step-granularity",
        aliases: &["debug-granularity"],
        doc: "Set debug stepping granularity (line|statement|instruction|default).",
        fun: debug_step_granularity,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-step-in-targets",
        aliases: &[],
        doc: "Pick a step-in target (adapter must support stepInTargets).",
        fun: debug_step_in_targets,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-goto-targets",
        aliases: &[],
        doc: "Pick a goto target for the current frame (adapter must support gotoTargets).",
        fun: debug_goto_targets,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-breakpoint-locations",
        aliases: &[],
        doc: "List breakpoint locations on the current line (adapter must support breakpointLocations).",
        fun: debug_breakpoint_locations,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-source",
        aliases: &[],
        doc: "Open the adapter-provided source for the current frame (DAP `source`).",
        fun: debug_source,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "debug-output",
        aliases: &[],
        doc: "Open the read-only debug output buffer.",
        fun: debug_output,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-layout",
        aliases: &[],
        doc: "Apply a debug layout preset (full/variables/output/assembly/memory/exceptions/none, alias default), or pick one when omitted.",
        fun: debug_layout,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(1)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-output-clear",
        aliases: &[],
        doc: "Clear the debug output log.",
        fun: debug_output_clear,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-breakpoints",
        aliases: &[],
        doc: "List breakpoints in a picker; Enter jumps to the location.",
        fun: debug_breakpoints,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-exception-filters",
        aliases: &[],
        doc: "Toggle exception filters in a picker.",
        fun: debug_exception_filters,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-add-watch",
        aliases: &[],
        doc: "Add a watch expression (defaults to selection or word under cursor).",
        fun: debug_add_watch,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, None), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-clear-watches",
        aliases: &[],
        doc: "Clear all watch expressions.",
        fun: debug_clear_watches,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-copy-value",
        aliases: &[],
        doc: "Copy the value on the current variable/watch line or selection.",
        fun: debug_copy_value,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-set-value",
        aliases: &[],
        doc: "Set the variable or watch on the current line to a new value.",
        fun: debug_set_value,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (1, None), raw_after: Some(0), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-expand",
        aliases: &[],
        doc: "Expand the variable on the current line.",
        fun: debug_expand,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-collapse",
        aliases: &[],
        doc: "Collapse the variable on the current line.",
        fun: debug_collapse,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-disassemble",
        aliases: &[],
        doc: "Disassemble at address (or current frame instruction pointer) into a read-only buffer.",
        fun: debug_disassemble,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(2)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-memory",
        aliases: &[],
        doc: "Read memory at address (or current frame instruction pointer) into a hex buffer.",
        fun: debug_memory,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(2)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-modules",
        aliases: &[],
        doc: "List debug modules in a picker.",
        fun: debug_modules,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-loaded-sources",
        aliases: &[],
        doc: "List loaded sources in a picker.",
        fun: debug_loaded_sources,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-exception-info",
        aliases: &[],
        doc: "Show current exception details in a read-only buffer.",
        fun: debug_exception_info,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-function-breakpoint",
        aliases: &[],
        doc: "Set a breakpoint on a function name.",
        fun: debug_function_breakpoint,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (1, None), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-pause",
        aliases: &[],
        doc: "Pause the debuggee.",
        fun: debug_pause,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-step-back",
        aliases: &[],
        doc: "Step back (adapter support required).",
        fun: debug_step_back,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-reverse-continue",
        aliases: &[],
        doc: "Reverse continue (adapter support required).",
        fun: debug_reverse_continue,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-switch-thread",
        aliases: &[],
        doc: "Pick a thread to switch to.",
        fun: debug_switch_thread,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-switch-stack-frame",
        aliases: &[],
        doc: "Pick a stack frame to switch to.",
        fun: debug_switch_stack_frame,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-edit-condition",
        aliases: &[],
        doc: "Edit the condition of the breakpoint on the current line.",
        fun: debug_edit_condition,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-edit-log",
        aliases: &[],
        doc: "Edit the log message of the breakpoint on the current line.",
        fun: debug_edit_log,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-terminate-thread",
        aliases: &[],
        doc: "Terminate the current debug thread (adapter support required).",
        fun: debug_terminate_thread,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-restart-frame",
        aliases: &[],
        doc: "Restart the current stack frame (adapter support required).",
        fun: debug_restart_frame,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-enable-exceptions",
        aliases: &[],
        doc: "Enable all exception breakpoint filters.",
        fun: debug_enable_exceptions,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "debug-disable-exceptions",
        aliases: &[],
        doc: "Disable exception breakpoints.",
        fun: debug_disable_exceptions,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, Some(0)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "vsplit",
        aliases: &["vs"],
        doc: "Open the file in a vertical split.",
        fun: vsplit,
        completer: CommandCompleter::all(completers::filename),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "vsplit-new",
        aliases: &["vnew"],
        doc: "Open a scratch buffer in a vertical split.",
        fun: vsplit_new,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "hsplit",
        aliases: &["hs", "sp"],
        doc: "Open the file in a horizontal split.",
        fun: hsplit,
        completer: CommandCompleter::all(completers::filename),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "hsplit-new",
        aliases: &["hnew"],
        doc: "Open a scratch buffer in a horizontal split.",
        fun: hsplit_new,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "vsplit-list",
        aliases: &[],
        doc: "Split vertically and copy the current pane's full ordered buffer list into the new pane.",
        fun: vsplit_list,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "hsplit-list",
        aliases: &[],
        doc: "Split horizontally and copy the current pane's full ordered buffer list into the new pane.",
        fun: hsplit_list,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "goto",
        aliases: &["g"],
        doc: "Goto line number.",
        fun: goto_line_number,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (1, Some(1)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "set-language",
        aliases: &["lang"],
        doc: "Set the language of current buffer (show current language if no value specified).",
        fun: language,
        completer: CommandCompleter::positional(&[completers::language]),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "set-option",
        aliases: &["set"],
        doc: "Set a config option at runtime.\nFor example to disable smart case search, use `:set search.smart-case false`.",
        fun: set_option,
        // TODO: Add support for completion of the options value(s), when appropriate.
        completer: CommandCompleter::positional(&[completers::setting]),
        signature: Signature {
            positionals: (2, Some(2)),
            raw_after: Some(1),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "toggle-option",
        aliases: &["toggle"],
        doc: "Toggle a config option at runtime.\nFor example to toggle smart case search, use `:toggle search.smart-case`.",
        fun: toggle_option,
        completer: CommandCompleter::positional(&[completers::setting]),
        signature: Signature {
            positionals: (1, None),
            raw_after: Some(1),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "plugin-set",
        aliases: &[],
        doc: "Set a plugin config option at runtime.\nFor example `:plugin-set demo.inline_values true`.",
        fun: plugin_set,
        completer: CommandCompleter::positional(&[completers::plugin_setting]),
        signature: Signature {
            positionals: (2, Some(2)),
            raw_after: Some(1),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "plugin-toggle",
        aliases: &[],
        doc: "Toggle a boolean plugin config option at runtime.\nFor example `:plugin-toggle demo.inline_values`.",
        fun: plugin_toggle,
        completer: CommandCompleter::positional(&[completers::plugin_toggle_setting]),
        signature: Signature {
            positionals: (1, Some(1)),
            raw_after: Some(1),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "get-option",
        aliases: &["get"],
        doc: "Get the current value of a config option.",
        fun: get_option,
        completer: CommandCompleter::positional(&[completers::setting]),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "sort",
        aliases: &[],
        doc: "Sort ranges in selection.",
        fun: sort,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            flags: &[
                Flag {
                    name: "insensitive",
                    alias: Some('i'),
                    doc: "sort the ranges case-insensitively",
                    ..Flag::DEFAULT
                },
                Flag {
                    name: "reverse",
                    alias: Some('r'),
                    doc: "sort ranges in reverse order",
                    ..Flag::DEFAULT
                },
            ],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "reflow",
        aliases: &[],
        doc: "Hard-wrap the current selection of lines to a given width.",
        fun: reflow,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "tree-sitter-subtree",
        aliases: &["ts-subtree"],
        doc: "Display the smallest tree-sitter subtree that spans the primary selection, primarily for debugging queries.",
        fun: tree_sitter_subtree,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "config-reload",
        aliases: &[],
        doc: "Refresh user config (setup only). `:config-reload all` also reloads init.js and plugins.",
        fun: refresh_config,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "config-open",
        aliases: &[],
        doc: "Open the user init.js (or config.toml if init.js is absent).",
        fun: open_config,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "config-open-workspace",
        aliases: &[],
        doc: "Open the workspace config.toml file.",
        fun: open_workspace_config,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "config-check",
        aliases: &[],
        doc: "Validate config.toml, init.js setup, and the language loader without applying changes.",
        fun: config_check,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "config-explain",
        aliases: &[],
        doc: "Explain the final value and source of a config path, e.g. :config-explain editor.scrolloff.",
        fun: config_explain,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "config-migrate",
        aliases: &[],
        doc: "Preview helix.setup({...}) for the current config, or write it to init.js with `write`.",
        fun: config_migrate,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "log-open",
        aliases: &[],
        doc: "Open the helix log file.",
        fun: open_log,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "js",
        aliases: &[],
        doc: "Evaluate a JavaScript expression in the plugin host and echo the result. Runs with user (trusted) permissions.",
        fun: js_eval,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (1, Some(1)),
            raw_after: Some(0),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "js-advice",
        aliases: &[],
        doc: "List native command advice/overrides (command, phase, owner).",
        fun: js_advice,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "js-log",
        aliases: &[],
        doc: "Open the plugin log in a scratch buffer. Optional level (error|warn|info|debug) = at least that severe.",
        fun: js_log,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "js-log-clear",
        aliases: &[],
        doc: "Clear the plugin log buffer.",
        fun: js_log_clear,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "insert-output",
        aliases: &[],
        doc: "Run shell command, inserting output before each selection.",
        fun: insert_output,
        completer: SHELL_COMPLETER,
        signature: SHELL_SIGNATURE,
    },
    TypableCommand {
        name: "append-output",
        aliases: &[],
        doc: "Run shell command, appending output after each selection.",
        fun: append_output,
        completer: SHELL_COMPLETER,
        signature: SHELL_SIGNATURE,
    },
    TypableCommand {
        name: "pipe",
        aliases: &["|"],
        doc: "Pipe each selection to the shell command.",
        fun: pipe,
        completer: SHELL_COMPLETER,
        signature: SHELL_SIGNATURE,
    },
    TypableCommand {
        name: "pipe-to",
        aliases: &[],
        doc: "Pipe each selection to the shell command, ignoring output.",
        fun: pipe_to,
        completer: SHELL_COMPLETER,
        signature: SHELL_SIGNATURE,
    },
    TypableCommand {
        name: "run-shell-command",
        aliases: &["sh", "!"],
        doc: "Run a shell command",
        fun: run_shell_command,
        completer: SHELL_COMPLETER,
        signature: SHELL_SIGNATURE,
    },
    TypableCommand {
        name: "term",
        aliases: &[],
        doc: "Open a native terminal. Flags: --side left/right/bottom (default: bottom), --size N (default: 15), --at root/active/<group-id>. Everything after the command word is passed to the shell. Default shell: $SHELL.",
        fun: terminal,
        completer: SHELL_COMPLETER,
        signature: Signature {
            positionals: (0, None),
            raw_after: Some(1),
            flags: &[TERM_SIDE_FLAG, TERM_SIZE_FLAG, TERM_AT_FLAG],
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "terminals",
        aliases: &["term-list", "term-picker"],
        doc: "Pick an open terminal and focus it (Delete/C-x closes).",
        fun: crate::commands::terminal_picker::terminals,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "term-scroll-up",
        aliases: &[],
        doc: "Scroll the active terminal scrollback up (default 1 line).",
        fun: term_scroll_up,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "term-scroll-down",
        aliases: &[],
        doc: "Scroll the active terminal scrollback down (default 1 line).",
        fun: term_scroll_down,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "term-scroll-page-up",
        aliases: &[],
        doc: "Scroll the active terminal scrollback up by one page.",
        fun: term_scroll_page_up,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "term-scroll-page-down",
        aliases: &[],
        doc: "Scroll the active terminal scrollback down by one page.",
        fun: term_scroll_page_down,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "term-scroll-top",
        aliases: &[],
        doc: "Scroll the active terminal to the top of scrollback.",
        fun: term_scroll_top,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "term-scroll-bottom",
        aliases: &[],
        doc: "Scroll the active terminal to the bottom.",
        fun: term_scroll_bottom,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "term-yank",
        aliases: &[],
        doc: "Yank the active terminal visible text into registers.",
        fun: term_yank,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "reset-diff-change",
        aliases: &["diffget", "diffg"],
        doc: "Reset the diff change at the cursor position.",
        fun: reset_diff_change,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "clear-register",
        aliases: &[],
        doc: "Clear given register. If no argument is provided, clear all registers.",
        fun: clear_register,
        completer: CommandCompleter::all(completers::register),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "set-register",
        aliases: &[],
        doc: "Set contents of the given register.",
        fun: set_register,
        completer: CommandCompleter::positional(&[completers::register, completers::none]),
        signature: Signature {
            positionals: (2, Some(2)),
            raw_after: Some(1),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "redraw",
        aliases: &[],
        doc: "Clear and re-render the whole UI",
        fun: redraw,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(0)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "move",
        aliases: &["mv"],
        doc: "Move the current buffer and its corresponding file to a different path",
        fun: move_buffer,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "move!",
        aliases: &["mv!"],
        doc: "Move the current buffer and its corresponding file to a different path creating necessary subdirectories",
        fun: force_move_buffer,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "yank-diagnostic",
        aliases: &[],
        doc: "Yank diagnostic(s) under primary cursor to register, or clipboard by default",
        fun: yank_diagnostic,
        completer: CommandCompleter::all(completers::register),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "yank-error",
        aliases: &[],
        doc: "Copy the most recent error message to a register, or clipboard by default",
        fun: yank_error,
        completer: CommandCompleter::all(completers::register),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "read",
        aliases: &["r"],
        doc: "Load a file into buffer",
        fun: read,
        completer: CommandCompleter::positional(&[completers::filename]),
        signature: Signature {
            positionals: (1, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "echo",
        aliases: &[],
        doc: "Prints the given arguments to the statusline.",
        fun: echo,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (1, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "noop",
        aliases: &[],
        doc: "Does nothing.",
        fun: noop,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, None),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "workspace-trust",
        aliases: &[],
        doc: "Allow language servers and local config for the current workspace.",
        fun: trust_workspace,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, None), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "workspace-untrust",
        aliases: &[],
        doc: "Revoke the current workspace's trust grant or exclusion.",
        fun: untrust_workspace,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, None), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "workspace-exclude",
        aliases: &[],
        doc: "Mark the current workspace as never-prompt. Never prompts for trust again.",
        fun: exclude_workspace,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (0, None), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "layout",
        aliases: &[],
        doc: "Save/load named layouts (save <name>|load <name>|list|delete <name>).",
        fun: layout,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (1, Some(2)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "plugin-reload",
        aliases: &[],
        doc: "Reload JavaScript plugins. With <name>: only that plugin (deps are not reloaded).",
        fun: plugin_reload,
        completer: CommandCompleter::none(),
        signature: Signature {
            positionals: (0, Some(1)),
            ..Signature::DEFAULT
        },
    },
    TypableCommand {
        name: "plugin-unload",
        aliases: &[],
        doc: "Unload a single JavaScript plugin (its commands/keymaps/hooks/theme overrides go away).",
        fun: plugin_unload,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (1, Some(1)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "plugin-load",
        aliases: &[],
        doc: "Load a JavaScript plugin file.",
        fun: plugin_load,
        completer: CommandCompleter::all(completers::filename),
        signature: Signature { positionals: (1, Some(1)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "server",
        aliases: &[],
        doc: "Manage LSP/DAP/linter/formatter servers (list|search|install|update|remove|status|sync|plan); sources from server-manager-recipes.toml.",
        fun: server,
        completer: CommandCompleter::none(),
        // 0 个位置参数 = 打开市场窗（`:server` / `:server panel` / `:server ui`）
        signature: Signature { positionals: (0, Some(3)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "js-permission",
        aliases: &[],
        doc: "Plugin capabilities (C-2): list | allow <plugin> <cap> | deny <plugin> <cap>. Caps: process, fs_read, fs_write.",
        fun: js_permission,
        completer: CommandCompleter::none(),
        signature: Signature { positionals: (1, Some(3)), ..Signature::DEFAULT },
    },
    TypableCommand {
        name: "panel-close",
        aliases: &[],
        doc: "Close the most recently opened plugin side panel.",
        fun: panel_close,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "markdown-preview-float",
        aliases: &[],
        doc: "Open a rendered Markdown preview popup, initially scrolled to the cursor's block.",
        fun: markdown_preview_float,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
    TypableCommand {
        name: "markdown-preview-pane",
        aliases: &[],
        doc: "Toggle a right-side live Markdown preview pane.",
        fun: markdown_preview_pane,
        completer: CommandCompleter::none(),
        signature: Signature::DEFAULT,
    },
];

/// PoC 演示命令(测试用):仅 debug 构建编译;release 不包含
#[cfg(debug_assertions)]
pub const TERM_NATIVE_COMMAND: &[TypableCommand] = &[TypableCommand {
    name: "term-native",
    aliases: &[],
    doc: "Open a native terminal panel (PoC demo: vte grid + pty).",
    fun: term_native,
    completer: CommandCompleter::none(),
    signature: Signature::DEFAULT,
}];

#[cfg(not(debug_assertions))]
pub const TERM_NATIVE_COMMAND: &[TypableCommand] = &[];

pub static TYPABLE_COMMAND_MAP: Lazy<HashMap<&'static str, &'static TypableCommand>> =
    Lazy::new(|| {
        TYPABLE_COMMAND_LIST
            .iter()
            .chain(TERM_NATIVE_COMMAND.iter())
            .flat_map(|cmd| {
                std::iter::once((cmd.name, cmd))
                    .chain(cmd.aliases.iter().map(move |&alias| (alias, cmd)))
            })
            .collect()
    });

fn execute_command_line(
    cx: &mut compositor::Context,
    input: &str,
    event: PromptEvent,
) -> anyhow::Result<()> {
    let (command, rest, _) = command_line::split(input);
    if command.is_empty() {
        return Ok(());
    }

    // If command is numeric, interpret as line number and go there.
    if command.parse::<usize>().is_ok() && rest.trim().is_empty() {
        let cmd = TYPABLE_COMMAND_MAP.get("goto").unwrap();
        return execute_command(cx, cmd, command, event);
    }

    match typed::TYPABLE_COMMAND_MAP.get(command) {
        Some(cmd) => execute_command(cx, cmd, rest, event),
        None if event == PromptEvent::Validate => {
            let pargs: Vec<String> = rest.split_whitespace().map(str::to_string).collect();
            match run_plugin_command(cx, command, &pargs)? {
                true => Ok(()),
                false => Err(anyhow!("no such command: '{command}'")),
            }
        }
        None => Ok(()),
    }
}

/// 运行插件命令（静态命令表 miss 时的回退路径）。
/// 返回 Ok(true) = 已运行，Ok(false) = 未注册，Err = 运行失败。
/// 序列化当前文档状态后交给 JS 运行时；成功时消费 echo 消息、UI 请求与编辑队列。
pub(crate) fn run_plugin_command(
    cx: &mut compositor::Context,
    name: &str,
    args: &[String],
) -> anyhow::Result<bool> {
    let docs = cx
        .editor
        .documents
        .values()
        .filter_map(|d| {
            d.path().map(|p| helix_js::DocSnapshot {
                path: p.to_string_lossy().into_owned(),
                text: d.text().to_string(),
            })
        })
        .collect();
    let (view, doc) = current_ref!(cx.editor);
    let text = doc.text();
    let primary = doc.selection(view.id).primary();
    let pos = primary.cursor(text.slice(..));
    let line = text.char_to_line(pos);
    let col = pos - text.line_to_char(line);
    let anchor_line = text.char_to_line(primary.anchor);
    let head_line = text.char_to_line(primary.head);
    let ctx = CommandContext {
        path: doc.path().map(|p| p.to_string_lossy().into_owned()),
        text: text.to_string(),
        cursor: (line, col),
        selection: (
            (anchor_line, primary.anchor - text.line_to_char(anchor_line)),
            (head_line, primary.head - text.line_to_char(head_line)),
        ),
        docs,
    };
    // 借用：view/doc（及 text）的最后使用在 ctx 构造处，NLL 在此结束对 editor 的共享借用

    // §12.0:把键入参数交给 JS 命令(独立通道,不动 CommandContext)。
    // **先取结果再清空** —— 这样即使下面各分支 early return,也不会漏清。
    // L4-③:参数通道也走**显式**宿主(`cx.js` 就在手边)。
    let host_state = cx
        .js
        .as_deref()
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(cx.editor));
    if let Some(st) = host_state.as_deref() {
        helix_js::set_command_args(st, args.to_vec());
    }
    // D-2 **泵入口**:有宿主就走 `&mut JsHost`。
    // **没有宿主 ⇒ 没有 JS 命令可派发** ⇒ `Ok(false)`(调用方据此报 "no such command")。
    // 早先这里退回隐式 `helix_js::run_command`:那条路会**顺手建一个空宿主**,
    // 却永远跑不到任何已注册命令 —— 纯属噪声,现已删掉。
    let res = match cx.with_js(|host| host.run_command(name, &ctx)) {
        Some(res) => res,
        None => Ok(false),
    };
    if let Some(st) = host_state.as_deref() {
        helix_js::clear_command_args(st);
    }
    match res {
        Ok(true) => {
            let msgs = take_messages_for(cx.js.as_deref());
            if !msgs.is_empty() {
                cx.editor.set_status(msgs.join(" "));
            }
            // 插件主题覆盖：set_theme/reset_theme 在命令里调用时同帧应用
            if let Some(st) = host_state.as_deref() {
                if helix_js::take_theme_dirty_in(st) {
                    let overrides = helix_js::theme_overrides_in(st);
                    apply_theme_overrides(cx.editor, Some(&overrides));
                }
            }
            let reqs = take_ui_requests_for(cx.js.as_deref());
            apply_ui_requests(cx.js.as_deref_mut(), reqs)?;
            // 应用插件光标/选区请求（在编辑事务之前——事务的 selection 重映射会把
            // 快照坐标的光标正确推进）。只在 Ok(true) 分支消费：Err 时队列残留由下次
            // 命令开始时清空，语义安全。
            let cursor_reqs = host_state
                .as_deref()
                .map(helix_js::take_cursor_requests_in)
                .unwrap_or_default();
            if !cursor_reqs.is_empty() {
                if let Err(err) = apply_cursor_requests(cx.editor, &cursor_reqs) {
                    if let Some(st) = host_state.as_deref() {
                        helix_js::log::error_in(
                            st,
                            "cursor",
                            format!("plugin cursor failed: {err}"),
                        );
                    }
                    cx.editor.set_error(format!("plugin cursor failed: {err}"));
                }
            }
            // 应用插件文档编辑（一个命令 = 一个事务）。
            let edits = host_state
                .as_deref()
                .map(helix_js::take_edits_in)
                .unwrap_or_default();
            if !edits.is_empty() {
                if let Err(err) = apply_plugin_edits(cx.editor, &edits) {
                    if let Some(st) = host_state.as_deref() {
                        helix_js::log::error_in(st, "edit", format!("plugin edit failed: {err}"));
                    }
                    cx.editor.set_error(format!("plugin edit failed: {err}"));
                }
            }
            // 应用插件装饰（编辑之后：坐标按应用时文本换算）。
            // 编辑失败时装饰仍应用（坐标按当时文本换算，插件可 doc-change 重推）；
            // 与事件路径的"编辑失败丢弃装饰"策略不同——命令路径无跨帧滞留问题。
            let decorations = host_state
                .as_deref()
                .map(helix_js::take_decorations_in)
                .unwrap_or_default();
            if !decorations.is_empty() {
                if let Err(err) = apply_plugin_decorations(cx.editor, &decorations) {
                    if let Some(st) = host_state.as_deref() {
                        helix_js::log::error_in(
                            st,
                            "decorations",
                            format!("plugin decorations failed: {err}"),
                        );
                    }
                    cx.editor
                        .set_error(format!("plugin decorations failed: {err}"));
                }
            }
            Ok(true)
        }
        Ok(false) => {
            let context = protocol_command_context(&ctx);
            let outcome: Result<Option<serde_json::Value>, helix_protocol::RpcError> =
                crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
                    let Some(runtime) = plugins
                        .runtimes
                        .iter_mut()
                        .find(|runtime| runtime.handles_command(name))
                    else {
                        return Ok(None);
                    };
                    runtime
                        .command(
                            name,
                            args.to_vec(),
                            context,
                            std::time::Duration::from_secs(5),
                        )
                        .map(Some)
                });
            match outcome {
                Ok(Some(result)) => {
                    if result.get("handled").and_then(serde_json::Value::as_bool) != Some(true) {
                        return Ok(false);
                    }
                    let messages = result
                        .get("messages")
                        .and_then(serde_json::Value::as_array)
                        .map(|messages| {
                            messages
                                .iter()
                                .filter_map(serde_json::Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    if !messages.is_empty() {
                        cx.editor.set_status(messages);
                    }
                    Ok(true)
                }
                Ok(None) => Ok(false),
                Err(error) => Err(anyhow!("'{name}': {:?}: {}", error.code, error.message)),
            }
        }
        Err(err) => {
            // 失败路径也要 drain 消息:能力询问会先入队一条"怎么授权"的提示,
            // 若把它留给下一次 drain,命令刚设的 **Error** 会被那条 Info 覆盖
            // (2026-10-15 集成实测:状态栏只剩 Info,"失败"看不见了)。
            // 并进错误文本 ⇒ 一条 Error 里同时有原因与修法。
            let msgs = take_messages_for(cx.js.as_deref());
            let hint = if msgs.is_empty() {
                String::new()
            } else {
                format!(" —— {}", msgs.join(" "))
            };
            Err(anyhow!("'{name}': {err}{hint}"))
        }
    }
}

pub(crate) fn protocol_command_context(ctx: &helix_js::CommandContext) -> serde_json::Value {
    serde_json::json!({
        "path": ctx.path,
        "text": ctx.text,
        "cursor": [ctx.cursor.0, ctx.cursor.1],
        "selection": [
            [ctx.selection.0.0, ctx.selection.0.1],
            [ctx.selection.1.0, ctx.selection.1.1],
        ],
        "docs": ctx
            .docs
            .iter()
            .map(|doc| serde_json::json!({"path": doc.path, "text": doc.text}))
            .collect::<Vec<_>>(),
    })
}

pub(super) fn execute_command(
    cx: &mut compositor::Context,
    cmd: &TypableCommand,
    args: &str,
    event: PromptEvent,
) -> anyhow::Result<()> {
    let args = if event == PromptEvent::Validate {
        Args::parse(args, cmd.signature, true, |token| {
            expansion::expand(cx.editor, token).map_err(|err| err.into())
        })
        .map_err(|err| anyhow!("'{}': {err}", cmd.name))?
    } else {
        Args::parse(args, cmd.signature, false, |token| Ok(token.content))
            .expect("arg parsing cannot fail when validation is turned off")
    };

    (cmd.fun)(cx, args, event).map_err(|err| anyhow!("'{}': {err}", cmd.name))
}

/// 触发 JS 插件事件：序列化当前文档 → emit_event → 应用处理器入队的编辑。
/// 钩子失败不阻断主流程：错误写入状态栏后继续；处理器 echo 的消息上屏。
/// 参数用 `&mut Editor` 而非 compositor::Context：commands.rs 的模式命令
/// 拿到的是 keymap Context（只有 editor 字段），此签名两个调用方都兼容。
pub(crate) fn emit_plugin_event(editor: &mut Editor, name: &str, extra: Option<&str>) {
    emit_plugin_event_impl(None, editor, name, extra, None, None)
}

/// doc-change 专用入口：防抖窗口内合并的变更范围随事件序列化（doc.changes）。
/// `js` 为**宿主**(D-2 泵入口的第一参);调用点没有宿主时传 `None`(legacy 隐式解析)。
/// `doc-change` 的**逐文档**入口：`doc_id` 进 payload，`path`/`text` 是该文档自身的快照
/// （不是当前 view 的）。后台 buffer 被 `by_path` 改写时用这个。
pub(crate) fn emit_plugin_doc_change_for(
    js: Option<&mut helix_js::host::JsHost>,
    editor: &mut Editor,
    doc_id: u64,
    path: Option<String>,
    text: String,
    changes: &[helix_js::DocChange],
) {
    emit_plugin_event_impl_ctx(
        js,
        editor,
        "doc-change",
        None,
        Some(changes),
        None,
        Some(doc_id),
        Some((path, text)),
    )
}

/// `cwd-change` 专用入口：**只在真 chdir 成功后**调（见 `apply_directory_change`）。
/// 与 `emit_plugin_event_with` 同一形状（`js` 为宿主，无宿主时传 `None`）。
pub(crate) fn emit_plugin_cwd_change(
    js: Option<&mut helix_js::host::JsHost>,
    editor: &mut Editor,
    prev: &Path,
    cwd: &Path,
) {
    emit_plugin_event_impl(
        js,
        editor,
        "cwd-change",
        None,
        None,
        Some((cwd, Some(prev))),
    )
}

/// D-2：**有宿主**的入口 —— 事件发射走 `&mut JsHost`（泵方法，独占借用 ⇒ 重入是编译错）。
/// 没有宿主的调用点仍走上面的同名旧入口（legacy 隐式解析），两者语义一致。
pub(crate) fn emit_plugin_event_with(
    js: Option<&mut helix_js::host::JsHost>,
    editor: &mut Editor,
    name: &str,
    extra: Option<&str>,
) {
    emit_plugin_event_impl(js, editor, name, extra, None, None)
}

/// 由当前 editor 状态构造 `CommandContext`(事件/命令入口共用一份换算逻辑)。
///
/// ⚠️ 代价:`docs` 会**克隆所有已打开 buffer 的全文**(O(总字节))⇒ 调用方应先
/// `helix_js::has_handlers(name)` 早退,别给没人订阅的事件付这个钱。
pub(crate) fn command_context(editor: &mut Editor) -> CommandContext {
    // ponytail: 每事件全量克隆所有 buffer 全文 O(总字节);命令场景可接受,事件(每帧)场景
    // lint-on-type 类插件 + 大 workspace 会拖慢。升级:懒加载——只存 path 列表,首次 by_path 命中再取文本
    let docs = editor
        .documents
        .values()
        .filter_map(|d| {
            d.path().map(|p| helix_js::DocSnapshot {
                path: p.to_string_lossy().into_owned(),
                text: d.text().to_string(),
            })
        })
        .collect();
    let (view, doc) = current_ref!(editor);
    let text = doc.text();
    let primary = doc.selection(view.id).primary();
    let pos = primary.cursor(text.slice(..));
    let line = text.char_to_line(pos);
    let col = pos - text.line_to_char(line);
    let anchor_line = text.char_to_line(primary.anchor);
    let head_line = text.char_to_line(primary.head);
    CommandContext {
        path: doc.path().map(|p| p.to_string_lossy().into_owned()),
        text: text.to_string(),
        cursor: (line, col),
        selection: (
            (anchor_line, primary.anchor - text.line_to_char(anchor_line)),
            (head_line, primary.head - text.line_to_char(head_line)),
        ),
        docs,
    }
}

fn emit_plugin_event_impl(
    js: Option<&mut helix_js::host::JsHost>,
    editor: &mut Editor,
    name: &str,
    extra: Option<&str>,
    changes: Option<&[helix_js::DocChange]>,
    // 只有 `cwd-change` 用:(新 cwd, 旧 cwd);两值都在发射点成立，不在 ctx 里
    cwd: Option<(&Path, Option<&Path>)>,
) {
    emit_plugin_event_impl_ctx(js, editor, name, extra, changes, cwd, None, None);
}

/// 同 [`emit_plugin_event_impl`]，但允许**显式指定事件的文档快照**与 doc id。
///
/// 为什么需要：`doc-change` 要**逐文档**派发（后台 buffer 的变更也要发），而
/// `command_context(editor)` 只能拿到当前 view 的文档。`doc_id` 进 payload 让监听方
/// 能分辨；`doc_override` 提供该文档的 path/text（后台文档没有光标 ⇒ cursor/selection 记 0）。
#[allow(clippy::too_many_arguments)]
fn emit_plugin_event_impl_ctx(
    js: Option<&mut helix_js::host::JsHost>,
    editor: &mut Editor,
    name: &str,
    extra: Option<&str>,
    changes: Option<&[helix_js::DocChange]>,
    cwd: Option<(&Path, Option<&Path>)>,
    doc_id: Option<u64>,
    doc_override: Option<(Option<String>, String)>,
) {
    let protocol_handlers = crate::plugin_protocol::with_protocol_plugins(editor, |plugins| {
        plugins.has_event_handlers(name)
    });
    if protocol_handlers {
        let payload = serde_json::json!({
            "type": name,
            "api_version": 1,
            "extra": extra,
        })
        .to_string();
        let outcomes = crate::plugin_protocol::with_protocol_plugins(editor, |plugins| {
            plugins.dispatch_event(name, payload, std::time::Duration::from_millis(500))
        });
        for (plugin, outcome) in outcomes {
            match outcome {
                Ok(result) => {
                    if let Some(messages) =
                        result.get("messages").and_then(serde_json::Value::as_array)
                    {
                        let texts: Vec<&str> = messages
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .collect();
                        if !texts.is_empty() {
                            editor.set_status(texts.join(" "));
                        }
                    }
                }
                Err(error) => {
                    let text = format!(
                        "protocol plugin '{plugin}' event '{name}' failed: {:?}: {}",
                        error.code, error.message
                    );
                    if let Some(st) = crate::session_host::get(editor) {
                        helix_js::log::error_in(&st, "event", &text);
                    }
                    editor.set_error(text);
                }
            }
        }
    }
    let host_state = js
        .as_deref()
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(editor));
    let Some(st) = host_state.as_deref() else {
        return;
    };
    if !helix_js::has_handlers_in(st, name) {
        return;
    }
    let mut ctx = command_context(editor);
    if let Some((path, text)) = doc_override {
        ctx.path = path;
        ctx.text = text;
        ctx.cursor = (0, 0);
        ctx.selection = ((0, 0), (0, 0));
    }

    let emitted = if let Some((cwd, prev)) = cwd {
        helix_js::emit_cwd_change_in(st, &ctx, prev, cwd)
    } else if let Some(changes) = changes {
        match doc_id {
            Some(id) => helix_js::emit_doc_change_for_in(st, &ctx, id, changes),
            None => helix_js::emit_doc_change_in(st, &ctx, changes),
        }
    } else {
        helix_js::emit_event_in(st, name, &ctx, extra)
    };
    if let Err(err) = emitted {
        helix_js::log::error_in(
            st,
            &format!("event:{name}"),
            format!("handler failed: {err}"),
        );
        editor.set_error(format!("plugin event '{name}' failed: {err}"));
        return;
    }
    let cursor_reqs = helix_js::take_cursor_requests_in(st);
    if !cursor_reqs.is_empty() {
        if let Err(err) = apply_cursor_requests(editor, &cursor_reqs) {
            editor.set_error(format!("plugin event '{name}' cursor failed: {err}"));
        }
    }
    let edits = helix_js::take_edits_in(st);
    if !edits.is_empty() {
        if let Err(err) = apply_plugin_edits(editor, &edits) {
            editor.set_error(format!("plugin event '{name}' edits failed: {err}"));
            // 编辑失败:装饰坐标基于未生效的编辑,丢弃避免下一 drain 点按过期文本换算
            let _ = helix_js::take_decorations_in(st);
            return;
        }
    }
    // 装饰也在编辑之后应用（坐标按应用时文本换算）；失败不阻断消息回显
    let decorations = helix_js::take_decorations_in(st);
    if !decorations.is_empty() {
        if let Err(err) = apply_plugin_decorations(editor, &decorations) {
            editor.set_error(format!("plugin event '{name}' decorations failed: {err}"));
        }
    }
    // 编辑成功应用后才显示 echo 消息，避免失败时状态栏信息误导
    let msgs = helix_js::take_messages_in(st);
    if !msgs.is_empty() {
        editor.set_status(msgs.join(" "));
    }
    // 事件处理器里的 set_theme/reset_theme 同帧应用
    if helix_js::take_theme_dirty_in(st) {
        let overrides = helix_js::theme_overrides_in(st);
        apply_theme_overrides(editor, Some(&overrides));
    }
}

/// 0-based 行列 → char 索引（越界 clamp）
pub(crate) fn pos_to_char(text: &Rope, row: usize, col: usize) -> usize {
    let line = row.min(text.len_lines().saturating_sub(1));
    let line_start = text.line_to_char(line);
    (line_start + col).min(text.len_chars())
}

/// 应用插件光标/选区请求（在编辑事务之前——事务的 selection 重映射会把
/// 快照坐标的光标正确推进）
pub(crate) fn apply_cursor_requests(
    editor: &mut Editor,
    reqs: &[helix_js::CursorRequest],
) -> anyhow::Result<()> {
    use helix_core::{Range, Selection, SmallVec};
    let (view, doc) = current!(editor);
    let text = doc.text();
    // 先全部算完再逐个应用：避免 text（对 doc 的不可变借用）与 set_selection 冲突
    let selections: Vec<Selection> = reqs
        .iter()
        .map(|req| match req {
            helix_js::CursorRequest::SetCursor { row, col } => {
                Selection::point(pos_to_char(text, *row, *col))
            }
            helix_js::CursorRequest::SetSelection { anchor, head } => {
                let a = pos_to_char(text, anchor.0, anchor.1);
                let h = pos_to_char(text, head.0, head.1);
                Selection::single(a, h)
            }
            helix_js::CursorRequest::SetSelections(sel) => {
                // 多选区：先排序再取末位作 primary（normalize 只重定位 primary，不保证末位）
                let mut ranges: SmallVec<[Range; 1]> = sel
                    .iter()
                    .map(|(a, h)| {
                        Range::new(pos_to_char(text, a.0, a.1), pos_to_char(text, h.0, h.1))
                    })
                    .collect();
                ranges.sort_unstable_by_key(Range::from);
                let primary = ranges.len() - 1;
                Selection::new(ranges, primary)
            }
        })
        .collect();
    for selection in selections {
        doc.set_selection(view.id, selection);
    }
    Ok(())
}

/// 把插件 Edit（0-based 行列，原始快照坐标）按目标 buffer 分组，每组一个 Transaction。
/// None = 当前 buffer（现状）；Some(path) = 其它 buffer。每个被改 buffer 一次撤销。
pub(crate) fn apply_plugin_edits(
    editor: &mut Editor,
    edits: &[helix_js::Edit],
) -> anyhow::Result<()> {
    use helix_core::Change;

    // 按目标分组，保持组内顺序
    // 两条路由(edit.doc=None = 当前 buffer;Some(path) = by_path)在"当前 buffer 自己的路径"上
    // 会落到两个组,但**不会**多出一次撤销:实测同一 doc 的两组在 history 里合成一步
    // (回归测试:plugin_cross_buffer.rs::plugin_edit_same_doc_two_routes_one_undo —— 一次 u
    //  同时回退两处,第二次 u 无变化)。⇒ 无需归一化 None/Some;原先此处"两次撤销"的顾虑不成立。
    let mut groups: Vec<(Option<String>, Vec<&helix_js::Edit>)> = Vec::new();
    for edit in edits {
        if let Some(g) = groups.iter_mut().find(|(p, _)| p == &edit.doc) {
            g.1.push(edit);
        } else {
            groups.push((edit.doc.clone(), vec![edit]));
        }
    }

    let build_txn = |text: &Rope, group: &[&helix_js::Edit]| -> anyhow::Result<Transaction> {
        let to_char = |(row, col): (usize, usize)| pos_to_char(text, row, col);
        let mut changes: Vec<Change> = group
            .iter()
            // 用户把 (start,end) 传反时 swap 规范化，避免 helix 的 debug_assert 崩溃
            .map(|edit| {
                let (s, en) = (to_char(edit.start), to_char(edit.end));
                let (from, to) = if s <= en { (s, en) } else { (en, s) };
                (from, to, Some(edit.insert.clone().into()))
            })
            .collect();
        changes.sort_by_key(|c| c.0);
        for w in changes.windows(2) {
            if w[0].1 > w[1].0 {
                bail!("overlapping edits");
            }
        }
        Ok(Transaction::change(text, changes.into_iter()))
    };

    // 组间部分应用:前序组事务已提交不回滚(每组一个 Transaction 的设计语义,与规格 2.4 报错不崩一致)
    for (target, group) in &groups {
        match target {
            None => {
                let (view, doc) = current!(editor);
                let text = doc.text().clone();
                let txn = build_txn(&text, group)?;
                doc.apply(&txn, view.id);
            }
            Some(path) => {
                // 命令期间被关闭 → 报错（不崩），与“plugin edit failed”惯例一致
                let id = editor
                    .documents
                    .iter()
                    .find(|(_, d)| {
                        d.path()
                            .is_some_and(|p| p.to_string_lossy() == path.as_str())
                    })
                    .map(|(id, _)| *id)
                    .ok_or_else(|| anyhow!("plugin edit: buffer '{path}' not open"))?;
                // 兜底 ensure_view_init：多窗口下当前 view 可能从未访问过后台 doc，
                // 直接 apply 会因 selections 缺条目 panic——用内置三路兑底取有条目的 view
                let view_id = editor.get_synced_view_id(id);
                let doc = editor
                    .document_mut(id)
                    .ok_or_else(|| anyhow!("plugin edit: buffer '{path}' disappeared"))?;
                let text = doc.text().clone();
                let txn = build_txn(&text, group)?;
                doc.apply(&txn, view_id);
            }
        }
    }
    Ok(())
}

/// 把插件装饰请求按 doc 应用:Clear → 清空;VirtualText/Highlight → 追加(整体替换)。
/// doc: None(仅脚本重载产生)→ 清空所有 doc。未打开 path → 静默忽略(尽力而为层)。
pub(crate) fn apply_plugin_decorations(
    editor: &mut Editor,
    reqs: &[helix_js::DecorationRequest],
) -> anyhow::Result<()> {
    use helix_view::document::{PluginHighlight, PluginInlineAnnotation};

    // 全局清空(脚本重载):先独立处理,避免与 per-doc 借用交错
    let has_global_clear = reqs.iter().any(|r| r.doc.is_none());
    if has_global_clear {
        for doc in editor.documents.values_mut() {
            doc.clear_plugin_decorations();
        }
    }
    let per_doc = reqs.iter().filter(|r| r.doc.is_some());
    let mut by_doc: Vec<(&String, Vec<&helix_js::DecorationRequest>)> = Vec::new();
    for req in per_doc {
        let path = req.doc.as_ref().unwrap();
        if let Some(g) = by_doc.iter_mut().find(|(p, _)| p == &path) {
            g.1.push(req);
        } else {
            by_doc.push((path, vec![req]));
        }
    }
    for (path, group) in by_doc {
        let Some(id) = editor
            .documents
            .iter()
            .find(|(_, d)| {
                d.path()
                    .is_some_and(|p| p.to_string_lossy() == path.as_str())
            })
            .map(|(id, _)| *id)
        else {
            continue; // 未打开 → 忽略
        };
        let doc = editor.document_mut(id).expect("found above");
        let text = doc.text().clone();
        let mut virtual_text = Vec::new();
        let mut highlights = Vec::new();
        for req in group {
            match &req.kind {
                helix_js::DecorationKind::Clear => {
                    virtual_text.clear();
                    highlights.clear();
                }
                helix_js::DecorationKind::VirtualText {
                    row,
                    col,
                    text: t,
                    style,
                } => {
                    virtual_text.push(PluginInlineAnnotation {
                        char_idx: pos_to_char(&text, *row, *col),
                        text: t.clone().into(),
                        style: style.clone(),
                    });
                }
                helix_js::DecorationKind::Highlight {
                    sr,
                    sc,
                    er,
                    ec,
                    style,
                } => {
                    let mut start = pos_to_char(&text, *sr, *sc);
                    let mut end = pos_to_char(&text, *er, *ec);
                    // 反向区间(sr,sc)>(er,ec) 归一化,与 apply_plugin_edits 的 swap 同款
                    if start > end {
                        std::mem::swap(&mut start, &mut end);
                    }
                    highlights.push(PluginHighlight {
                        start,
                        end,
                        style: style.clone(),
                    });
                }
            }
        }
        // 写入统一注解存储；Document 负责排序并重建旧投影
        doc.set_plugin_decorations(virtual_text, highlights);
    }
    Ok(())
}

/// 插件弹窗 layer 名 → &'static str 的 intern 表（挂在会话的 `HostState` 扩展槽里）：
/// compositor 层 id 需 &'static str，每名字只 leak 一次；同名后续 open 复用同一 id
/// （replace_or_push 同层替换的判据）。
#[derive(Default)]
struct LayerInterns(std::cell::RefCell<HashMap<String, &'static str>>);
fn layer_id(st: &helix_js::host::HostState, layer: &str) -> &'static str {
    helix_js::host::with_extension::<LayerInterns, _>(st, |interns| {
        let mut m = interns.0.borrow_mut();
        *m.entry(layer.to_string())
            .or_insert_with(|| Box::leak(layer.to_string().into_boxed_str()))
    })
}

mod session_runtime;
/// 消费插件 UI 请求：MapKey 注入 keymap、OpenPopup 推层都经 job 通道
/// （闭包只捕获 owned 数据，满足 'static + Send）。
mod ui_requests;

// 43 个 arm 的 handler 按族放在 `ui_requests/`(一律 `handle_` 前缀,避免与本文件的同名函数互相遮蔽)
use ui_requests::*;

pub(crate) fn snapshot_buffer_text(
    editor: &helix_view::Editor,
    req: &helix_js::BufferTextReq,
) -> Result<String, String> {
    ui_requests::buffer::snapshot_text(editor, req)
}

pub(crate) fn apply_ui_requests(
    mut js: Option<&mut helix_js::host::JsHost>,
    reqs: Vec<helix_js::UiRequest>,
) -> anyhow::Result<()> {
    for req in reqs {
        match session_runtime::route_request(req) {
            Ok(cmd) => session_runtime::apply_command(js.as_deref_mut(), cmd)?,
            Err(req) => handle_legacy_ui_request(js.as_deref_mut(), *req)?,
        }
    }
    Ok(())
}

fn handle_legacy_ui_request(
    mut js: Option<&mut helix_js::host::JsHost>,
    req: helix_js::UiRequest,
) -> anyhow::Result<()> {
    match req {
        helix_js::UiRequest::OpenPopup(req) => popup::handle_popup_request(js.as_deref_mut(), req)?,
        helix_js::UiRequest::Quit => doc::handle_quit()?,
        // 热重载排到 job 队列 ⇒ 在**命令边界**跑，不与当前 JS 栈重入（`reload_plugins`
        // 会在 boa 上重跑全部脚本，同步跑必 panic）。`None` 走的是同一条自由函数
        // 路径（`JsHost::reload_all` 只是 `pump(reload_all)` 的排他性包装）。
        helix_js::UiRequest::ReloadPlugins => job::dispatch_blocking(|editor, _compositor, js| {
            if let Err(e) = reload_plugins(js, editor) {
                editor.set_error(format!("reload_plugins: {e}"));
            }
        }),
        // `helix.plugin.unload(name)` 走到这里:与 `:plugin-unload` 同一实现,
        // 但必须**在 job 里**跑 —— 回收前的 `onUnload` 要再进引擎。
        helix_js::UiRequest::UnloadPlugin(req) => {
            job::dispatch_blocking(move |editor, _compositor, js| {
                let host_state = js
                    .as_deref()
                    .map(|h| h.state_rc().clone())
                    .or_else(|| crate::session_host::get(editor));
                let Some(st) = host_state.as_deref() else {
                    return;
                };
                let report = helix_js::unload_plugin(st, &req.name);
                helix_js::host::push_message_in(
                        st,
                        format!(
                            "unloaded {}: {} commands / {} handlers / {} hooks / {} keys / {} key-scopes / {} themes / {} vars / {} providers / {} advice / {} popups / {} panels",
                            report.name,
                            report.commands,
                            report.handlers,
                            report.hooks,
                            report.keymaps,
                            report.scopes,
                            report.themes,
                            report.vars,
                            report.providers,
                            report.advice,
                            report.popups,
                            report.panels
                        ),
                    );
                for msg in take_messages_for(js.as_deref()) {
                    editor.set_status(msg);
                }
                // 解绑键位 / 关闭弹窗面板(与 :plugin-unload 同一条 drain)
                let reqs = take_ui_requests_for(js.as_deref());
                if let Err(e) = apply_ui_requests(js, reqs) {
                    editor.set_error(format!("plugin.unload: {e}"));
                }
            })
        }
        helix_js::UiRequest::ClosePopup(req) => popup::handle_close_popup(js.as_deref_mut(), req)?,
        helix_js::UiRequest::OpenScratchFile(req) => doc::handle_open_scratch_file(req)?,
        helix_js::UiRequest::OpenFile(req) => doc::handle_open_file(req)?,
        helix_js::UiRequest::ObjectOp(req) => ui_requests::object::handle_object_op(req)?,
        helix_js::UiRequest::BufferText(req) => ui_requests::buffer::handle_buffer_text(req)?,
        helix_js::UiRequest::ContentOp(req) => ui_requests::content::handle_content_op(req)?,
        helix_js::UiRequest::SetPaneBuffer(req) => {
            ui_requests::content::handle_set_pane_buffer(req)?
        }
        helix_js::UiRequest::Watch(req) => {
            watch::apply_watch(js.as_deref_mut(), helix_js::UiRequest::Watch(req))?
        }
        helix_js::UiRequest::Unwatch(req) => {
            watch::apply_watch(js.as_deref_mut(), helix_js::UiRequest::Unwatch(req))?
        }
        helix_js::UiRequest::OpenPicker(req) => picker::handle_open_picker(req)?,
        helix_js::UiRequest::FocusBuffer(req) => doc::handle_focus_buffer(req)?,
        helix_js::UiRequest::MoveBuffer(req) => doc::handle_move_buffer(req)?,
        helix_js::UiRequest::FoldOpen(req) => fold::handle_fold_open(req)?,
        helix_js::UiRequest::FoldClose(req) => fold::handle_fold_close(req)?,
        helix_js::UiRequest::FoldToggle(req) => fold::handle_fold_toggle(req)?,
        helix_js::UiRequest::FoldOpenAll => fold::handle_fold_open_all()?,
        helix_js::UiRequest::FoldCloseAll => fold::handle_fold_close_all()?,
        helix_js::UiRequest::OpenBufferLeaf(req) => doc::handle_open_buffer_leaf(req)?,
        helix_js::UiRequest::SetTheme(req) => editor::handle_set_theme(req)?,
        helix_js::UiRequest::MapKey(req) => editor::handle_map_key(js.as_deref(), req)?,
        helix_js::UiRequest::ServerOp(req) => server::handle_server_op(req)?,
        helix_js::UiRequest::ServerListRows(req) => server::handle_server_list_rows(&mut js, req)?,
        helix_js::UiRequest::ServerTask(req) => server::handle_server_task(req)?,
        _ => unreachable!("pane/terminal requests are routed through session_runtime"),
    }
    Ok(())
}

/// 解析 helix.map 的 mode / 键序列 / 命令名为 owned 数据（job 闭包要求 'static + Send）。
/// 实际注入（链式 KeyTrieNode → merge_keys → store）在 Keymaps::insert_binding。
pub(crate) fn parse_plugin_binding(
    st: Option<&helix_js::host::HostState>,
    mode: &str,
    key: &str,
    command: &str,
    doc_override: Option<&str>,
) -> anyhow::Result<(Mode, Vec<KeyEvent>, MappableCommand)> {
    use std::str::FromStr;

    let mode = match mode {
        "normal" => Mode::Normal,
        "insert" => Mode::Insert,
        "select" => Mode::Select,
        other => bail!("helix.map: unknown mode '{other}'"),
    };
    let mut keys: Vec<KeyEvent> = Vec::new();
    for token in key.split_whitespace() {
        match KeyEvent::from_str(token) {
            Ok(k) => keys.push(k),
            // "gd" 这类多字符缩写：逐字符拆成独立键（默认键位表同款解析）
            Err(_) => {
                for ch in token.chars() {
                    keys.push(
                        KeyEvent::from_str(&ch.to_string())
                            .map_err(|_| anyhow!("helix.map: cannot parse key '{token}'"))?,
                    );
                }
            }
        }
    }
    if keys.is_empty() {
        bail!("helix.map: empty key sequence");
    }
    // 叶子：命令名转 Typable，交给 MappableCommand::execute 的插件回退执行。
    // 描述优先用单条绑定覆盖，其次插件命令注册表，最后原生命令表。
    let doc = doc_override
        .map(str::to_string)
        .or_else(|| st.and_then(|st| helix_js::command_doc_in(st, command)))
        .or_else(|| {
            TYPABLE_COMMAND_MAP
                .get(command)
                .map(|cmd| cmd.doc.to_string())
        })
        .or_else(|| {
            MappableCommand::STATIC_COMMAND_LIST
                .iter()
                .find(|cmd| cmd.name() == command)
                .map(|cmd| cmd.doc().to_string())
        })
        .unwrap_or_default();
    let cmd = MappableCommand::Typable {
        name: command.to_string(),
        args: String::new(),
        doc,
    };
    Ok((mode, keys, cmd))
}

/// 插件加载/重载失败：状态栏 + `:js-log` 双写。
///
/// 状态栏是单槽、下一条消息就会盖掉；reload/load 失败以前只写状态栏，
/// 事后 `:js-log` 查不到。插件命令异常已经这样记，这里补齐命令路径。
fn report_plugin_error(editor: &mut Editor, target: &str, msg: &str) {
    if let Some(st) = crate::session_host::get(editor) {
        helix_js::log::error_in(&st, target, msg);
    }
    editor.set_error(msg.to_string());
}

fn plugin_reload(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    match args.first() {
        None => reload_plugins(cx.js.as_deref_mut(), cx.editor),
        Some(name) => reload_plugin_one(cx.js.as_deref_mut(), cx.editor, name),
    }
}

/// `:plugin-reload <name>` —— 只重载一个插件。
fn reload_plugin_one(
    js: Option<&mut helix_js::host::JsHost>,
    editor: &mut Editor,
    name: &str,
) -> anyhow::Result<()> {
    let host_state = js
        .as_deref()
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(editor));
    let Some(st) = host_state.as_deref() else {
        return Err(anyhow!("plugin-reload: 需要 JS 宿主"));
    };
    let has_protocol_runtime = crate::plugin_protocol::with_protocol_plugins(editor, |plugins| {
        plugins
            .runtimes
            .iter()
            .any(|runtime| runtime.name() == name)
    });
    if has_protocol_runtime {
        helix_js::unload_plugin(st, name);
        let reloaded = crate::plugin_protocol::with_protocol_plugins(editor, |plugins| {
            plugins.reload_runtime(name, std::time::Duration::from_secs(5))
        })
        .map_err(|error| {
            anyhow!(
                "plugin-reload '{name}': {:?}: {}",
                error.code,
                error.message
            )
        })?;
        if let Some(reloaded) = reloaded {
            for (id, panel) in reloaded.surfaces {
                let request = if panel {
                    helix_js::UiRequest::ClosePanel(helix_js::ClosePanelReq { id })
                } else {
                    helix_js::UiRequest::ClosePopup(helix_js::ClosePopupReq { id })
                };
                helix_js::push_ui_request_in(st, request);
            }
            for request in reloaded.keymaps {
                helix_js::push_ui_request_in(st, request);
            }
            let msgs = take_messages_for(js.as_deref());
            if helix_js::take_theme_dirty_in(st) {
                let overrides = helix_js::theme_overrides_in(st);
                apply_theme_overrides(editor, Some(&overrides));
            }
            let cfg_errors = helix_js::refresh_plugin_configs_in(st);
            let reqs = take_ui_requests_for(js.as_deref());
            apply_ui_requests(js, reqs)?;
            crate::reload::ReloadReport::plugins(
                format!("plugin '{name}' reloaded"),
                msgs,
                Vec::new(),
                cfg_errors,
            )
            .apply_to_editor(editor, "plugin-reload");
            return Ok(());
        }
    }
    let reloaded = helix_js::reload_one(st, name);
    match reloaded {
        Ok(()) => {
            let msgs = take_messages_for(js.as_deref());
            if helix_js::take_theme_dirty_in(st) {
                let overrides = helix_js::theme_overrides_in(st);
                apply_theme_overrides(editor, Some(&overrides));
            }
            let cfg_errors = helix_js::refresh_plugin_configs_in(st);
            let reqs = take_ui_requests_for(js.as_deref());
            apply_ui_requests(js, reqs)?;
            crate::reload::ReloadReport::plugins(
                format!("plugin '{name}' reloaded"),
                msgs,
                Vec::new(),
                cfg_errors,
            )
            .apply_to_editor(editor, "plugin-reload");
            Ok(())
        }
        Err(err) => {
            let msg = format!("plugin-reload '{name}': {err}");
            report_plugin_error(editor, "plugin-reload", &msg);
            let reqs = take_ui_requests_for(js.as_deref());
            apply_ui_requests(js, reqs)?;
            Ok(())
        }
    }
}

/// 热重载共享逻辑：reload_all → drain 消息/主题/UI 请求（:plugin-reload 与 :plugin reload 共用）
pub(crate) fn reload_plugins(
    js: Option<&mut helix_js::host::JsHost>,
    editor: &mut Editor,
) -> anyhow::Result<()> {
    // 重跑脚本是执行 JS：需要本会话的显式宿主态。
    let host_state = js
        .as_deref()
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(editor));
    let Some(st) = host_state.as_deref() else {
        return Err(anyhow!("plugin-reload: 需要 JS 宿主"));
    };
    let protocol_surfaces = crate::plugin_protocol::with_protocol_plugins(editor, |plugins| {
        plugins.unload_all_runtimes()
    });
    for (id, panel) in protocol_surfaces {
        let request = if panel {
            helix_js::UiRequest::ClosePanel(helix_js::ClosePanelReq { id })
        } else {
            helix_js::UiRequest::ClosePopup(helix_js::ClosePopupReq { id })
        };
        helix_js::push_ui_request_in(st, request);
    }
    let reloaded = helix_js::reload_all(st);
    match reloaded {
        Ok(()) => {
            let msgs = take_messages_for(js.as_deref());
            // 脚本里的 helix.map 重跑会再入队 MapKey，必须像 plugin_load 一样 drain
            // ponytail: 键位绑定只重应用不撤销——旧脚本移除/改名的绑定残留需重启才能清掉（编辑器侧 Keymaps 无 API）
            if helix_js::take_theme_dirty_in(st) {
                // reload 重置了插件状态（覆盖清空）；若重跑脚本重新 set_theme 则应用新覆盖，否则还原基准
                let overrides = helix_js::theme_overrides_in(st);
                apply_theme_overrides(editor, Some(&overrides));
            }
            // 脚本已重跑 ⇒ define_config 的 schema 是最新的,重建合并缓存(:plugin-reload /
            // `helix.reload_plugins()` / `:plugin reload` 都走这里)。
            // 必须在 apply_ui_requests 之前:它会把 `js` 移走。
            let cfg_errors = helix_js::refresh_plugin_configs_in(st);
            let reqs = take_ui_requests_for(js.as_deref());
            apply_ui_requests(js, reqs)?;
            crate::reload::ReloadReport::plugins("plugins reloaded", msgs, Vec::new(), cfg_errors)
                .apply_to_editor(editor, "plugin-reload");
            Ok(())
        }
        Err(err) => {
            let msg = format!("plugin-reload: {err}");
            report_plugin_error(editor, "plugin-reload", &msg);
            // reload_all 入队的 ClosePanel（面板清理）即使重跑失败也要处理，否则僵尸面板残留
            let reqs = take_ui_requests_for(js.as_deref());
            apply_ui_requests(js, reqs)?;
            Ok(())
        }
    }
}

// :plugin 家族：list / install <path> / remove <name> / reload / status

/// `:js-permission`(C-2 的决定入口):
/// * `list` —— 已声明的 manifest 与**待授权**列表(失败可见的最后一步);
/// * `allow|deny <plugin> <cap>` —— 记住一个决定(等价于 zellij 的 request_permission 回答)。
///
/// 为什么要有这条命令:首次询问时检查点会**拒绝本次**并把请求记入 pending;
/// 没有“回答”的入口,那个拒绝就成了死局。
fn js_permission(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let Some(sub) = args.first() else {
        return Err(anyhow!(
            "usage: js-permission <list|allow|deny> [plugin] [cap]"
        ));
    };
    match sub {
        "list" => {
            let Some(st) = cx.session_state() else {
                return Err(anyhow!("js-permission: 需要 JS 宿主"));
            };
            let pending = helix_js::pending_permissions(&st);
            let manifests = helix_js::plugin_manifests(&st);
            let mut lines: Vec<String> = Vec::new();
            for m in &manifests {
                lines.push(match m.permissions {
                    Some(p) => format!(
                        "{}: process={} fs_read={} fs_write={}",
                        m.name, p.process, p.fs_read, p.fs_write
                    ),
                    None => format!("{}: (未声明 permissions ⇒ legacy 放行)", m.name),
                });
            }
            for (plugin, cap) in pending {
                lines.push(format!("待授权: {plugin} 请求 {cap}"));
            }
            // 已记住的决定(allow/deny):`list` 要能看到"我上次答了什么" ——
            // 否则用户无法确认自己的授权/拒绝是否生效(这是 `decisions` 唯一的对外出口)。
            for (plugin, cap, allow) in helix_js::permission_decisions(&st) {
                lines.push(format!(
                    "已{}: {plugin} {cap}",
                    if allow { "允许" } else { "拒绝" }
                ));
            }
            if lines.is_empty() {
                cx.editor
                    .set_status("js-permission: 无声明、无待授权、无决定");
            } else {
                cx.editor.set_status(lines.join(" | "));
            }
        }
        "allow" | "deny" => {
            let (Some(plugin), Some(cap)) = (args.get(1), args.get(2)) else {
                return Err(anyhow!("usage: js-permission {sub} <plugin> <cp>"));
            };
            let Some(st) = cx.session_state() else {
                return Err(anyhow!("js-permission: 需要 JS 宿主"));
            };
            let allow = sub == "allow";
            helix_js::decide_permission(&st, plugin, cap, allow);
            cx.editor.set_status(format!(
                "js-permission: {plugin} {cap} ⇒ {}",
                if allow { "allow" } else { "deny" }
            ));
        }
        other => {
            return Err(anyhow!(
                "js-permission: 未知子命令 '{other}'(list|allow|deny)"
            ))
        }
    }
    Ok(())
}

// plugin 操作核心(:plugin <op> 命令与 JS API helix.plugin.<op> 共用)

fn server(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    // 无参 / `panel` ⇒ 打开**市场窗**（有 arsenal 插件就用它，没有回退到原生 picker）。
    // 一个引擎（本模块）+ 两个前端：`:server <op>` 是命令行，`:arsenal` 是图形市场窗。
    let Some(sub) = args.first() else {
        return server_ui(cx);
    };
    server_op(cx.editor, sub, args.get(1), args.get(2))
}

/// `:server`（无参）：打开 arsenal 市场窗；插件未加载时给出明确错误。
fn server_ui(cx: &mut compositor::Context) -> anyhow::Result<()> {
    match run_plugin_command(cx, "arsenal", &[])? {
        true => Ok(()),
        false => Err(anyhow!(
            "arsenal 插件未加载；先加载 arsenal 或使用 :server list"
        )),
    }
}

mod server_ops;

// `:server` 的实现按子命令拆到 `typed/server_ops/`;
// 这里 re-export 让 `commands::typed::server_op` 的老路径与 `use super::*` 都照旧可用。
pub(crate) use server_ops::server_op;

/// `:layout save|load|list|delete [name]` —— 命名布局的文件持久化。
/// API 本体在 `helix_js::layout_*`(与 `helix.layout.*` 共用同一内核与目录)。
fn layout(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let sub = args
        .first()
        .ok_or_else(|| anyhow!("usage: layout save|load|list|delete [name]"))?;
    let want_name = || -> anyhow::Result<String> {
        args.get(1)
            .map(str::to_string)
            .ok_or_else(|| anyhow!("usage: layout {sub} <name>"))
    };
    let host_state = cx.js.as_deref().map(|h| h.state_rc().clone());
    match sub {
        "save" => {
            let n = want_name()?;
            let Some(st) = host_state.as_deref() else {
                return Err(anyhow!("layout save: 需要 JS 宿主"));
            };
            let saved = helix_js::layout_save_with(st, &n);
            saved.map_err(|e| anyhow!("layout save: {e}"))?;
            let dir = helix_loader::config_dir().join("layouts");
            cx.editor
                .set_status(format!("已保存布局 {n}(目录 {})", dir.display()));
        }
        "load" => {
            let n = want_name()?;
            let Some(st) = host_state.as_deref() else {
                return Err(anyhow!("layout load: 需要 JS 宿主"));
            };
            let loaded = helix_js::layout_load_with(st, &n);
            loaded.map_err(|e| anyhow!("layout load: {e}"))?;
            cx.editor.set_status(format!("已载入布局 {n}"));
        }
        "list" => {
            let names = host_state
                .as_deref()
                .map(helix_js::layout_list_with)
                .unwrap_or_default();
            cx.editor.set_status(if names.is_empty() {
                "没有已保存的布局".to_string()
            } else {
                format!("布局({}): {}", names.len(), names.join(" · "))
            });
        }
        "delete" => {
            let n = want_name()?;
            let Some(st) = host_state.as_deref() else {
                return Err(anyhow!("layout delete: 需要 JS 宿主"));
            };
            let deleted = helix_js::layout_delete_with(st, &n);
            let hit = deleted.map_err(|e| anyhow!("layout delete: {e}"))?;
            cx.editor.set_status(if hit {
                format!("已删除布局 {n}")
            } else {
                format!("没有名为 {n} 的布局")
            });
        }
        other => bail!("layout: unknown subcommand '{other}'(save|load|list|delete)"),
    }
    // load 经 UiRequest::CacheLayout 入队 → 这里统一泵一次
    let reqs = take_ui_requests_for(cx.js.as_deref());
    apply_ui_requests(cx.js.as_deref_mut(), reqs)?;
    Ok(())
}

fn plugin_load(cx: &mut compositor::Context, args: Args, event: PromptEvent) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let Some(path) = args.first() else {
        return Err(anyhow!("usage: plugin-load <path>"));
    };
    let manifest_load = crate::plugin_protocol::manifest_load_info(path)
        .map_err(|e| anyhow!("plugin-load: {e}"))?;
    if let Some(load) = manifest_load.as_ref() {
        if !load.library {
            let name = load.descriptor.name.clone();
            let js_state = cx
                .js
                .as_deref()
                .map(|host| host.state_rc().clone())
                .or_else(|| crate::session_host::get(cx.editor));
            let config = crate::plugin_protocol::init_config_with_host_env(
                load.config.clone(),
                js_state.as_deref(),
            );
            let mut runtime = crate::plugin_protocol::ProtocolPluginRuntime::start_with_runtime(
                load.descriptor.clone(),
                config,
                load.runtime,
                std::time::Duration::from_secs(5),
            )
            .map_err(|e| anyhow!("plugin-load: isolated host failed: {}", e.message))?;
            runtime.set_manifest_keymaps(load.keymaps.clone());
            let mut keymap_reqs = crate::plugin_protocol::manifest_keymap_requests(
                &name,
                &load.keymaps,
                runtime.commands(),
            );
            keymap_reqs.extend(runtime.take_pending_keymaps());
            crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
                plugins.runtimes.push(runtime);
            });
            apply_ui_requests(cx.js.as_deref_mut(), keymap_reqs)?;
            cx.editor.set_status(format!(
                "plugin '{name}' loaded in isolated protocol runtime ({:?})",
                load.runtime
            ));
            return Ok(());
        }
    }
    let host_state = cx
        .js
        .as_deref()
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(cx.editor));
    let (source_path, src) = if let Some(load) = manifest_load.as_ref() {
        (
            load.entry_path.clone(),
            load.config
                .get("script")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
        )
    } else {
        let src = std::fs::read_to_string(path).map_err(|e| {
            let msg = format!("failed to read '{path}': {e}");
            if let Some(st) = host_state.as_deref() {
                helix_js::log::error_in(st, "plugin-load", &msg);
            }
            anyhow!(msg)
        })?;
        (path.to_string(), src)
    };
    // D-2 收尾:加载脚本**就是执行 JS** ⇒ 有宿主走泵入口(独占借用)。
    // 没有宿主 ⇒ 没有地方执行脚本 ⇒ 明确报错(不再退回隐式路径,那会顺手建一个空宿主)。
    let loaded = match cx.with_js(|host| host.load_script_named(&source_path, &src)) {
        Some(loaded) => loaded,
        None => {
            let msg = "plugin-load: 需要 JS 宿主";
            if let Some(st) = host_state.as_deref() {
                helix_js::log::error_in(st, "plugin-load", msg);
            }
            return Err(anyhow!(msg));
        }
    };
    loaded.map_err(|e| {
        let msg = format!("plugin-load: {e}");
        if let Some(st) = host_state.as_deref() {
            helix_js::log::error_in(st, "plugin-load", &msg);
        }
        anyhow!(msg)
    })?;
    let msgs = take_messages_for(cx.js.as_deref());
    if !msgs.is_empty() {
        cx.editor.set_status(msgs.join(" "));
    }
    // 脚本里的 helix.map 入队 MapKey；OpenPopup 推层也经 job 通道
    let reqs = take_ui_requests_for(cx.js.as_deref());
    apply_ui_requests(cx.js.as_deref_mut(), reqs)?;
    // 运行时加载的插件可能刚用 define_config 注册了 schema ⇒ 重建配置缓存
    // (放在最后:校验错误不能被前面的 echo 状态盖掉)
    refresh_plugin_configs(cx.js.as_deref(), cx.editor);
    Ok(())
}

/// `:plugin-unload <name>` —— 卸载**单个**插件:它注册的命令/键位/事件处理器/钩子/
/// 主题覆盖/弹窗全部回收,其它插件不受影响。
///
/// 回收前会先跑 manifest 里的 `onUnload`(不能阻止卸载;错误只进消息队列)。
/// **不做**:JS 全局变量(同 Realm 无法回收)、插件自己起的 pty/外部资源 —— 后者请在
/// `onUnload` 里自己关。实现见 `helix_js::unload_plugin`(`reload_all` 复用同一份)。
fn plugin_unload(
    cx: &mut compositor::Context,
    args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let Some(name) = args.first() else {
        return Err(anyhow!("usage: plugin-unload <name>"));
    };
    let host_state = cx
        .js
        .as_deref()
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(cx.editor));
    let Some(st) = host_state.as_deref() else {
        return Err(anyhow!("plugin-unload: 需要 JS 宿主"));
    };
    let report = helix_js::unload_plugin(st, name);
    let protocol_surfaces = crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
        plugins.unload_runtime(name)
    });
    if let Some(surfaces) = &protocol_surfaces {
        for (id, panel) in surfaces {
            let request = if *panel {
                helix_js::UiRequest::ClosePanel(helix_js::ClosePanelReq { id: *id })
            } else {
                helix_js::UiRequest::ClosePopup(helix_js::ClosePopupReq { id: *id })
            };
            helix_js::push_ui_request_in(st, request);
        }
        helix_js::host::push_message_in(st, format!("unloaded protocol runtime {name}"));
    }
    helix_js::host::push_message_in(
        st,
        format!(
        "unloaded {}: {} commands / {} handlers / {} hooks / {} keys / {} key-scopes / {} themes / {} vars / {} providers / {} advice / {} popups / {} panels",
        report.name,
        report.commands,
        report.handlers,
        report.hooks,
        report.keymaps,
        report.scopes,
        report.themes,
        report.vars,
        report.providers,
        report.advice,
        report.popups,
        report.panels
    ),
    );
    let msgs = take_messages_for(cx.js.as_deref());
    if !msgs.is_empty() {
        cx.editor.set_status(msgs.join(" "));
    }
    // 解绑键位 / 关闭弹窗面板都走 UI 请求队列
    let reqs = take_ui_requests_for(cx.js.as_deref());
    apply_ui_requests(cx.js.as_deref_mut(), reqs)?;
    Ok(())
}

/// :panel-close 入队 ClosePanel 并手动 drain（与 plugin_reload 同款——命令路径的 drain
/// 只在 run_command Ok(true) 分支，TypableCommand 需自己触发）
fn panel_close(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let Some(st) = cx.js.as_deref().map(|h| h.state_rc().clone()) else {
        return Err(anyhow!("panel-close: 需要 JS 宿主"));
    };
    helix_js::close_last_panel_in(&st).map_err(|e| anyhow!("panel-close: {e}"))?;
    let reqs = take_ui_requests_for(cx.js.as_deref());
    apply_ui_requests(cx.js.as_deref_mut(), reqs)?;
    Ok(())
}

/// 打开文档序列化:{current, buffers:[{id, path, name, dirty, language}]}。
/// 每帧由 application.render 写入 helix-js 缓存(buffers/current_buffer 读取)。
/// 把 config.toml 的 `[plugins]` 覆盖交给宿主,并按 schema 重建合并缓存(默认值 + 类型/enum
/// 校验)。返回校验/告警(显示用)。
///
/// 配置状态是**按宿主**的(`HostState.config_overrides` / `configs`)⇒ 进程内多个 app 互不串味。
/// 没有宿主(测试 / 旧入口)时对默认宿主操作。
pub fn build_plugin_configs(
    host: Option<&helix_js::host::JsHost>,
    config: &crate::config::Config,
) -> Vec<String> {
    let plugins = config.plugins.clone().unwrap_or_default();
    let overrides = serde_json::Value::Object(
        plugins
            .iter()
            .map(|(k, v)| (k.clone(), toml_to_json(v)))
            .collect(),
    )
    .to_string();
    match host {
        Some(host) => {
            host.cache_plugin_overrides(&overrides);
            host.refresh_plugin_configs()
        }
        None => Vec::new(),
    }
}

/// 把 `[plugins.<name>.keys]` 推给 JS 宿主（`helix.keymap.resolve` 时**优先于**插件声明），
/// 并对"没有插件认领"的作用域名发警告（写了 `[plugins.ghost.keys]` 但没这个插件 ⇒ 可见）。
///
/// **v1 只支持单键绑定**：键位树里的多键序列（如 `"gg"`）在这个通道表达不了
/// （`PluginKey` 是单次按键的快照）⇒ 跳过并警告，不假装生效。
///
/// 返回要显示给用户的警告（调用方 `editor.set_status`）。
pub fn apply_key_scope_overrides(
    js: Option<&helix_js::host::JsHost>,
    config: &crate::config::Config,
) -> Vec<String> {
    use helix_js::PluginKey;
    use std::str::FromStr;

    let mut overrides: HashMap<String, Vec<(PluginKey, String)>> = HashMap::new();
    let mut warnings = Vec::new();

    for (scope, entries) in &config.key_scopes {
        let mut out: Vec<(PluginKey, String)> = Vec::new();
        for (key, command) in entries {
            // 到这里插件已加载 ⇒ 命令能解析了（`配置解析期`只校验键名，见 Config::key_scopes）
            let key_event = match helix_view::input::KeyEvent::from_str(key) {
                Ok(k) => k,
                Err(_) => continue, // 解析期已警告过
            };
            let Some(pk) = crate::ui::plugin_popup::key_to_plugin_key(&key_event) else {
                warnings.push(format!(
                    "[plugins.{scope}.keys] {key:?}: 这个键无法表达给插件（只支持字符/常见功能键）"
                ));
                continue;
            };
            // 命令存在性：宏（`@:cmd<ret>`）不校验；普通命令在这里给一次性提示
            //（此时插件命令已注册，所以能分辨"真拼错"与"插件没启用"）
            let name = command.trim();
            if !name.starts_with('@') && helix_term_cmd_unknown(name) {
                warnings.push(format!(
                    "[plugins.{scope}.keys] {key:?} = {name:?}: 没有这个命令（插件没启用？\
                     插件自己的命令请写成宏 `@:{}\u{3c}ret\u{3e}`）⇒ 仍然绑上，按下时才报错",
                    name.trim_start_matches(':')
                ));
            }
            out.push((pk, name.trim_start_matches(':').to_string()));
        }
        overrides.insert(scope.clone(), out);
    }

    if let Some(host) = js {
        helix_js::keymap_scope::set_overrides(host.state(), overrides);
    }

    // 有没有插件认领：插件在 config 之后加载 ⇒ 这一步必须在**插件加载完成之后**调
    let claimed: std::collections::HashSet<String> = js
        .map(|host| {
            helix_js::keymap_scope::scope_names(host.state())
                .into_iter()
                .collect()
        })
        .unwrap_or_default();
    for scope in config.key_scopes.keys() {
        if !claimed.contains(scope) {
            warnings.push(format!(
                "[plugins.{scope}.keys] 已读到键位，但**没有插件注册作用域** `{scope}`\
                 （插件没启用？`:keys` 末尾有当前已注册的作用域名）⇒ 已缓存，暂不生效"
            ));
        }
    }
    warnings
}

/// 这条命令名现在（插件加载后）存在吗？（宏不参与；带 `:` 前缀先剥掉）
fn helix_term_cmd_unknown(name: &str) -> bool {
    use std::str::FromStr;
    crate::commands::MappableCommand::from_str(name.trim_start_matches(':')).is_err()
}

/// 插件脚本(重)执行后重建配置缓存。
///
/// `define_config` 只在脚本执行时才注册 schema,而配置缓存只在启动与 `:config-reload` 构建。
/// 不在 load/reload 之后补这一步:运行时新加载的插件 `get_config()` 返回 null(默认值全丢),
/// reload 后新增的 schema 键也没有默认值。
/// 用户覆盖已由 `build_plugin_configs` 缓存在宿主里,这里不需要 Config。
fn refresh_plugin_configs(js: Option<&helix_js::host::JsHost>, editor: &mut helix_view::Editor) {
    let st = js
        .map(|host| host.state_rc().clone())
        .or_else(|| crate::session_host::get(editor));
    if let Some(st) = st.as_deref() {
        for e in helix_js::refresh_plugin_configs_in(st) {
            editor.set_error(e);
        }
    }
}

/// toml::Value → serde_json::Value(用户 config.toml 覆盖值转统一 JSON 处理)
fn toml_to_json(v: &toml::Value) -> serde_json::Value {
    match v {
        toml::Value::Boolean(b) => serde_json::Value::Bool(*b),
        toml::Value::Integer(i) => serde_json::Value::Number((*i).into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        toml::Value::String(s) => serde_json::Value::String(s.clone()),
        toml::Value::Array(a) => serde_json::Value::Array(a.iter().map(toml_to_json).collect()),
        toml::Value::Table(t) => serde_json::Value::Object(
            t.iter()
                .map(|(k, v)| (k.clone(), toml_to_json(v)))
                .collect(),
        ),
        _ => serde_json::Value::Null,
    }
}

/// 折叠快照（当前文档）：`[{start_line, end_line, hidden_lines}]`，供 `helix.fold.list()`。
/// 行号 0-based，`end_line` **不含**（与 `Folds::from_lines` 同一套语义）。
pub fn serialize_folds(editor: &helix_view::Editor) -> String {
    let Some(doc_id) = editor.views.try_get(editor.views.focus).map(|v| v.doc) else {
        return "[]".to_string();
    };
    let Some(doc) = editor.document(doc_id) else {
        return "[]".to_string();
    };
    let text = doc.text().slice(..);
    let folds: Vec<_> = doc
        .folds
        .all()
        .iter()
        .map(|fold| {
            serde_json::json!({
                "start_line": text.char_to_line(fold.start),
                "end_line": text.char_to_line(fold.end),
                "hidden_lines": fold.hidden_lines(text),
            })
        })
        .collect();
    serde_json::Value::Array(folds).to_string()
}

/// 布局用的折叠快照：`{"<绝对路径>": [[start_line, end_line], ...]}`（行号 0-based，end 不含）。
///
/// 只收**有路径**的文档（无名 buffer 没有跨会话/跨布局的锚点）。`helix.layout.get/save`
/// 会把它并进布局 JSON ⇒ `:layout save/load` 自带折叠态。
pub fn serialize_layout_folds(editor: &helix_view::Editor) -> String {
    let mut map = serde_json::Map::new();
    for doc in editor.documents() {
        let Some(path) = doc.path() else {
            continue;
        };
        let text = doc.text().slice(..);
        let pairs: Vec<serde_json::Value> = doc
            .folds
            .all()
            .iter()
            .map(|fold| {
                serde_json::json!([text.char_to_line(fold.start), text.char_to_line(fold.end)])
            })
            .collect();
        if !pairs.is_empty() {
            map.insert(
                path.to_string_lossy().into_owned(),
                serde_json::Value::Array(pairs),
            );
        }
    }
    serde_json::Value::Object(map).to_string()
}

pub fn serialize_buffers(editor: &helix_view::Editor) -> String {
    let current = editor
        .views
        .try_get(editor.views.focus)
        .map(|v| v.doc)
        .unwrap_or_default();
    let buffers: Vec<_> = editor
        .documents
        .iter()
        .map(|(id, doc)| {
            serde_json::json!({
                "id": id.as_u64(),
                "path": doc.path().map(|p| p.to_string_lossy().into_owned()),
                "name": doc
                    .path()
                    .map(|p| {
                        p.file_name()
                            .map(|f| f.to_string_lossy().into_owned())
                            .unwrap_or_else(|| p.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| "[scratch]".to_string()),
                "dirty": doc.is_modified(),
                "readonly": doc.readonly || doc.readonly_forced,
                "language": doc.language_name(),
            })
        })
        .collect();
    serde_json::json!({ "current": current.as_u64(), "buffers": buffers }).to_string()
}

/// 窗口（`View`）快照：`helix.window.*` 与对象关系查询的唯一数据源。
///
/// 只做 O(打开窗口数) 的元数据序列化，不复制文本。`pane_id` 只有 `BufferLeaf`
/// 才有；主 `EditorView` 渲染的未认领窗口为 `null`（见 `docs/api/objects.md`）。
pub fn serialize_windows(
    editor: &helix_view::Editor,
    layout: &crate::ui::layout::LayoutTree,
) -> String {
    use helix_core::Rope;

    fn pos(text: &Rope, offset: usize) -> serde_json::Value {
        let offset = offset.min(text.len_chars());
        let row = text.char_to_line(offset);
        let col = offset.saturating_sub(text.line_to_char(row));
        serde_json::json!({ "row": row, "col": col })
    }

    fn range(text: &Rope, range: helix_core::Range) -> serde_json::Value {
        serde_json::json!({
            "anchor": pos(text, range.anchor),
            "head": pos(text, range.head),
        })
    }

    let mut pane_of_view = std::collections::HashMap::new();
    for leaf in layout.leaf_ids() {
        if let Some(view_id) = layout.view_id_of(leaf) {
            pane_of_view.insert(view_id, leaf);
        }
    }
    for float in layout.floats() {
        if let Some(view_id) = layout.view_id_of(float.id) {
            pane_of_view.insert(view_id, float.id);
        }
    }

    let windows: Vec<_> = editor.views
        .views()
        .map(|(view, focused)| {
            let doc = editor.documents.get(&view.doc);
            let selection = doc.map(|doc| {
                let text = doc.text();
                let selection = doc.selection(view.id);
                serde_json::json!({
                    "anchor": pos(text, selection.primary().anchor),
                    "head": pos(text, selection.primary().head),
                    "ranges": selection.ranges().iter().map(|r| range(text, *r)).collect::<Vec<_>>(),
                    "primary": selection.primary_index(),
                })
            });
            let scroll = doc.map(|doc| {
                let offset = doc.view_offset(view.id);
                serde_json::json!({
                    "anchor": offset.anchor,
                    "horizontal": offset.horizontal_offset,
                    "vertical": offset.vertical_offset,
                })
            });
            serde_json::json!({
                "id": view.id.as_u64(),
                "buffer_id": view.doc.as_u64(),
                "pane_id": pane_of_view.get(&view.id),
                "focused": focused,
                "area": {
                    "x": view.area.x,
                    "y": view.area.y,
                    "w": view.area.width,
                    "h": view.area.height,
                },
                "selection": selection,
                "scroll": scroll,
            })
        })
        .collect();

    let current = editor
        .views
        .try_get(editor.views.focus)
        .map(|view| view.id.as_u64());
    serde_json::json!({ "current": current, "windows": windows }).to_string()
}

/// 当前文档诊断序列化:[{line, message, severity, code, source}]。
/// severity 映射 "error"/"warning"/"info"/"hint"(无显式 severity 时按 Warning)。
/// 每帧由 application.render 写入 helix-js 缓存(diagnostics 读取)。
pub fn serialize_diagnostics(editor: &helix_view::Editor) -> String {
    let Some(doc_id) = editor.views.try_get(editor.views.focus).map(|v| v.doc) else {
        return "[]".to_string();
    };
    // 单一来源：逐文档版本在 handlers/diagnostics.rs —— `lsp-diagnostics` 事件用同一份形状
    crate::handlers::diagnostics::doc_diagnostics_json(editor, doc_id)
}

/// :term-native 打开原生终端面板（PoC 演示命令）：注册两个隐藏命令——
/// __term_native 走真实 JS API 路径（helix.open_terminal 入队 OpenTerminal）并执行；
/// __term_feed 把模拟输出注入对应视图（集成测试用，绕开 pty 时序）。
///
/// cfg 与它唯一的引用点 `TERM_NATIVE_COMMAND` 保持一致：那张表也是
/// `#[cfg(debug_assertions)]`。少了这行,`cargo build --profile opt`(debug_assertions=off)
/// 会报 dead_code —— 而 `clippy --all-targets` 看不见(测试目标里函数仍被用到)。
#[cfg(debug_assertions)]
fn term_native(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let src = r#"
        // 这段是调 JS 路径的调试脚手架:fail-closed 之后必须自己声明能力
        helix.plugin("term-native", { deps: [], permissions: { process: true } });
        let tid;
        helix.register_command("__term_native", () => {
            tid = helix.open_terminal({ cmd: "cat", side: "right", size: 40 });
            helix.term_feed(tid, "hello from pty");
        });
    "#;
    // 没有宿主 ⇒ 连脚本都没处加载(这个演示命令依赖 JS 路径)
    let loaded = cx
        .with_js(|host| host.load_script_named("term-native.js", src))
        .ok_or_else(|| anyhow!("term-native: 需要 JS 宿主"))?;
    loaded.map_err(|e| anyhow!("term-native: {e}"))?;
    let ctx = CommandContext {
        docs: vec![],
        path: None,
        text: String::new(),
        cursor: (0, 0),
        selection: ((0, 0), (0, 0)),
    };
    cx.with_js(|host| host.run_command("__term_native", &ctx))
        .ok_or_else(|| anyhow!("term-native: 需要 JS 宿主"))?
        .map_err(|e| anyhow!("term-native: {e}"))?;
    let msgs = take_messages_for(cx.js.as_deref());
    if !msgs.is_empty() {
        cx.editor.set_status(msgs.join(" "));
    }
    let reqs = take_ui_requests_for(cx.js.as_deref());
    apply_ui_requests(cx.js.as_deref_mut(), reqs)?;
    Ok(())
}

#[allow(clippy::unnecessary_unwrap)]
pub(super) fn command_mode(cx: &mut Context) {
    let mut prompt = Prompt::new(
        ":".into(),
        Some(':'),
        complete_command_line,
        move |cx: &mut compositor::Context, input: &str, event: PromptEvent| {
            if let Err(err) = execute_command_line(cx, input, event) {
                cx.editor.set_error(err.to_string());
            }
        },
    )
    .with_plugin_render(true);
    let host_state = cx.session_state();
    prompt.doc_fn = Box::new(move |input| command_line_doc(host_state.as_deref(), input));

    // Calculate initial completion
    prompt.recalculate_completion(cx.editor);
    cx.push_layer(Box::new(prompt));
}

fn command_line_doc<'a>(
    st: Option<&helix_js::host::HostState>,
    input: &'a str,
) -> Option<Cow<'a, str>> {
    let (command, _, _) = command_line::split(input);
    let command = match TYPABLE_COMMAND_MAP.get(command) {
        Some(cmd) => cmd,
        None => {
            // 插件命令 doc 回退
            return st
                .and_then(|st| helix_js::command_doc_in(st, command))
                .map(Cow::Owned);
        }
    };

    if command.aliases.is_empty() && command.signature.flags.is_empty() {
        return Some(Cow::Borrowed(command.doc));
    }

    let mut doc = command.doc.to_string();

    if !command.aliases.is_empty() {
        write!(doc, "\nAliases: {}", command.aliases.join(", ")).unwrap();
    }

    if !command.signature.flags.is_empty() {
        const ARG_PLACEHOLDER: &str = " <arg>";

        fn flag_len(flag: &Flag) -> usize {
            let name_len = flag.name.len();
            let alias_len = if let Some(alias) = flag.alias {
                "/-".len() + alias.len_utf8()
            } else {
                0
            };
            let arg_len = if flag.completions.is_some() {
                ARG_PLACEHOLDER.len()
            } else {
                0
            };
            name_len + alias_len + arg_len
        }

        doc.push_str("\nFlags:");

        let max_flag_len = command.signature.flags.iter().map(flag_len).max().unwrap();

        for flag in command.signature.flags {
            let mut buf = [0u8; 4];
            let this_flag_len = flag_len(flag);
            write!(
                doc,
                "\n  --{flag_text}{spacer:spacing$}  {doc}",
                doc = flag.doc,
                // `fmt::Arguments` does not respect width controls so we must place the spacers
                // explicitly:
                spacer = "",
                spacing = max_flag_len - this_flag_len,
                flag_text = format_args!(
                    "{}{}{}{}",
                    flag.name,
                    // Ideally this would be written as a `format_args!` too but the borrow
                    // checker is not yet smart enough.
                    if flag.alias.is_some() { "/-" } else { "" },
                    if let Some(alias) = flag.alias {
                        alias.encode_utf8(&mut buf)
                    } else {
                        ""
                    },
                    if flag.completions.is_some() {
                        ARG_PLACEHOLDER
                    } else {
                        ""
                    }
                ),
            )
            .unwrap();
        }
    }

    Some(Cow::Owned(doc))
}

fn complete_command_line(editor: &Editor, input: &str) -> Vec<ui::prompt::Completion> {
    let (command, rest, complete_command) = command_line::split(input);

    if complete_command {
        let plugin_names = crate::session_host::get(editor)
            .map(|st| helix_js::command_names_in(&st))
            .unwrap_or_default();
        let protocol_names: Vec<String> =
            crate::plugin_protocol::with_protocol_plugins(editor, |plugins| {
                plugins
                    .command_entries()
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect()
            });
        fuzzy_match(
            input,
            TYPABLE_COMMAND_LIST
                .iter()
                .map(|command| command.name)
                .chain(TERM_NATIVE_COMMAND.iter().map(|c| c.name))
                .chain(plugin_names.iter().map(String::as_str))
                .chain(protocol_names.iter().map(String::as_str)),
            false,
        )
        .into_iter()
        .map(|(name, _)| (0.., name.to_string().into()))
        .collect()
    } else {
        TYPABLE_COMMAND_MAP
            .get(command)
            .map_or_else(Vec::new, |cmd| {
                let args_offset = command.len() + 1;
                complete_command_args(editor, cmd.signature, &cmd.completer, rest, args_offset)
            })
    }
}

pub fn complete_command_args(
    editor: &Editor,
    signature: Signature,
    completer: &CommandCompleter,
    input: &str,
    offset: usize,
) -> Vec<ui::prompt::Completion> {
    use command_line::{CompletionState, ExpansionKind, Tokenizer};

    // TODO: completion should depend on the location of the cursor instead of the end of the
    // string. This refactor is left for the future but the below completion code should respect
    // the cursor position if it becomes a parameter.
    let cursor = input.len();
    let prefix = &input[..cursor];
    let mut tokenizer = Tokenizer::new(prefix, false);
    let mut args = Args::new(signature, false);
    let mut final_token = None;
    let mut is_last_token = true;

    while let Some(token) = args
        .read_token(&mut tokenizer)
        .expect("arg parsing cannot fail when validation is turned off")
    {
        final_token = Some(token.clone());
        args.push(token.content)
            .expect("arg parsing cannot fail when validation is turned off");
        if tokenizer.pos() >= cursor {
            is_last_token = false;
        }
    }

    // Use a fake final token when the input is not terminated with a token. This simulates an
    // empty argument, causing completion on an empty value whenever you type space/tab. For
    // example if you say `":open README.md "` (with that trailing space) you should see the
    // files in the current dir - completing `""` rather than completions for `"README.md"` or
    // `"README.md "`.
    let token = if is_last_token {
        let token = Token::empty_at(prefix.len());
        args.push(token.content.clone()).unwrap();
        token
    } else {
        final_token.unwrap()
    };

    // Don't complete on closed tokens, for example after writing a closing double quote.
    if token.is_terminated {
        return Vec::new();
    }

    match token.kind {
        TokenKind::Unquoted | TokenKind::Quoted(_) => {
            match args.completion_state() {
                CompletionState::Positional => {
                    // If the completion state is positional there must be at least one positional
                    // in `args`.
                    let n = args
                        .len()
                        .checked_sub(1)
                        .expect("completion state to be positional");
                    let completer = completer.for_argument_number(n);

                    completer(editor, &token.content)
                        .into_iter()
                        .map(|(range, span)| quote_completion(&token, range, span, offset))
                        .collect()
                }
                CompletionState::Flag(_) => fuzzy_match(
                    token.content.trim_start_matches('-'),
                    signature.flags.iter().map(|flag| flag.name),
                    false,
                )
                .into_iter()
                .map(|(name, _)| ((offset + token.content_start).., format!("--{name}").into()))
                .collect(),
                CompletionState::FlagArgument(flag) => fuzzy_match(
                    &token.content,
                    flag.completions
                        .expect("flags in FlagArgument always have completions"),
                    false,
                )
                .into_iter()
                .map(|(value, _)| ((offset + token.content_start).., (*value).into()))
                .collect(),
            }
        }
        TokenKind::Expand | TokenKind::Expansion(ExpansionKind::Shell) => {
            // See the comment about the checked sub expect above.
            let arg_completer = matches!(args.completion_state(), CompletionState::Positional)
                .then(|| {
                    let n = args
                        .len()
                        .checked_sub(1)
                        .expect("completion state to be positional");
                    completer.for_argument_number(n)
                });
            complete_expand(editor, &token, arg_completer, offset + token.content_start)
        }
        TokenKind::Expansion(ExpansionKind::Variable) => {
            complete_variable_expansion(&token.content, offset + token.content_start)
        }
        TokenKind::Expansion(ExpansionKind::Unicode) => Vec::new(),
        TokenKind::Expansion(ExpansionKind::Register) => {
            complete_register_expansion(editor, &token.content, offset + token.content_start)
        }
        TokenKind::ExpansionKind => {
            complete_expansion_kind(&token.content, offset + token.content_start)
        }
    }
}

/// Replace the content and optionally update the range of a positional's completion to account
/// for quoting.
///
/// This is used to handle completions of file or directory names for example. When completing a
/// file with a space, tab or percent character in the name, the space should be escaped by
/// quoting the entire token. If the token being completed is already quoted, any quotes within
/// the completion text should be escaped by doubling them.
fn quote_completion<'a>(
    token: &Token,
    range: ops::RangeFrom<usize>,
    mut span: Span<'a>,
    offset: usize,
) -> (ops::RangeFrom<usize>, Span<'a>) {
    fn replace<'a>(text: Cow<'a, str>, from: char, to: &str) -> Cow<'a, str> {
        if text.contains(from) {
            Cow::Owned(text.replace(from, to))
        } else {
            text
        }
    }

    match token.kind {
        TokenKind::Unquoted if span.content.contains([' ', '\t', '%']) => {
            span.content = Cow::Owned(format!(
                "'{}{}'",
                // Escape any inner single quotes by doubling them.
                replace(token.content[..range.start].into(), '\'', "''"),
                replace(span.content, '\'', "''")
            ));
            // Ignore `range.start` here since we're replacing the entire token. We used
            // `range.start` above to emulate the replacement that using `range.start` would have
            // done.
            ((offset + token.content_start).., span)
        }
        TokenKind::Quoted(quote) => {
            span.content = replace(span.content, quote.char(), quote.escape());
            ((range.start + offset + token.content_start).., span)
        }
        TokenKind::Expand => {
            // NOTE: `token.content_start` is already accounted for in `offset` for `Expand`
            // tokens.
            span.content = replace(span.content, '"', "\"\"");
            ((range.start + offset).., span)
        }
        _ => ((range.start + offset + token.content_start).., span),
    }
}

fn complete_expand(
    editor: &Editor,
    token: &Token,
    completer: Option<&Completer>,
    offset: usize,
) -> Vec<ui::prompt::Completion> {
    use command_line::{ExpansionKind, Tokenizer};

    let mut start = 0;

    // If the expand token contains expansions, complete those.
    while let Some(idx) = token.content[start..].find('%') {
        let idx = start + idx;
        if token.content.as_bytes().get(idx + '%'.len_utf8()).copied() == Some(b'%') {
            // Two percents together are skipped.
            start = idx + ('%'.len_utf8() * 2);
        } else {
            let mut tokenizer = Tokenizer::new(&token.content[idx..], false);
            let token = tokenizer
                .parse_percent_token()
                .map(|token| token.expect("arg parser cannot fail when validation is disabled"));
            start = idx + tokenizer.pos();

            // Like closing quote characters in `complete_command_args` above, don't provide
            // completions if the token is already terminated. This also skips expansions
            // which have already been fully written, for example
            // `"%{cursor_line}:%{cursor_col` should complete `cursor_column` instead of
            // `cursor_line`.
            let Some(token) = token.filter(|t| !t.is_terminated) else {
                continue;
            };

            let local_offset = offset + idx + token.content_start;
            match token.kind {
                TokenKind::Expansion(ExpansionKind::Variable) => {
                    return complete_variable_expansion(&token.content, local_offset);
                }
                TokenKind::Expansion(ExpansionKind::Shell) => {
                    return complete_expand(editor, &token, None, local_offset);
                }
                TokenKind::ExpansionKind => {
                    return complete_expansion_kind(&token.content, local_offset);
                }
                _ => continue,
            }
        }
    }

    match completer {
        // If no expansions were found and an argument is being completed,
        Some(completer) if start == 0 => completer(editor, &token.content)
            .into_iter()
            .map(|(range, span)| quote_completion(token, range, span, offset))
            .collect(),
        _ => Vec::new(),
    }
}

fn complete_variable_expansion(content: &str, offset: usize) -> Vec<ui::prompt::Completion> {
    use expansion::Variable;

    fuzzy_match(
        content,
        Variable::VARIANTS.iter().map(Variable::as_str),
        false,
    )
    .into_iter()
    .map(|(name, _)| (offset.., (*name).into()))
    .collect()
}

fn complete_register_expansion(
    editor: &Editor,
    content: &str,
    offset: usize,
) -> Vec<ui::prompt::Completion> {
    let register_names: Vec<String> = editor
        .registers
        .iter_preview()
        .map(|(ch, _)| ch.to_string())
        .collect();
    fuzzy_match(content, register_names, false)
        .into_iter()
        .map(|(name, _)| (offset.., name.to_string().into()))
        .collect()
}

fn complete_expansion_kind(content: &str, offset: usize) -> Vec<ui::prompt::Completion> {
    use command_line::ExpansionKind;

    fuzzy_match(
        content,
        // Skip `ExpansionKind::Variable` since its kind string is empty.
        ExpansionKind::VARIANTS
            .iter()
            .skip(1)
            .map(ExpansionKind::as_str),
        false,
    )
    .into_iter()
    .map(|(name, _)| (offset.., (*name).into()))
    .collect()
}

fn current_workspace(cx: &compositor::Context) -> std::path::PathBuf {
    let (_, doc) = current_ref!(cx.editor);
    doc.workspace_root().to_path_buf()
}

/// Whether the currently focused document's workspace is trusted for git operations (gix
/// `Trust::Full`).
fn doc_trust_full(editor: &helix_view::Editor) -> bool {
    let (_, doc) = current_ref!(editor);
    editor
        .workspace_trust
        .query(
            doc.workspace_root(),
            helix_loader::workspace_trust::TrustQuery::Git,
        )
        .is_trusted()
}

fn trust_workspace(
    cx: &mut compositor::Context,
    args: Args<'_>,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let workspace = current_workspace(cx);
    cx.editor.workspace_trust.trust(&workspace);

    cx.editor.config_events.0.send(ConfigEvent::Refresh)?;
    // Restart any LSPs that didn't start because trust was missing.
    lsp_restart(cx, args, event)
}

fn untrust_workspace(
    cx: &mut compositor::Context,
    _args: Args<'_>,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let workspace = current_workspace(cx);
    cx.editor.workspace_trust.untrust(&workspace);
    // Drop any workspace overrides that were merged into the live editor config while trust was
    // granted. Running LSPs are not stopped here (use `:lsp-stop` for that); this only handles
    // in-memory config.
    cx.editor.config_events.0.send(ConfigEvent::Refresh)?;
    Ok(())
}

fn exclude_workspace(
    cx: &mut compositor::Context,
    _args: Args<'_>,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }

    let workspace = current_workspace(cx);
    cx.editor.workspace_trust.exclude(&workspace);
    cx.editor.config_events.0.send(ConfigEvent::Refresh)?;
    Ok(())
}

#[cfg(test)]
mod plugin_config_tests {
    use super::build_plugin_configs;
    use std::sync::Mutex;

    /// schema 注册表 / 用户覆盖 / 合并缓存都是进程级 ⇒ 两个用例并行会互相污染,串行化
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn merges_defaults_and_user_override() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let host = helix_js::host::JsHost::new();
        host.seed_config_schema(
            "ft",
            r#"{"show_hidden":{"type":"boolean","default":false},"refresh_ms":{"type":"number","default":500}}"#,
        );
        let mut plugins = toml::Table::new();
        let mut ft = toml::Table::new();
        ft.insert("show_hidden".into(), toml::Value::Boolean(true));
        plugins.insert("ft".into(), toml::Value::Table(ft));
        let config = crate::config::Config {
            plugins: Some(plugins),
            ..Default::default()
        };
        let errors = build_plugin_configs(Some(&host), &config);
        assert!(errors.is_empty(), "无错误: {errors:?}");
        let (json, _) = host.rebuild_configs();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["ft"]["show_hidden"], true, "用户覆盖生效");
        assert_eq!(parsed["ft"]["refresh_ms"], 500, "未覆盖用默认");
    }

    #[test]
    fn config_open_prefers_init_and_never_clobbers_legacy_toml() {
        use super::{config_open_target, ConfigOpenTarget};
        let dir = tempfile::tempdir().unwrap();
        let init = dir.path().join("init.js");
        let legacy = dir.path().join("config.toml");

        // init 存在：永远优先 init
        std::fs::write(&init, "// init\n").unwrap();
        std::fs::write(&legacy, "[editor]\n").unwrap();
        assert_eq!(
            config_open_target(init.clone(), Some(legacy.clone())),
            ConfigOpenTarget::Init(init.clone())
        );

        // init 不存在、legacy 存在：打开 legacy，不创建 init
        std::fs::remove_file(&init).unwrap();
        assert_eq!(
            config_open_target(init.clone(), Some(legacy.clone())),
            ConfigOpenTarget::Legacy(legacy.clone())
        );
        assert!(!init.exists(), "不应偷偷创建 init.js");

        // 两者都不存在：创建 init 是安全的
        std::fs::remove_file(&legacy).unwrap();
        assert_eq!(
            config_open_target(init.clone(), Some(legacy)),
            ConfigOpenTarget::CreateInit(init)
        );
    }

    #[test]
    fn reload_outcome_prefers_config_errors_and_summarizes_messages() {
        use crate::reload::ReloadReport;
        use helix_core::diagnostic::Severity;
        assert_eq!(
            ReloadReport::plugins("plugin 'x' reloaded", vec![], vec![], vec![]).summary(),
            "plugin 'x' reloaded"
        );
        assert_eq!(
            ReloadReport::plugins("plugins reloaded", vec!["one".into()], vec![], vec![]).summary(),
            "plugins reloaded · one"
        );
        let error = ReloadReport::plugins(
            "plugin 'x' reloaded",
            vec![],
            vec![],
            vec!["bad.key".into()],
        );
        assert_eq!(
            error.summary(),
            "plugin 'x' reloaded; 1 config error(s): bad.key"
        );
        assert_eq!(error.severity(), Severity::Error);
    }

    #[test]
    fn config_reload_accepts_only_all() {
        use super::parse_config_reload_arg;
        assert!(!parse_config_reload_arg("").unwrap());
        assert!(parse_config_reload_arg("all").unwrap());
        assert!(parse_config_reload_arg(" all ").unwrap());
        assert!(parse_config_reload_arg("plugins").is_err());
    }

    #[test]
    fn rejects_wrong_type_with_default_fallback() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let host = helix_js::host::JsHost::new();
        host.seed_config_schema(
            "wk",
            r#"{"position":{"type":"enum","default":"bottom-right","options":["bottom-right","bottom-left"]}}"#,
        );
        let mut plugins = toml::Table::new();
        let mut wk = toml::Table::new();
        wk.insert("position".into(), toml::Value::String("center".into())); // 非法
        plugins.insert("wk".into(), toml::Value::Table(wk));
        let config = crate::config::Config {
            plugins: Some(plugins),
            ..Default::default()
        };
        let errors = build_plugin_configs(Some(&host), &config);
        assert!(!errors.is_empty(), "非法 enum 报错");
        let (json, _) = host.rebuild_configs();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["wk"]["position"], "bottom-right", "非法值回退默认");
    }

    #[test]
    fn plugin_set_parses_target_and_values() {
        use super::{plugin_target, plugin_value};
        assert_eq!(
            plugin_target("demo.inline_values").unwrap(),
            ("demo", "inline_values")
        );
        assert!(plugin_target("demo").is_err());
        assert!(plugin_target("demo.a.b").is_err());
        assert_eq!(
            plugin_value("true", "boolean").unwrap(),
            serde_json::json!(true)
        );
        assert_eq!(
            plugin_value("50", "number").unwrap(),
            serde_json::json!(50.0)
        );
        assert!(plugin_value("abc", "number").is_err());
        assert_eq!(
            plugin_value("zh-CN", "enum").unwrap(),
            serde_json::json!("zh-CN")
        );
        assert_eq!(
            plugin_value(r#"["a","b"]"#, "array").unwrap(),
            serde_json::json!(["a", "b"])
        );
    }

    #[test]
    fn runtime_plugin_config_is_validated_and_applied() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let host = helix_js::host::JsHost::new();
        host.seed_config_schema(
            "demo",
            r#"{"inline_values":{"type":"boolean","default":false},"panel_size":{"type":"number","default":40}}"#,
        );
        host.cache_plugin_overrides("{}");
        host.set_plugin_config("demo", "inline_values", serde_json::json!(true))
            .unwrap();
        assert_eq!(
            host.plugin_config_value("demo", "inline_values"),
            Some(serde_json::json!(true))
        );
        assert!(host
            .set_plugin_config("demo", "panel_size", serde_json::json!("bad"))
            .is_err());
        assert!(host
            .set_plugin_config("demo", "missing", serde_json::json!(1))
            .is_err());
    }
}

#[cfg(test)]
mod step_granularity_tests {
    use super::parse_step_granularity;

    #[test]
    fn parses_granularity_and_default() {
        assert_eq!(
            parse_step_granularity("line").unwrap(),
            Some("line".to_string())
        );
        assert_eq!(
            parse_step_granularity("STATEMENT").unwrap(),
            Some("statement".to_string())
        );
        assert_eq!(
            parse_step_granularity("instruction").unwrap(),
            Some("instruction".to_string())
        );
        assert_eq!(parse_step_granularity("default").unwrap(), None);
        assert_eq!(parse_step_granularity("auto").unwrap(), None);
        assert!(parse_step_granularity("byte").is_err());
    }
}
