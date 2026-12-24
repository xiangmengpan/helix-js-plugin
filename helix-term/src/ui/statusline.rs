use helix_core::{coords_at_pos, unicode::width::UnicodeWidthStr, Position};
use helix_lsp::lsp::DiagnosticSeverity;
use helix_view::{
    document::{Mode, SCRATCH_BUFFER_NAME},
    graphics::Rect,
    theme::Style,
    Document, Editor, View,
};

use crate::ui::ProgressSpinners;

use helix_view::editor::StatusLineElement as StatusLineElementID;
use tui::buffer::Buffer as Surface;
use tui::text::{Span, Spans};

fn statusline_ctx_json(ctx: &helix_js::StatuslineCtx) -> serde_json::Value {
    serde_json::json!({
        "path": ctx.path,
        "mode": ctx.mode,
        "cursor": [ctx.cursor.0, ctx.cursor.1],
        "total_lines": ctx.total_lines,
        "diagnostics_error": ctx.diagnostics_error,
        "diagnostics_warning": ctx.diagnostics_warning,
        "window_mode": ctx.window_mode,
        "active_leaf_type": ctx.active_leaf_type,
        "active_leaf_path": ctx.active_leaf_path,
        "modified": ctx.modified,
        "selections": ctx.selections,
        "selections_primary": ctx.selections_primary,
        "read_only": ctx.read_only,
        "encoding": ctx.encoding,
        "line_ending": ctx.line_ending,
        "register": ctx.register,
        "primary_selection_length": ctx.primary_selection_length,
        "indent_style": ctx.indent_style,
        "file_type": ctx.file_type,
        "cwd": ctx.cwd,
        "code_action_hint": ctx.code_action_hint,
        "workspace_diagnostics_error": ctx.workspace_diagnostics_error,
        "workspace_diagnostics_warning": ctx.workspace_diagnostics_warning,
        "workspace_diagnostics_info": ctx.workspace_diagnostics_info,
        "workspace_diagnostics_hint": ctx.workspace_diagnostics_hint,
        "spinner": ctx.spinner,
        "debug": ctx.debug,
        "git_branch": ctx.git_branch,
        "input_badges": ctx.input_badges,
        "proc_stats": ctx.proc_stats.map(|p| serde_json::json!({
            "cpu_ms": p.cpu_ms.unwrap_or(0),
            "rss_kb": p.rss_kb.unwrap_or(0),
        })),
        "config_revision": ctx.config_revision,
        "theme_revision": ctx.theme_revision,
    })
}

pub struct RenderContext<'a> {
    pub editor: &'a Editor,
    pub doc: &'a Document,
    pub view: &'a View,
    pub focused: bool,
    pub spinners: &'a ProgressSpinners,
    pub window_mode: bool,
    /// 平级模式名(Pane/Resize/Move/Scroll/Locked);`None` = 不在任何模式
    pub pane_mode: Option<&'static str>,
    /// 输入层徽标串（`DEBUG│PANE`，栈序）；空串 = 没有层
    pub input_badges: String,
    /// 活动窗口类型(状态栏窗口图标用):editor/buffer/terminal/panel
    pub active_leaf_type: &'static str,
    /// 活动窗口路径(编辑器/buffer 叶子时为当前文件路径)
    pub active_leaf_path: Option<String>,
    pub parts: RenderBuffer<'a>,
    /// D-2/D-3:宿主(状态栏是**每帧**钩子,是重入面最大的一条路径)。
    /// 没有宿主(`None`)时退回 legacy 隐式解析 —— 语义相同,区别只在排他性可否证明。
    pub js: Option<&'a mut helix_js::host::JsHost>,
    /// **L4-③**:构造时捕获的宿主状态(与 `js` 指向同一个宿主)。
    ///
    /// 为什么单独存一份 `Rc`:`js` 是 `&mut JsHost`(泵钩子需要独占),而读状态只需要
    /// `&HostState` —— 两者不能同时从同一个宿主借出来。捕获一份 `Rc` 既避开借用冲突,
    /// 又让本上下文**不依赖隐式宿主**(`None` 时给默认值,不再去猜"当前宿主是谁")。
    pub state: Option<std::rc::Rc<helix_js::host::HostState>>,
}

