use crate::compositor::{Component, Context};
use arc_swap::ArcSwap;
use tui::{
    buffer::Buffer as Surface,
    text::{Span, Spans, Text},
};

use std::sync::Arc;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use helix_core::{
    syntax::{self, HighlightEvent, OverlayHighlights},
    unicode::width::{UnicodeWidthChar, UnicodeWidthStr},
    RopeSlice, Syntax,
};
use helix_view::{
    graphics::{Margin, Rect, Style},
    theme::Modifier,
    Theme,
};

fn styled_multiline_text(text: &str, style: Style) -> Text<'static> {
    let spans: Vec<_> = text
        .lines()
        .map(|line| Span::styled(line.to_string(), style))
        .map(Spans::from)
        .collect();
    Text::from(spans)
}

pub fn highlighted_code_block(
    text: &str,
    language: &str,
    theme: Option<&Theme>,
    loader: &syntax::Loader,
    // Optional overlay highlights to mix in with the syntax highlights.
    //
    // Note that `OverlayHighlights` is typically used with char indexing but the only caller
    // which passes this parameter currently passes **byte indices** instead.
    additional_highlight_spans: Option<OverlayHighlights>,
) -> Text<'static> {
    let mut spans = Vec::new();
    let mut lines = Vec::new();

    let get_theme = |key: &str| -> Style { theme.map(|t| t.get(key)).unwrap_or_default() };
    let text_style = get_theme(Markdown::TEXT_STYLE);
    let code_style = get_theme(Markdown::BLOCK_STYLE);

    let theme = match theme {
        Some(t) => t,
        None => return styled_multiline_text(text, code_style),
    };

    let ropeslice = RopeSlice::from(text);
    let Some(syntax) = loader
        .language_for_match(RopeSlice::from(language))
        .and_then(|lang| Syntax::new(ropeslice, lang, loader).ok())
    else {
        return styled_multiline_text(text, code_style);
    };

    let mut syntax_highlighter = syntax.highlighter(ropeslice, loader, ..);
    let mut syntax_highlight_stack = Vec::new();
    let mut overlay_highlight_stack = Vec::new();
    let mut overlay_highlighter = syntax::OverlayHighlighter::new(additional_highlight_spans);
    let mut pos = 0;

    while pos < ropeslice.len_bytes() as u32 {
        if pos == syntax_highlighter.next_event_offset() {
            let (event, new_highlights) = syntax_highlighter.advance();
            if event == HighlightEvent::Refresh {
                syntax_highlight_stack.clear();
            }
            syntax_highlight_stack.extend(new_highlights);
        } else if pos == overlay_highlighter.next_event_offset() as u32 {
            let (event, new_highlights) = overlay_highlighter.advance();
            if event == HighlightEvent::Refresh {
                overlay_highlight_stack.clear();
            }
            overlay_highlight_stack.extend(new_highlights)
        }

        let start = pos;
        pos = syntax_highlighter
            .next_event_offset()
            .min(overlay_highlighter.next_event_offset() as u32);
        if pos == u32::MAX {
            pos = ropeslice.len_bytes() as u32;
        }
        if pos == start {
            continue;
        }
        // The highlighter should always move forward.
        // If the highlighter malfunctions, bail on syntax highlighting and log an error.
        debug_assert!(pos > start);
        if pos < start {
            log::error!("Failed to highlight '{language}': {text:?}");
            return styled_multiline_text(text, code_style);
        }

        let style = syntax_highlight_stack
            .iter()
            .chain(overlay_highlight_stack.iter())
            .fold(text_style, |acc, highlight| {
                acc.patch(theme.highlight(*highlight))
            });

        let mut slice = &text[start as usize..pos as usize];
        // TODO: do we need to handle all unicode line endings
        // here, or is just '\n' okay?
        while let Some(end) = slice.find('\n') {
            // emit span up to newline
            let text = &slice[..end];
            let text = text.replace('\t', "    "); // replace tabs
            let span = Span::styled(text, style);
            spans.push(span);

            // truncate slice to after newline
            slice = &slice[end + 1..];

            // make a new line
            let spans = std::mem::take(&mut spans);
            lines.push(Spans::from(spans));
        }

        if !slice.is_empty() {
            let span = Span::styled(slice.replace('\t', "    "), style);
            spans.push(span);
        }
    }

    if !spans.is_empty() {
        let spans = std::mem::take(&mut spans);
        lines.push(Spans::from(spans));
    }

    Text::from(lines)
}