impl<'a> RenderContext<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        editor: &'a Editor,
        doc: &'a Document,
        view: &'a View,
        focused: bool,
        spinners: &'a ProgressSpinners,
        window_mode: bool,
        pane_mode: Option<&'static str>,
        input_badges: String,
        active_leaf_type: &'static str,
        active_leaf_path: Option<String>,
        js: Option<&'a mut helix_js::host::JsHost>,
    ) -> Self {
        RenderContext {
            editor,
            doc,
            view,
            focused,
            spinners,
            window_mode,
            pane_mode,
            input_badges,
            active_leaf_type,
            active_leaf_path,
            parts: RenderBuffer::default(),
            // 捕获点:构造时从同一宿主取一份 `Rc<HostState>`(见字段注释)
            state: js.as_deref().map(|h| std::rc::Rc::clone(h.state_rc())),
            js,
        }
    }

    /// **L4-③ 测试/手工构造用**:在没有 `js` 的情况下补上状态(集成测试直接 `render` 时用)。
    pub fn with_state(mut self, state: Option<std::rc::Rc<helix_js::host::HostState>>) -> Self {
        self.state = state;
        self
    }
}

#[derive(Default)]
pub struct RenderBuffer<'a> {
    pub left: Spans<'a>,
    pub center: Spans<'a>,
    pub right: Spans<'a>,
}

/// 活动调试会话的状态文本（核心 `dap` 段 / JSON ctx 的同一份数据源）。
pub fn debug_status_text(editor: &Editor) -> Option<String> {
    let client = editor.debug_adapters.get_active_client()?;
    if let Some(frame) = client.current_stack_frame() {
        let file = frame
            .source
            .as_ref()
            .and_then(|s| s.path.as_ref())
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let loc = if file.is_empty() {
            String::new()
        } else {
            format!(" · {file}:{}", frame.line)
        };
        let thread = client
            .thread_id
            .map(|t| format!(" · t{t}"))
            .unwrap_or_default();
        Some(format!("DBG ⏸ {}{}{}", frame.name, loc, thread))
    } else {
        let name = client
            .config
            .as_ref()
            .map(|c| c.name.clone())
            .unwrap_or_else(|| "debug".into());
        Some(format!("DBG ▶ {name}"))
    }
}

pub fn render(context: &mut RenderContext, viewport: Rect, surface: &mut Surface) {
    let base_style = if context.focused {
        context.editor.theme.get("ui.statusline")
    } else {
        context.editor.theme.get("ui.statusline.inactive")
    };

    surface.set_style(viewport.with_height(1), base_style);

    let config = context.editor.config();
    let js_ctx = helix_js::StatuslineCtx {
        path: context.doc.path().map(|p| p.to_string_lossy().into_owned()),
        mode: match context.editor.mode() {
            Mode::Normal => "normal".to_string(),
            Mode::Insert => "insert".to_string(),
            Mode::Select => "select".to_string(),
        },
        cursor: {
            let pos = context
                .doc
                .selection(context.view.id)
                .primary()
                .cursor(context.doc.text().slice(..));
            (
                context.doc.text().char_to_line(pos),
                pos - context
                    .doc
                    .text()
                    .line_to_char(context.doc.text().char_to_line(pos)),
            )
        },
        total_lines: context.doc.text().len_lines(),
        diagnostics_error: context
            .doc
            .diagnostics()
            .iter()
            .filter(|d| d.severity == Some(helix_core::diagnostic::Severity::Error))
            .count(),
        diagnostics_warning: context
            .doc
            .diagnostics()
            .iter()
            .filter(|d| d.severity == Some(helix_core::diagnostic::Severity::Warning))
            .count(),
        window_mode: context.window_mode,
        active_leaf_type: context.active_leaf_type.to_string(),
        active_leaf_path: context.active_leaf_path.clone(),
        modified: context.doc.is_modified(),
        selections: context.doc.selection(context.view.id).len(),
        selections_primary: context.doc.selection(context.view.id).primary_index(),
        read_only: context.doc.readonly || context.doc.readonly_forced,
        encoding: context.doc.encoding().name().to_string(),
        line_ending: match context.doc.line_ending {
            helix_core::LineEnding::Crlf => "CRLF",
            _ => "LF",
        }
        .to_string(),
        register: context.editor.selected_register.map(|r| r.to_string()),
        primary_selection_length: context.doc.selection(context.view.id).primary().len(),
        indent_style: match context.doc.indent_style {
            helix_core::indent::IndentStyle::Tabs => "tabs".to_string(),
            helix_core::indent::IndentStyle::Spaces(n) => {
                format!("{} space{}", n, if n == 1 { "" } else { "s" })
            }
        },
        file_type: context.doc.language_name().map(str::to_string),
        cwd: helix_stdx::env::current_working_dir()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
        code_action_hint: context.focused && context.doc.code_action_hints(context.view.id),
        workspace_diagnostics_error: context
            .editor
            .diagnostics
            .values()
            .flatten()
            .filter(|(d, _)| d.severity == Some(DiagnosticSeverity::ERROR))
            .count(),
        workspace_diagnostics_warning: context
            .editor
            .diagnostics
            .values()
            .flatten()
            .filter(|(d, _)| d.severity == Some(DiagnosticSeverity::WARNING))
            .count(),
        workspace_diagnostics_info: context
            .editor
            .diagnostics
            .values()
            .flatten()
            .filter(|(d, _)| d.severity == Some(DiagnosticSeverity::INFORMATION))
            .count(),
        workspace_diagnostics_hint: context
            .editor
            .diagnostics
            .values()
            .flatten()
            .filter(|(d, _)| d.severity == Some(DiagnosticSeverity::HINT))
            .count(),
        debug: debug_status_text(context.editor),
        spinner: context
            .doc
            .language_servers()
            .find_map(|srv| context.spinners.get(srv.id()).and_then(|s| s.frame()))
            .map(|s| s.to_string()),
        git_branch: context.doc.version_control_head().map(|b| b.to_string()),
        input_badges: context.input_badges.clone(),
        proc_stats: context
            .state
            .as_deref()
            .map(helix_js::proc_stats::cached_sample_in)
            .filter(|s| s.cpu_ms.is_some() || s.rss_kb.is_some()),
        config_revision: context
            .state
            .as_deref()
            .map(helix_js::config_revision_in)
            .unwrap_or(0),
        theme_revision: context
            .state
            .as_deref()
            .map(helix_js::theme_revision_in)
            .unwrap_or(0),
    };
    // D-2:状态栏钩子是最热的 JS 入口(每帧)⇒ 走 `&mut JsHost` 泵入口
    let js_parts = match context.js.as_deref_mut() {
        Some(host) => host.statusline_parts(&js_ctx),
        None => context
            .state
            .as_deref()
            .and_then(|st| helix_js::statusline_parts(st, &js_ctx)),
    };
    // L4-③:用**构造时捕获**的状态(不再摸隐式宿主)。无状态 ⇒ 没有 JS 替换模式。
    let js_replace_inprocess = match context.state.as_deref() {
        Some(st) => helix_js::statusline_replaces(st),
        None => false,
    };
    // Isolated protocol plugins: only query when in-process hook did not answer.
    // Signature lets the runtime reuse its last result when the context is unchanged,
    // so idle frames do not round-trip to the worker.
    let protocol_statusline = if js_parts.is_none() {
        let signature = js_ctx.signature();
        let ctx_value = statusline_ctx_json(&js_ctx);
        crate::plugin_protocol::with_protocol_plugins(context.editor, |plugins| {
            if plugins.has_statusline() {
                plugins.query_statusline(
                    &ctx_value,
                    signature,
                    std::time::Duration::from_millis(250),
                )
            } else {
                None
            }
        })
    } else {
        None
    };
    let protocol_zones = protocol_statusline.as_ref().map(|parts| parts.zones);
    let js_parts = js_parts.or_else(|| {
        protocol_statusline
            .as_ref()
            .map(|parts| parts.parts.clone())
    });
    let js_replace = js_replace_inprocess
        || protocol_statusline
            .as_ref()
            .is_some_and(|parts| parts.replace);

    if js_replace {
        // 全替换模式：左/中/右三区。
        //
        // **弹性布局（2026-11）**：以前按 `zones` 比例**硬分宽**，于是中间空着时那段宽度
        // 白白浪费，左边/右边稍微长一点就被 `set_spans` 截断（用户实测：中区空 ⇒ 左侧文件名被切）。
        // 现在先量内容宽度再定位 —— 比例只在**真放不下**时当“压缩权重”用：
        //   1. 三段都放得下 ⇒ 左左对齐 / 右右对齐 / 中居中于两者之间（内容自适应，0 截断）
        //   2. 左右放得下、中挤不下 ⇒ 左右完整，中只拿剩余（不够就整段不画）
        //   3. 真超载 ⇒ 按 zones 权重压缩左右（中让位），与旧行为一致
        let [zl, zc, zr] = protocol_zones.unwrap_or_else(|| match context.state.as_deref() {
            Some(st) => helix_js::statusline_zones(st),
            None => [1, 1, 1],
        });

        let mut spans: [Spans<'_>; 3] = Default::default();
        if let Some(parts) = js_parts {
            for part in parts {
                let span_style = part
                    .style
                    .as_deref()
                    .map(|s| context.editor.theme.get(s))
                    .unwrap_or_default();
                let mut span: Span = part.text.into();
                span.style = span_style;
                let idx = match part.zone.as_deref() {
                    Some("center") => 1,
                    Some("right") => 2,
                    _ => 0,
                };
                // 段间 gap：除首段外前插 1 空格（无样式）
                if !spans[idx].0.is_empty() {
                    append(&mut spans[idx], Span::from(" "), base_style);
                }
                append(&mut spans[idx], span, base_style);
            }
        }

        let w = viewport.width;
        let lw = spans[0].width() as u16;
        let cw = spans[1].width() as u16;
        let rw = spans[2].width() as u16;
        // 相邻两段都非空时才需要 1 空格间隔
        let gap = |a: u16, b: u16| u16::from(a > 0 && b > 0);
        let lr_gap = gap(lw, rw);
        let lc_gap = gap(lw, cw);
        let cr_gap = gap(cw, rw);

        // `right_alloc` 是**分到的宽度**，不是内容宽度 ⇒ 起点得按内容右对齐算：
        // 内容比宽度短时贴行尾；内容比宽度长时才从行尾倒着裁（与左侧"从头裁"对称）。
        let mut draw = |spans: &[Spans<'_>; 3],
                        left_w: u16,
                        right_alloc: u16,
                        center_x: u16,
                        center_w: u16| {
            surface.set_spans(viewport.x, viewport.y, &spans[0], left_w);
            let center_offset = center_w.saturating_sub(spans[1].width() as u16) / 2;
            surface.set_spans(
                viewport.x + center_x + center_offset,
                viewport.y,
                &spans[1],
                center_w,
            );
            let right_content = spans[2].width() as u16;
            let right_start = w.saturating_sub(right_content.min(right_alloc));
            // 右区**从行尾裁**：内容超宽时保留尾部（`45%` / 圆角 `╮`），在左侧标 `…`。
            // 旧实现用 `set_spans` 从头保留，窄终端会只剩左半边的 `╭`。
            surface.set_spans_truncated(
                viewport.x + right_start,
                viewport.y,
                &spans[2],
                right_alloc,
            );
        };

        let need = lw + lr_gap + cw + lc_gap + cr_gap + rw;
        if need <= w {
            // ── 情形 1：全都放得下 ⇒ 内容自适应（比例完全不参与） ──
            // 中区居中于“左段右侧”与“右段左侧”之间的剩余空隙。
            let lo = lw + lc_gap;
            let hi = w.saturating_sub(rw + cr_gap);
            let avail = hi.saturating_sub(lo);
            draw(&spans, lw, rw, lo, avail);
        } else if lw + lr_gap + rw <= w {
            // ── 情形 2：左右放得下、中区挤不下 ⇒ 左右完整，中区**整段不画**
            //    （不"画一半"：半个 `E2 W1` 比没有更误导。走到这一档意味着剩余宽度必然 < cw）
            draw(&spans, lw, rw, lw + lc_gap, 0);
        } else {
            // ── 情形 3：真超载 ⇒ 按 zones 权重压缩左右，中区隐藏 ──
            let sum = (zl as u32 + zr as u32).max(1);
            let usable = w.saturating_sub(lr_gap) as u32;
            let left_w = (usable * zl as u32 / sum) as u16;
            let right_w = usable.saturating_sub(left_w as u32) as u16;
            let _ = zc; // 中区在这一档没有位置
            draw(&spans, left_w, right_w, left_w, 0);
        }
        return;
    }

    // Left side of the status line.

    // 输入层徽标：`DEBUG` / `DEBUG│PANE` …（栈序，与窗口模式指示分开——调试不是"窗口模式"）
    if !context.input_badges.is_empty() {
        // 不用 `ui.statusline.insert` 覆写样式：那个 scope 的 fg 与状态栏底色相同时字会"消失"
        // （实测：窗口模式指示的 "PANE" 就看不见）。这里用基础样式保证可读。
        let indicator = Span::from(format!("[{}] ", context.input_badges));
        append(&mut context.parts.left, indicator, base_style);
    }

    if context.window_mode {
        // 窗口模式指示：窗口图标（与 replace 模式 statusline.js 的 ICONS.mode.window 同款字符）
        // 平级模式（阶段①）在图标后带上模式名，否则 Pane/Resize/Move/Scroll/Locked 无法区分
        let text = match context.pane_mode {
            Some(m) => format!("\u{f108} {m} "),
            None => "\u{f108} ".to_string(),
        };
        let mut indicator = Span::from(text);
        indicator.style = context.editor.theme.get("ui.statusline.insert");
        append(&mut context.parts.left, indicator, base_style);
    }

    for element_id in &config.statusline.left {
        let render = get_render_function(*element_id);
        (render)(context, |context, span| {
            append(&mut context.parts.left, span, base_style)
        });
    }

    surface.set_spans(
        viewport.x,
        viewport.y,
        &context.parts.left,
        context.parts.left.width() as u16,
    );

    // Right side of the status line.

    for element_id in &config.statusline.right {
        let render = get_render_function(*element_id);
        (render)(context, |context, span| {
            append(&mut context.parts.right, span, base_style)
        })
    }

    // JS 插件状态栏钩子（追加模式）：追加到 right parts（右对齐，插件文本位于最右侧）
    if let Some(parts) = js_parts {
        // 分段渲染：每段可带独立 theme scope（mode 色块 / error / warning / 弱化等）
        for part in parts {
            let span_style = part
                .style
                .as_deref()
                .map(|s| context.editor.theme.get(s))
                .unwrap_or_default();
            let mut span: Span = part.text.into();
            span.style = span_style;
            append(&mut context.parts.right, span, base_style);
        }
    }

    surface.set_spans(
        viewport.x
            + viewport
                .width
                .saturating_sub(context.parts.right.width() as u16),
        viewport.y,
        &context.parts.right,
        context.parts.right.width() as u16,
    );

    // Center of the status line.

    for element_id in &config.statusline.center {
        let render = get_render_function(*element_id);
        (render)(context, |context, span| {
            append(&mut context.parts.center, span, base_style)
        })
    }

    // Width of the empty space between the left and center area and between the center and right area.
    let spacing = 1u16;

    let edge_width = context.parts.left.width().max(context.parts.right.width()) as u16;
    let center_max_width = viewport.width.saturating_sub(2 * edge_width + 2 * spacing);
    let center_width = center_max_width.min(context.parts.center.width() as u16);

    surface.set_spans(
        viewport.x + viewport.width / 2 - center_width / 2,
        viewport.y,
        &context.parts.center,
        center_width,
    );
}

fn append<'a>(buffer: &mut Spans<'a>, mut span: Span<'a>, base_style: Style) {
    span.style = base_style.patch(span.style);
    buffer.0.push(span);
}

/// 已迁移到 JS 插件的元素:核心回退**不再渲染**(文本由 JS 提供)。
/// 保留臂是为 match 穷尽性;元素仍可被用户配置引用(仅回退视图里不显示)。
fn render_none<'a, F>(_context: &mut RenderContext<'a>, _write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
}