pub struct Markdown {
    contents: String,

    config_loader: Arc<ArcSwap<syntax::Loader>>,
}

// TODO: pre-render and self reference via Pin
// better yet, just use Tendril + subtendril for references

impl Markdown {
    const TEXT_STYLE: &'static str = "ui.text";
    const BLOCK_STYLE: &'static str = "markup.raw.inline";
    const RULE_STYLE: &'static str = "punctuation.special";
    const UNNUMBERED_LIST_STYLE: &'static str = "markup.list.unnumbered";
    const NUMBERED_LIST_STYLE: &'static str = "markup.list.numbered";
    const HEADING_STYLES: [&'static str; 6] = [
        "markup.heading.1",
        "markup.heading.2",
        "markup.heading.3",
        "markup.heading.4",
        "markup.heading.5",
        "markup.heading.6",
    ];
    const INDENT: &'static str = "  ";

    pub fn new(contents: String, config_loader: Arc<ArcSwap<syntax::Loader>>) -> Self {
        Self {
            contents,
            config_loader,
        }
    }

    /// Markdown 块起点（源 byte offset）：标题/段落/列表项/代码块/表格/引用。
    /// 用于“从光标所在块开始渲染”，不依赖渲染后的行号。
    pub fn block_starts(contents: &str) -> Vec<usize> {
        let mut options = Options::empty();
        options.insert(Options::ENABLE_STRIKETHROUGH);
        options.insert(Options::ENABLE_TABLES);
        options.insert(Options::ENABLE_TASKLISTS);
        let mut starts = vec![0];
        for (event, range) in Parser::new_ext(contents, options).into_offset_iter() {
            if matches!(
                event,
                Event::Start(Tag::Heading { .. })
                    | Event::Start(Tag::Paragraph)
                    | Event::Start(Tag::Item)
                    | Event::Start(Tag::CodeBlock(_))
                    | Event::Start(Tag::Table(_))
                    | Event::Start(Tag::BlockQuote(_))
            ) {
                starts.push(range.start);
            }
        }
        starts.sort_unstable();
        starts.dedup();
        starts
    }

    /// 找到 `offset` 之前（含）最近的块起点。
    pub fn block_start_for(contents: &str, offset: usize) -> usize {
        Self::block_starts(contents)
            .into_iter()
            .rev()
            .find(|&start| start <= offset)
            .unwrap_or(0)
    }