fn get_render_function<'a, F>(element_id: StatusLineElementID) -> impl Fn(&mut RenderContext<'a>, F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    match element_id {
        helix_view::editor::StatusLineElement::Mode => render_mode,
        helix_view::editor::StatusLineElement::Spinner => render_none,
        helix_view::editor::StatusLineElement::FileBaseName => render_file_base_name,
        helix_view::editor::StatusLineElement::FileName => render_file_name,
        helix_view::editor::StatusLineElement::FileAbsolutePath => render_file_absolute_path,
        helix_view::editor::StatusLineElement::FileModificationIndicator => render_none,
        helix_view::editor::StatusLineElement::ReadOnlyIndicator => render_none,
        helix_view::editor::StatusLineElement::FileEncoding => render_none,
        helix_view::editor::StatusLineElement::FileLineEnding => render_none,
        helix_view::editor::StatusLineElement::FileIndentStyle => render_none,
        helix_view::editor::StatusLineElement::FileType => render_none,
        helix_view::editor::StatusLineElement::Diagnostics => render_diagnostics,
        helix_view::editor::StatusLineElement::WorkspaceDiagnostics => render_none,
        helix_view::editor::StatusLineElement::Selections => render_none,
        helix_view::editor::StatusLineElement::PrimarySelectionLength => render_none,
        helix_view::editor::StatusLineElement::Position => render_position,
        helix_view::editor::StatusLineElement::PositionPercentage => render_position_percentage,
        helix_view::editor::StatusLineElement::TotalLineNumbers => render_total_line_numbers,
        helix_view::editor::StatusLineElement::Separator => render_separator,
        helix_view::editor::StatusLineElement::Spacer => render_spacer,
        helix_view::editor::StatusLineElement::VersionControl => render_version_control,
        helix_view::editor::StatusLineElement::Register => render_none,
        helix_view::editor::StatusLineElement::CurrentWorkingDirectory => render_none,
        helix_view::editor::StatusLineElement::CodeActionHint => render_none,
        helix_view::editor::StatusLineElement::Debug => render_debug,
    }
}