    pub fn parse(&self, theme: Option<&Theme>) -> tui::text::Text<'static> {
        self.parse_with_source_map(theme).0
    }

    /// 解析整篇 Markdown，并返回 `(源 byte offset, 渲染后逻辑行)` 映射。
    ///
    /// 映射按源 offset 升序；同一 offset 的多个事件只保留最早渲染行。
    /// 预览用它把光标位置换算成初始滚动行，避免从块首切片而丢掉光标前的内容。
    pub fn parse_with_source_map(
        &self,
        theme: Option<&Theme>,
    ) -> (tui::text::Text<'static>, Vec<(usize, usize)>) {
        fn push_line<'a>(
            spans: &mut Vec<Span<'a>>,
            lines: &mut Vec<Spans<'a>>,
            quote_depth: usize,
            quote_style: Style,
        ) {
            let spans = std::mem::take(spans);
            if !spans.is_empty() {
                let mut out = Vec::with_capacity(spans.len() + 1);
                if quote_depth > 0 {
                    out.push(Span::styled("│ ".repeat(quote_depth), quote_style));
                }
                out.extend(spans);
                lines.push(Spans::from(out));
            }
        }

        fn truncate_width(s: &str, width: usize) -> String {
            let mut out = String::new();
            let mut used = 0usize;
            for ch in s.chars() {
                let w = ch.width().unwrap_or(0);
                if used + w > width {
                    break;
                }
                out.push(ch);
                used += w;
            }
            out
        }

        fn pad_cell(cell: &str, width: usize, align: Alignment) -> String {
            let w = cell.width();
            if w >= width {
                return cell.to_string();
            }
            let pad = width - w;
            match align {
                Alignment::Right => format!("{}{}", " ".repeat(pad), cell),
                Alignment::Center => {
                    let left = pad / 2;
                    format!("{}{}{}", " ".repeat(left), cell, " ".repeat(pad - left))
                }
                _ => format!("{}{}", cell, " ".repeat(pad)),
            }
        }

        fn render_table<'a>(
            alignments: &[Alignment],
            rows: &[Vec<String>],
            text_style: Style,
            border_style: Style,
            header_style: Style,
        ) -> Vec<Spans<'a>> {
            let cols = alignments
                .len()
                .max(rows.iter().map(Vec::len).max().unwrap_or(0));
            if cols == 0 || rows.is_empty() {
                return Vec::new();
            }
            let cells: Vec<Vec<String>> = rows
                .iter()
                .map(|row| {
                    (0..cols)
                        .map(|i| {
                            truncate_width(row.get(i).map(String::as_str).unwrap_or("").trim(), 40)
                        })
                        .collect()
                })
                .collect();
            let mut widths = vec![0usize; cols];
            for row in &cells {
                for (i, cell) in row.iter().enumerate() {
                    widths[i] = widths[i].max(cell.width());
                }
            }
            let row_spans = |row: &[String], style: Style| -> Spans<'a> {
                let mut spans: Vec<Span<'a>> = Vec::new();
                for (i, cell) in row.iter().enumerate() {
                    if i > 0 {
                        spans.push(Span::styled(" │ ", border_style));
                    }
                    let align = alignments.get(i).copied().unwrap_or(Alignment::Left);
                    spans.push(Span::styled(pad_cell(cell, widths[i], align), style));
                }
                Spans::from(spans)
            };

            let mut out: Vec<Spans<'a>> = Vec::new();
            if let Some(header) = cells.first() {
                out.push(row_spans(header, header_style));
                let mut sep: Vec<Span<'a>> = Vec::new();
                for (i, w) in widths.iter().enumerate() {
                    if i > 0 {
                        sep.push(Span::styled("─┼─", border_style));
                    }
                    sep.push(Span::styled("─".repeat(*w), border_style));
                }
                out.push(Spans::from(sep));
            }
            for row in cells.iter().skip(1) {
                out.push(row_spans(row, text_style));
            }
            out.push(Spans::default());
            out
        }

        #[derive(Default)]
        struct TableState {
            alignments: Vec<Alignment>,
            rows: Vec<Vec<String>>,
            row: Vec<String>,
            cell: String,
        }

        let mut options = Options::empty();
        options.insert(Options::ENABLE_STRIKETHROUGH);
        options.insert(Options::ENABLE_TABLES);
        options.insert(Options::ENABLE_TASKLISTS);
        let parser = Parser::new_ext(&self.contents, options).into_offset_iter();

        // TODO: if possible, render links as terminal hyperlinks: https://gist.github.com/egmontkob/eb114294efbcd5adb1944c9f3cb5feda
        let mut tags = Vec::new();
        let mut spans = Vec::new();
        let mut lines = Vec::new();
        let mut source_lines = vec![(0usize, 0usize)];
        let mut list_stack = Vec::new();
        let mut quote_depth = 0usize;
        let mut table: Option<TableState> = None;

        let get_indent = |level: usize| {
            if level < 1 {
                String::new()
            } else {
                Self::INDENT.repeat(level - 1)
            }
        };

        let get_theme = |key: &str| -> Style { theme.map(|t| t.get(key)).unwrap_or_default() };
        let text_style = get_theme(Self::TEXT_STYLE);
        let code_style = get_theme(Self::BLOCK_STYLE);
        let numbered_list_style = get_theme(Self::NUMBERED_LIST_STYLE);
        let unnumbered_list_style = get_theme(Self::UNNUMBERED_LIST_STYLE);
        let rule_style = get_theme(Self::RULE_STYLE);
        let quote_style = get_theme("ui.text.inactive");
        let header_style = text_style.add_modifier(Modifier::BOLD);
        let heading_styles: Vec<Style> = Self::HEADING_STYLES
            .iter()
            .map(|key| get_theme(key))
            .collect();

        // Transform text in `<code>` blocks into `Event::Code`
        let mut in_code = false;
        let parser = parser.filter_map(|(event, range)| match event {
            Event::Html(tag)
                if tag.starts_with("<code") && matches!(tag.chars().nth(5), Some(' ' | '>')) =>
            {
                in_code = true;
                None
            }
            Event::Html(tag) if *tag == *"</code>" => {
                in_code = false;
                None
            }
            Event::Text(text) if in_code => Some((Event::Code(text), range)),
            _ => Some((event, range)),
        });

        for (event, range) in parser {
            if matches!(
                &event,
                Event::Start(Tag::Heading { .. })
                    | Event::Start(Tag::Paragraph)
                    | Event::Start(Tag::Item)
                    | Event::Start(Tag::CodeBlock(_))
                    | Event::Start(Tag::Table(_))
                    | Event::Start(Tag::BlockQuote(_))
                    | Event::Rule
            ) {
                source_lines.push((range.start, lines.len()));
            }
            let in_table_cell = table.is_some() && tags.iter().any(|t| matches!(t, Tag::TableCell));
            match event {
                // ── 表格 ──
                Event::Start(Tag::Table(alignments)) => {
                    table = Some(TableState {
                        alignments: alignments.clone(),
                        ..Default::default()
                    });
                    tags.push(Tag::Table(alignments));
                }
                Event::Start(Tag::TableHead) => {
                    if let Some(t) = table.as_mut() {
                        t.row.clear();
                    }
                    tags.push(Tag::TableHead);
                }
                Event::Start(Tag::TableRow) => {
                    if let Some(t) = table.as_mut() {
                        t.row.clear();
                    }
                    tags.push(Tag::TableRow);
                }
                Event::Start(Tag::TableCell) => {
                    if let Some(t) = table.as_mut() {
                        t.cell.clear();
                    }
                    tags.push(Tag::TableCell);
                }
                Event::End(TagEnd::TableCell) => {
                    tags.pop();
                    if let Some(t) = table.as_mut() {
                        t.row.push(std::mem::take(&mut t.cell));
                    }
                }
                Event::End(TagEnd::TableHead) | Event::End(TagEnd::TableRow) => {
                    tags.pop();
                    if let Some(t) = table.as_mut() {
                        if !t.row.is_empty() {
                            let row = std::mem::take(&mut t.row);
                            t.rows.push(row);
                        }
                    }
                }
                Event::End(TagEnd::Table) => {
                    tags.pop();
                    if let Some(t) = table.take() {
                        lines.extend(render_table(
                            &t.alignments,
                            &t.rows,
                            text_style,
                            rule_style,
                            header_style,
                        ));
                    }
                }
                // ── 引用块 ──
                Event::Start(Tag::BlockQuote(kind)) => {
                    quote_depth += 1;
                    tags.push(Tag::BlockQuote(kind));
                }
                Event::End(TagEnd::BlockQuote(_)) => {
                    tags.pop();
                    quote_depth = quote_depth.saturating_sub(1);
                    if quote_depth == 0 {
                        lines.push(Spans::default());
                    }
                }
                // ── 任务列表 ──
                Event::TaskListMarker(checked) => {
                    spans.push(Span::styled(
                        if checked { "[x] " } else { "[ ] " },
                        unnumbered_list_style,
                    ));
                }
                // ── 列表 ──
                Event::Start(Tag::List(list)) => {
                    if !list_stack.is_empty() {
                        push_line(&mut spans, &mut lines, quote_depth, quote_style);
                    }
                    list_stack.push(list);
                }
                Event::End(TagEnd::List(_)) => {
                    list_stack.pop();
                    if list_stack.is_empty() {
                        lines.push(Spans::default());
                    }
                }
                Event::Start(Tag::Item) => {
                    if list_stack.is_empty() {
                        log::warn!("markdown parsing error, list item without list");
                    }

                    tags.push(Tag::Item);

                    let (bullet, bullet_style) = list_stack
                        .last()
                        .unwrap_or(&None)
                        .map_or((String::from("• "), unnumbered_list_style), |number| {
                            (format!("{}. ", number), numbered_list_style)
                        });

                    if let Some(v) = list_stack.last_mut().unwrap_or(&mut None).as_mut() {
                        *v += 1;
                    }

                    let prefix = get_indent(list_stack.len()) + bullet.as_str();
                    spans.push(Span::styled(prefix, bullet_style));
                }
                Event::Start(tag) => {
                    tags.push(tag);
                    if spans.is_empty() && !list_stack.is_empty() {
                        spans.push(Span::from(get_indent(list_stack.len())));
                    }
                }
                Event::End(tag) => {
                    tags.pop();
                    match tag {
                        TagEnd::Heading(_)
                        | TagEnd::Paragraph
                        | TagEnd::CodeBlock
                        | TagEnd::Item => {
                            push_line(&mut spans, &mut lines, quote_depth, quote_style);
                        }
                        _ => (),
                    }

                    match tag {
                        TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::CodeBlock => {
                            lines.push(Spans::default());
                        }
                        _ => (),
                    }
                }
                Event::Text(text) => {
                    if in_table_cell {
                        if let Some(t) = table.as_mut() {
                            t.cell.push_str(&text);
                        }
                    } else if let Some(Tag::CodeBlock(kind)) = tags.last() {
                        let language = match kind {
                            CodeBlockKind::Fenced(language) => language,
                            CodeBlockKind::Indented => "",
                        };
                        let tui_text = highlighted_code_block(
                            &text,
                            language,
                            theme,
                            &self.config_loader.load(),
                            None,
                        );
                        lines.extend(tui_text.lines);
                    } else {
                        let style = match tags.last() {
                            Some(Tag::Heading { level, .. }) => match level {
                                HeadingLevel::H1 => heading_styles[0],
                                HeadingLevel::H2 => heading_styles[1],
                                HeadingLevel::H3 => heading_styles[2],
                                HeadingLevel::H4 => heading_styles[3],
                                HeadingLevel::H5 => heading_styles[4],
                                HeadingLevel::H6 => heading_styles[5],
                            },
                            Some(Tag::Emphasis) => text_style.add_modifier(Modifier::ITALIC),
                            Some(Tag::Strong) => text_style.add_modifier(Modifier::BOLD),
                            Some(Tag::Strikethrough) => {
                                text_style.add_modifier(Modifier::CROSSED_OUT)
                            }
                            _ => text_style,
                        };
                        spans.push(Span::styled(text.to_string(), style));
                    }
                }
                Event::Code(text) | Event::Html(text) => {
                    if in_table_cell {
                        if let Some(t) = table.as_mut() {
                            t.cell.push_str(&text);
                        }
                    } else {
                        spans.push(Span::styled(text.to_string(), code_style));
                    }
                }
                Event::SoftBreak | Event::HardBreak => {
                    if in_table_cell {
                        if let Some(t) = table.as_mut() {
                            t.cell.push(' ');
                        }
                    } else {
                        push_line(&mut spans, &mut lines, quote_depth, quote_style);
                        if !list_stack.is_empty() {
                            spans.push(Span::from(get_indent(list_stack.len())));
                        }
                    }
                }
                Event::Rule => {
                    let mut line: Vec<Span> = Vec::new();
                    if quote_depth > 0 {
                        line.push(Span::styled("│ ".repeat(quote_depth), quote_style));
                    }
                    line.push(Span::styled("───", rule_style));
                    lines.push(Spans::from(line));
                    lines.push(Spans::default());
                }
                _ => {
                    log::warn!("unhandled markdown event {:?}", event);
                }
            }
        }

        push_line(&mut spans, &mut lines, quote_depth, quote_style);

        // if last line is empty, remove it
        if let Some(line) = lines.last() {
            if line.0.is_empty() {
                lines.pop();
            }
        }

        source_lines.sort_unstable_by_key(|&(source, line)| (source, line));
        source_lines.dedup_by_key(|(source, _)| *source);
        (Text::from(lines), source_lines)
    }
}