fn render_mode<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let visible = context.focused;
    let config = context.editor.config();
    let modenames = &config.statusline.mode;
    let mode_str = match context.editor.mode() {
        Mode::Insert => &modenames.insert,
        Mode::Select => &modenames.select,
        Mode::Normal => &modenames.normal,
    };
    let content = if visible {
        format!(" {mode_str} ")
    } else {
        // If not focused, explicitly leave an empty space instead of returning None.
        " ".repeat(mode_str.width() + 2)
    };
    let style = if visible && config.color_modes {
        match context.editor.mode() {
            Mode::Insert => context.editor.theme.get("ui.statusline.insert"),
            Mode::Select => context.editor.theme.get("ui.statusline.select"),
            Mode::Normal => context.editor.theme.get("ui.statusline.normal"),
        }
    } else {
        Style::default()
    };
    write(context, Span::styled(content, style));
}

fn render_diagnostics<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    use helix_core::diagnostic::Severity;
    let (hints, info, warnings, errors) =
        context
            .doc
            .diagnostics()
            .iter()
            .fold((0, 0, 0, 0), |mut counts, diag| {
                match diag.severity {
                    Some(Severity::Hint) | None => counts.0 += 1,
                    Some(Severity::Info) => counts.1 += 1,
                    Some(Severity::Warning) => counts.2 += 1,
                    Some(Severity::Error) => counts.3 += 1,
                }
                counts
            });

    for sev in &context.editor.config().statusline.diagnostics {
        match sev {
            Severity::Hint if hints > 0 => {
                write(context, Span::styled("●", context.editor.theme.get("hint")));
                write(context, format!(" {} ", hints).into());
            }
            Severity::Info if info > 0 => {
                write(context, Span::styled("●", context.editor.theme.get("info")));
                write(context, format!(" {} ", info).into());
            }
            Severity::Warning if warnings > 0 => {
                write(
                    context,
                    Span::styled("●", context.editor.theme.get("warning")),
                );
                write(context, format!(" {} ", warnings).into());
            }
            Severity::Error if errors > 0 => {
                write(
                    context,
                    Span::styled("●", context.editor.theme.get("error")),
                );
                write(context, format!(" {} ", errors).into());
            }
            _ => {}
        }
    }
}

fn get_position(context: &RenderContext) -> Position {
    coords_at_pos(
        context.doc.text().slice(..),
        context
            .doc
            .selection(context.view.id)
            .primary()
            .cursor(context.doc.text().slice(..)),
    )
}

fn render_position<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let position = get_position(context);
    write(
        context,
        format!(" {}:{} ", position.row + 1, position.col + 1).into(),
    );
}

fn render_debug<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    if let Some(text) = debug_status_text(context.editor) {
        write(context, format!(" {text} ").into());
    }
}

fn render_total_line_numbers<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let total_line_numbers = context.doc.text().len_lines();

    write(context, format!(" {} ", total_line_numbers).into());
}

fn render_position_percentage<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let position = get_position(context);
    let maxrows = context.doc.text().len_lines();
    write(
        context,
        format!("{}%", (position.row + 1) * 100 / maxrows).into(),
    );
}

fn render_file_name<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let title = {
        let rel_path = context.doc.relative_path();
        let path = rel_path
            .as_ref()
            .map(|p| p.to_string_lossy())
            .unwrap_or_else(|| {
                context
                    .doc
                    .scratch_name
                    .as_deref()
                    .map(Into::into)
                    .unwrap_or_else(|| SCRATCH_BUFFER_NAME.into())
            });
        format!(" {} ", path)
    };

    write(context, title.into());
}