impl Component for Markdown {
    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        use tui::widgets::{Paragraph, Widget, Wrap};

        let text = self.parse(Some(&cx.editor.theme));

        let par = Paragraph::new(&text)
            .wrap(Wrap { trim: false })
            .scroll((cx.scroll.unwrap_or_default() as u16, 0));

        let margin = Margin::all(1);
        par.render(area.inner(margin), surface);
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        let padding = 2;
        let contents = self.parse(None);

        // TODO: account for tab width
        let max_text_width = (viewport.0.saturating_sub(padding)).min(120);
        let (width, height) = crate::ui::text::required_size(&contents, max_text_width);

        Some((width + padding, height + padding))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_core::syntax::Loader;

    fn render(md: &str) -> Vec<String> {
        let loader = Arc::new(ArcSwap::from_pointee(
            Loader::new(helix_core::config::default_lang_config()).unwrap(),
        ));
        let markdown = Markdown::new(md.to_string(), loader);
        markdown
            .parse(None)
            .lines
            .iter()
            .map(|line| {
                line.0
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn renders_pipe_table_with_header_separator_and_cells() {
        let lines = render("| Name | Value |\n|---|---|\n| a | 1 |\n| bb | 22 |\n");
        let text = lines.join("\n");
        assert!(text.contains("Name"), "{text}");
        assert!(text.contains("Value"), "{text}");
        assert!(text.contains("│"), "应画列分隔线: {text}");
        assert!(text.contains("─┼─"), "应画表头分隔线: {text}");
        assert!(text.contains("bb"), "{text}");
        assert!(text.contains("22"), "{text}");
    }

    #[test]
    fn renders_task_list_markers() {
        let lines = render("- [x] done\n- [ ] todo\n");
        let text = lines.join("\n");
        assert!(text.contains("[x] done"), "{text}");
        assert!(text.contains("[ ] todo"), "{text}");
    }

    #[test]
    fn renders_blockquote_prefix() {
        let lines = render("> quoted line\n");
        let text = lines.join("\n");
        assert!(text.lines().any(|l| l.starts_with("│ ")), "{text}");
        assert!(text.contains("quoted line"), "{text}");
    }

    #[test]
    fn source_map_points_each_block_at_its_rendered_line() {
        let loader = Arc::new(ArcSwap::from_pointee(
            Loader::new(helix_core::config::default_lang_config()).unwrap(),
        ));
        let md = "# Top\n\nfirst paragraph\n\n## Target\n\nTARGET-BODY\n";
        let (text, map) = Markdown::new(md.to_string(), loader).parse_with_source_map(None);
        let line_for = |offset: usize| {
            map.iter()
                .rev()
                .find(|(source, _)| *source <= offset)
                .map(|(_, line)| *line)
                .unwrap()
        };
        let rendered = |line: usize| {
            text.lines[line]
                .0
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        };

        let heading = line_for(md.find("## Target").unwrap());
        assert_eq!(rendered(heading), "Target");
        let body = line_for(md.find("TARGET-BODY").unwrap());
        assert_eq!(rendered(body), "TARGET-BODY");
        assert!(body > heading, "正文行应在标题之后");
    }
}

#[cfg(test)]
mod block_tests {
    use super::Markdown;

    #[test]
    fn block_starts_cover_headings_paragraphs_and_code() {
        let md = "# A\n\npara\n\n```rust\nfn x() {}\n```\n\n## B\n";
        let starts = Markdown::block_starts(md);
        assert!(starts.contains(&0));
        assert!(starts.contains(&md.find("para").unwrap()));
        assert!(starts.contains(&md.find("```rust").unwrap()));
        assert!(starts.contains(&md.find("## B").unwrap()));
        assert!(
            starts.windows(2).all(|w| w[0] <= w[1]),
            "starts must be sorted"
        );
    }

    #[test]
    fn block_start_for_offset_picks_enclosing_block() {
        let md = "# A\n\nfirst paragraph\n\n## B\n\nsecond paragraph\n";
        let target = md.find("second").unwrap();
        assert_eq!(
            Markdown::block_start_for(md, target),
            md.find("second").unwrap()
        );
        let inside = md.find("first").unwrap() + 2;
        assert_eq!(
            Markdown::block_start_for(md, inside),
            md.find("first").unwrap()
        );
    }
}