fn render_file_absolute_path<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let title = {
        let path = context.doc.path().as_ref().map_or_else(
            || {
                context
                    .doc
                    .scratch_name
                    .as_deref()
                    .map(Into::into)
                    .unwrap_or_else(|| SCRATCH_BUFFER_NAME.into())
            },
            |p| p.to_string_lossy(),
        );
        format!(" {} ", path)
    };

    write(context, title.into());
}

fn render_file_base_name<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let title = {
        let rel_path = context.doc.relative_path();
        let path = rel_path
            .as_ref()
            .and_then(|p| p.file_name().map(|s| s.to_string_lossy()))
            .or_else(|| context.doc.scratch_name.as_deref().map(Into::into))
            .unwrap_or_else(|| SCRATCH_BUFFER_NAME.into());
        format!(" {} ", path)
    };

    write(context, title.into());
}

fn render_separator<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let sep = &context.editor.config().statusline.separator;
    let style = context.editor.theme.get("ui.statusline.separator");

    write(context, Span::styled(sep.to_string(), style));
}

fn render_spacer<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    write(context, " ".into());
}

fn render_version_control<'a, F>(context: &mut RenderContext<'a>, write: F)
where
    F: Fn(&mut RenderContext<'a>, Span<'a>) + Copy,
{
    let head = context
        .doc
        .version_control_head()
        .unwrap_or_default()
        .to_string();

    write(context, head.into());
}
