//! 组件树布局引擎：把 keyed `UiNode` 树渲染成样式化行（StyledLine），并由同一棵
//! 树派生命中矩形。样式名不在此解析（只透传 scope 字符串），由调用方经 theme.get 映射。

use helix_js::{StyledLine, TextSpan};
use helix_protocol::{UiNode, UiNodeKind};
use helix_view::graphics::{Color, Rect};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// 弹性权重（节点通用 layout 属性）。
fn flex_of(node: &UiNode) -> Option<u16> {
    node.layout.flex
}

fn node_spans(node: &UiNode) -> Vec<TextSpan> {
    match &node.kind {
        UiNodeKind::Text { text, style } => vec![TextSpan {
            text: text.clone(),
            style: style.clone(),
        }],
        UiNodeKind::RichText { spans } => spans
            .iter()
            .map(|span| TextSpan {
                text: span.text.clone(),
                style: span.style.clone(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BorderSpec {
    None,
    Plain,
    Round,
    Double,
    Thick,
}

impl BorderSpec {
    fn parse(border: Option<&str>) -> Self {
        match border {
            Some("none") => Self::None,
            Some("round") => Self::Round,
            Some("double") => Self::Double,
            Some("thick") => Self::Thick,
            _ => Self::Plain,
        }
    }

    fn pad(self) -> u16 {
        if self == Self::None {
            0
        } else {
            2
        }
    }

    fn chars(self) -> (char, char, char, char, char, char) {
        match self {
            Self::None => (' ', ' ', ' ', ' ', ' ', ' '),
            Self::Plain => ('┌', '┐', '└', '┘', '─', '│'),
            Self::Round => ('╭', '╮', '╰', '╯', '─', '│'),
            Self::Double => ('╔', '╗', '╚', '╝', '═', '║'),
            Self::Thick => ('┏', '┓', '┗', '┛', '━', '┃'),
        }
    }
}

/// 组件树 → 样式化行：
/// - text/rich_text → 单行（width 截断，wrap 按显示宽度换行）
/// - col → 子节点自上而下堆叠（gap 空行；flex 按权重分配剩余高度）
/// - row → 子节点按行拼接（gap 列间距；flex 按权重分配剩余宽度）
/// - scroll → 按 col 布局后取窗口（offset 缺省 = 保留最后 height 行）
/// - box → 边框/标题/底色 + 内部 col 布局
pub fn layout(node: &UiNode, viewport: (u16, u16)) -> Vec<StyledLine> {
    match &node.kind {
        UiNodeKind::Box {
            border,
            title,
            style,
            width,
            height,
        } => layout_box(node, border, title, style, *width, *height, viewport),
        UiNodeKind::Text { .. } | UiNodeKind::RichText { .. } => {
            let spans = node_spans(node);
            let width = node.layout.width;
            let wrap = node.layout.wrap;
            let limit = width.unwrap_or(viewport.0).min(viewport.0) as usize;
            let total_width: usize = spans.iter().map(|s| s.text.as_str().width()).sum();
            if wrap && total_width > limit && limit > 0 {
                let mut lines: Vec<Vec<TextSpan>> = Vec::new();
                let mut cur: Vec<TextSpan> = Vec::new();
                let mut cur_w = 0usize;
                for span in &spans {
                    for grapheme in span.text.graphemes(true) {
                        let gw = grapheme.width();
                        if cur_w > 0 && cur_w + gw > limit {
                            lines.push(std::mem::take(&mut cur));
                            cur_w = 0;
                        }
                        push_styled_text(&mut cur, grapheme, &span.style);
                        cur_w += gw;
                    }
                }
                if !cur.is_empty() {
                    lines.push(cur);
                }
                lines
                    .into_iter()
                    .map(|spans| StyledLine {
                        spans,
                        base_style: None,
                    })
                    .collect()
            } else {
                let mut taken = 0usize;
                let mut out_spans = Vec::new();
                let mut stopped = false;
                'outer: for span in &spans {
                    let mut text = String::new();
                    for grapheme in span.text.graphemes(true) {
                        let gw = grapheme.width();
                        if taken + gw > limit {
                            stopped = true;
                            break;
                        }
                        text.push_str(grapheme);
                        taken += gw;
                    }
                    if !text.is_empty() {
                        out_spans.push(TextSpan {
                            text,
                            style: span.style.clone(),
                        });
                    }
                    if stopped {
                        break 'outer;
                    }
                }
                if width.is_some() && taken < limit {
                    out_spans.push(TextSpan {
                        text: " ".repeat(limit - taken),
                        style: None,
                    });
                }
                vec![StyledLine {
                    spans: out_spans,
                    base_style: None,
                }]
            }
        }
        UiNodeKind::Col { gap } => layout_col(&node.children, *gap, viewport),
        UiNodeKind::Row { gap } => layout_row(&node.children, *gap, viewport),
        UiNodeKind::Button {
            label,
            disabled,
            style,
        } => {
            let label = if *disabled {
                format!("{label} (disabled)")
            } else {
                label.clone()
            };
            let width = node.layout.width;
            let limit = width.unwrap_or(u16::MAX).min(viewport.0.saturating_sub(2)) as usize;
            let mut spans = vec![TextSpan {
                text: "[ ".into(),
                style: style.clone(),
            }];
            let taken = label.chars().count().min(limit);
            if taken > 0 {
                let t: String = label.chars().take(limit).collect();
                spans.push(TextSpan {
                    text: t,
                    style: style.clone(),
                });
            }
            spans.push(TextSpan {
                text: " ]".into(),
                style: style.clone(),
            });
            vec![StyledLine {
                spans,
                base_style: style.clone(),
            }]
        }
        UiNodeKind::Input {
            value,
            cursor,
            style,
            ..
        } => {
            let width = node.layout.width;
            let multiline = node.layout.multiline;
            let limit = width.unwrap_or(u16::MAX).min(viewport.0) as usize;
            if multiline {
                let mut lines: Vec<String> = value.split('\n').map(str::to_string).collect();
                let mut remaining = (*cursor).min(value.chars().count());
                for line in lines.iter_mut() {
                    let llen = line.chars().count();
                    if remaining <= llen {
                        let mut chars: Vec<char> = line.chars().collect();
                        chars.insert(remaining, '|');
                        *line = chars.into_iter().collect();
                        break;
                    }
                    remaining = remaining.saturating_sub(llen + 1);
                }
                lines
                    .into_iter()
                    .map(|l| {
                        let text: String = l.chars().take(limit).collect();
                        match style {
                            Some(style) => StyledLine::styled(text, style.clone()),
                            None => StyledLine::plain(text),
                        }
                    })
                    .collect()
            } else {
                let mut chars: Vec<char> = value.chars().collect();
                let c = (*cursor).min(chars.len());
                chars.insert(c, '|');
                let text: String = chars.into_iter().take(limit).collect();
                vec![match style {
                    Some(style) => StyledLine::styled(text, style.clone()),
                    None => StyledLine::plain(text),
                }]
            }
        }
        UiNodeKind::Scroll { height, offset } => {
            let h = (*height).min(viewport.1) as usize;
            if h == 0 {
                return Vec::new();
            }
            match offset {
                None => {
                    let col = layout_col(&node.children, 0, (viewport.0, u16::MAX));
                    let skip = col.len().saturating_sub(h);
                    col.into_iter().skip(skip).collect()
                }
                Some(off) => {
                    let off = *off as usize;
                    if node.children.iter().all(is_single_line) {
                        let mut out = Vec::new();
                        for child in node.children.iter().skip(off).take(h) {
                            out.extend(layout(child, viewport));
                        }
                        return out;
                    }
                    let mut out = Vec::new();
                    let mut produced = 0usize;
                    'outer: for child in &node.children {
                        for line in layout(child, (viewport.0, u16::MAX)) {
                            if produced < off {
                                produced += 1;
                                continue;
                            }
                            out.push(line);
                            if out.len() >= h {
                                break 'outer;
                            }
                        }
                    }
                    out
                }
            }
        }
    }
}

fn layout_col(children: &[UiNode], gap: u16, viewport: (u16, u16)) -> Vec<StyledLine> {
    let total_flex: u32 = children.iter().filter_map(flex_of).map(|f| f as u32).sum();
    if total_flex == 0 {
        let mut out = Vec::new();
        for child in children {
            if out.len() >= viewport.1 as usize {
                break;
            }
            if !out.is_empty() && gap > 0 && out.len() < viewport.1 as usize {
                out.push(StyledLine::plain(""));
            }
            for line in layout(child, viewport) {
                if out.len() >= viewport.1 as usize {
                    break;
                }
                out.push(line);
            }
        }
        out
    } else {
        let mut parts: Vec<Vec<StyledLine>> = Vec::with_capacity(children.len());
        let mut fixed_h = 0usize;
        for child in children {
            match flex_of(child) {
                None => {
                    let lines = layout(child, viewport);
                    fixed_h += lines.len();
                    parts.push(lines);
                }
                Some(_) => parts.push(Vec::new()),
            }
        }
        let gaps = children.len().saturating_sub(1) * gap as usize;
        // Scroll lays children out with a huge sentinel height; flex sizing
        // must not expand that into tens of thousands of blank lines.
        const MAX_FLEX_EXTENT: usize = 4096;
        let remaining = (viewport.1 as usize)
            .saturating_sub(fixed_h)
            .saturating_sub(gaps)
            .min(MAX_FLEX_EXTENT);
        let mut alloc: Vec<usize> = Vec::with_capacity(children.len());
        let mut acc = 0usize;
        for child in children {
            match flex_of(child) {
                Some(f) => {
                    let lo = acc * remaining / total_flex as usize;
                    acc += f as usize;
                    let hi = acc * remaining / total_flex as usize;
                    alloc.push(hi - lo);
                }
                None => alloc.push(0),
            }
        }
        for (i, child) in children.iter().enumerate() {
            if flex_of(child).is_some() {
                let mut lines = layout(child, (viewport.0, alloc[i] as u16));
                while lines.len() < alloc[i] {
                    lines.push(StyledLine::plain(""));
                }
                lines.truncate(alloc[i]);
                parts[i] = lines;
            }
        }
        let mut out = Vec::new();
        for (i, part) in parts.into_iter().enumerate() {
            if out.len() >= viewport.1 as usize {
                break;
            }
            if !out.is_empty() && i > 0 && gap > 0 && out.len() < viewport.1 as usize {
                out.push(StyledLine::plain(""));
            }
            for line in part {
                if out.len() >= viewport.1 as usize {
                    break;
                }
                out.push(line);
            }
        }
        out
    }
}

fn layout_row(children: &[UiNode], gap: u16, viewport: (u16, u16)) -> Vec<StyledLine> {
    let total_flex: u32 = children.iter().filter_map(flex_of).map(|f| f as u32).sum();
    let parts: Vec<Vec<StyledLine>> = if total_flex == 0 {
        children.iter().map(|c| layout(c, viewport)).collect()
    } else {
        let mut parts: Vec<Vec<StyledLine>> = Vec::with_capacity(children.len());
        let mut fixed_w = 0usize;
        for child in children {
            match flex_of(child) {
                None => {
                    let lines = layout(child, viewport);
                    fixed_w += lines.iter().map(|l| l.width()).max().unwrap_or(0);
                    parts.push(lines);
                }
                Some(_) => parts.push(Vec::new()),
            }
        }
        let gaps = children.len().saturating_sub(1) * gap as usize;
        let remaining = (viewport.0 as usize)
            .saturating_sub(fixed_w)
            .saturating_sub(gaps);
        let mut alloc: Vec<usize> = Vec::with_capacity(children.len());
        let mut acc = 0usize;
        for child in children {
            match flex_of(child) {
                Some(f) => {
                    let lo = acc * remaining / total_flex as usize;
                    acc += f as usize;
                    let hi = acc * remaining / total_flex as usize;
                    alloc.push(hi - lo);
                }
                None => alloc.push(0),
            }
        }
        for (i, child) in children.iter().enumerate() {
            if flex_of(child).is_some() {
                let mut lines = layout(child, (alloc[i] as u16, viewport.1));
                for line in &mut lines {
                    let pad = alloc[i].saturating_sub(line.width());
                    if pad > 0 {
                        line.spans.push(TextSpan {
                            text: " ".repeat(pad),
                            style: None,
                        });
                    }
                }
                parts[i] = lines;
            }
        }
        parts
    };
    let rows = parts.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = Vec::with_capacity(rows);
    for i in 0..rows {
        let mut spans: Vec<TextSpan> = Vec::new();
        let mut width_used = 0usize;
        for (ci, part) in parts.iter().enumerate() {
            if width_used >= viewport.0 as usize {
                break;
            }
            if ci > 0 {
                let gap = (gap as usize).min(viewport.0 as usize - width_used);
                if gap > 0 {
                    spans.push(TextSpan {
                        text: " ".repeat(gap),
                        style: None,
                    });
                }
                width_used += gap;
            }
            if let Some(line) = part.get(i) {
                let mut rem = viewport.0 as usize - width_used;
                for span in &line.spans {
                    if rem == 0 {
                        break;
                    }
                    let t = truncate_to_width(&span.text, rem);
                    if t.is_empty() {
                        break;
                    }
                    let tw = t.as_str().width();
                    rem = rem.saturating_sub(tw);
                    width_used += tw;
                    spans.push(TextSpan {
                        text: t,
                        style: span.style.clone(),
                    });
                }
            }
        }
        out.push(StyledLine {
            spans,
            base_style: None,
        });
    }
    out
}

/// 子节点是否确定只渲染 1 行（单行列表的 scroll 快路径用）。
fn is_single_line(node: &UiNode) -> bool {
    match &node.kind {
        UiNodeKind::Text { .. } | UiNodeKind::RichText { .. } => !node.layout.wrap,
        UiNodeKind::Button { .. } => true,
        UiNodeKind::Input { .. } => !node.layout.multiline,
        UiNodeKind::Box { .. } => false,
        UiNodeKind::Row { gap: _ } => {
            !node.children.is_empty() && node.children.iter().all(is_single_line)
        }
        UiNodeKind::Col { .. } | UiNodeKind::Scroll { .. } => false,
    }
}

#[derive(Clone, PartialEq, Eq)]
enum BoxCell {
    Blank,
    Ch(char, Option<String>),
    Shadow,
}

/// 在盒网格上写一个窄字符；落到宽字符右半格时把左邻宽字符清成空格。
fn box_put_cell(
    grid: &mut [Vec<BoxCell>],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    ch: char,
    style: &Option<String>,
) {
    if y >= h || x >= w {
        return;
    }
    if grid[y][x] == BoxCell::Shadow && x > 0 {
        grid[y][x - 1] = BoxCell::Ch(' ', style.clone());
    }
    grid[y][x] = BoxCell::Ch(ch, style.clone());
}

fn box_put_grapheme(
    grid: &mut [Vec<BoxCell>],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    g: &str,
    style: &Option<String>,
) -> usize {
    let gw = g.width();
    if gw == 0 || y >= h || x >= w || (gw == 2 && x + 1 >= w) {
        return 0;
    }
    if gw == 2 {
        if grid[y][x] == BoxCell::Shadow && x > 0 {
            grid[y][x - 1] = BoxCell::Ch(' ', style.clone());
        }
        if grid[y][x + 1] == BoxCell::Shadow && x + 1 > 0 {
            grid[y][x] = BoxCell::Ch(' ', style.clone());
        }
    } else if grid[y][x] == BoxCell::Shadow && x > 0 {
        grid[y][x - 1] = BoxCell::Ch(' ', style.clone());
    }
    let Some(ch) = g.chars().next() else {
        return 0;
    };
    grid[y][x] = BoxCell::Ch(ch, style.clone());
    if gw == 2 {
        grid[y][x + 1] = BoxCell::Shadow;
    }
    gw
}

fn box_row_to_line(row: &[BoxCell]) -> StyledLine {
    let mut end = row.len();
    while end > 0 && row[end - 1] == BoxCell::Blank {
        end -= 1;
    }
    let mut spans: Vec<TextSpan> = Vec::new();
    for cell in &row[..end] {
        let (ch, style) = match cell {
            BoxCell::Shadow => continue,
            BoxCell::Blank => (' ', None),
            BoxCell::Ch(ch, style) => (*ch, style.clone()),
        };
        match spans.last_mut() {
            Some(last) if last.style == style => last.text.push(ch),
            _ => spans.push(TextSpan {
                text: ch.to_string(),
                style,
            }),
        }
    }
    StyledLine {
        spans,
        base_style: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_box(
    node: &UiNode,
    border: &Option<String>,
    title: &[helix_protocol::UiTextSpan],
    style: &Option<String>,
    width: Option<u16>,
    height: Option<u16>,
    viewport: (u16, u16),
) -> Vec<StyledLine> {
    let spec = BorderSpec::parse(border.as_deref());
    let pad = spec.pad();
    let outer_w = width
        .or(node.layout.width)
        .unwrap_or(viewport.0)
        .min(viewport.0);
    let inner_w = outer_w.saturating_sub(pad);
    let inner_h = height.map(|h| h.saturating_sub(pad)).unwrap_or(viewport.1);
    let inner = layout_col(&node.children, 0, (inner_w, inner_h));
    let outer_h = height
        .unwrap_or((inner.len() as u16).saturating_add(pad))
        .min(viewport.1);
    if outer_w == 0 || outer_h == 0 {
        return Vec::new();
    }
    let w = outer_w as usize;
    let h = outer_h as usize;
    let mut grid = vec![vec![BoxCell::Blank; w]; h];
    // 底色填充（有边框时铺内部，无边框时铺整块），边框最后画不被覆盖。
    if let Some(fill_style) = style {
        let (fx0, fy0, fx1, fy1) = if spec == BorderSpec::None {
            (0, 0, w, h)
        } else {
            (1.min(w), 1.min(h), w.saturating_sub(1), h.saturating_sub(1))
        };
        for row in grid.iter_mut().skip(fy0).take(fy1.saturating_sub(fy0)) {
            for cell in row.iter_mut().skip(fx0).take(fx1.saturating_sub(fx0)) {
                *cell = BoxCell::Ch(' ', Some(fill_style.clone()));
            }
        }
    }
    if spec != BorderSpec::None {
        let (tl, tr, bl, br, hor, ver) = spec.chars();
        if h == 1 {
            for col in 0..w {
                box_put_cell(&mut grid, w, h, col, 0, hor, style);
            }
        } else if w == 1 {
            for row in 0..h {
                box_put_cell(&mut grid, w, h, 0, row, ver, style);
            }
        } else {
            box_put_cell(&mut grid, w, h, 0, 0, tl, style);
            box_put_cell(&mut grid, w, h, w - 1, 0, tr, style);
            box_put_cell(&mut grid, w, h, 0, h - 1, bl, style);
            box_put_cell(&mut grid, w, h, w - 1, h - 1, br, style);
            for col in 1..w - 1 {
                box_put_cell(&mut grid, w, h, col, 0, hor, style);
                if h > 2 {
                    box_put_cell(&mut grid, w, h, col, h - 1, hor, style);
                }
            }
            for row in 1..h - 1 {
                box_put_cell(&mut grid, w, h, 0, row, ver, style);
                box_put_cell(&mut grid, w, h, w - 1, row, ver, style);
            }
            if !title.is_empty() {
                let right = w - 1;
                let mut cx = 2usize;
                if cx < right {
                    box_put_cell(&mut grid, w, h, 1, 0, ' ', style);
                }
                'outer: for span in title {
                    let own = span.style.clone().or_else(|| style.clone());
                    for g in span.text.graphemes(true) {
                        let gw = g.width();
                        if gw == 0 {
                            continue;
                        }
                        if cx + gw >= right {
                            break 'outer;
                        }
                        if box_put_grapheme(&mut grid, w, h, cx, 0, g, &own) == 0 {
                            break 'outer;
                        }
                        cx += gw;
                    }
                }
                if cx < right {
                    box_put_cell(&mut grid, w, h, cx, 0, ' ', style);
                }
            }
        }
    }
    let (px, py) = ((pad / 2) as usize, (pad / 2) as usize);
    for (i, line) in inner.iter().enumerate() {
        let row = py + i;
        if row >= h {
            break;
        }
        let mut cx = px;
        for span in &line.spans {
            for g in span.text.graphemes(true) {
                let gw = g.width();
                if gw == 0 {
                    continue;
                }
                if box_put_grapheme(&mut grid, w, h, cx, row, g, &span.style) == 0 {
                    break;
                }
                cx += gw;
            }
        }
    }
    let mut lines: Vec<StyledLine> = grid.iter().map(|row| box_row_to_line(row)).collect();
    if let Some(scope) = style {
        for line in &mut lines {
            line.base_style = Some(scope.clone());
        }
    }
    lines
}

use helix_view::graphics::Style;

// ── 脏格增量渲染（方案乙③）──

/// 插件面板/弹窗渲染器：全量渲染（每帧清区域 + 写全部行）。
/// 不做跨帧 diff——终端外部清空 surface（切 tab、OS 重绘、resize）时 diff 状态失效
/// 会导致内容不重画/错位；面板区域小，全量成本可忽略，termina 后端自带终端级 diff。
#[derive(Default)]
pub struct DiffRenderer;

impl DiffRenderer {
    /// 全量渲染 lines 到 surface（area 左上角起）：先清空区域，再写全部行。
    ///
    /// 样式全量解析：scope 样式缺 fg → 回退 ui.text（bg-only 样式/无样式行文字可读），
    /// 缺 bg → 优先用行基样式（如 Box 的 `ui.popup`）的 bg，再回退 ui.background。写格前先 reset，
    /// 清掉残留颜色——否则 Cell::set_style 只覆盖 Some 字段，被取消选中的行会
    /// 永远留着旧高亮背景（残影），且 fg=Reset 的文字在暗背景下不可见。
    pub fn render(
        &mut self,
        lines: &[StyledLine],
        area: helix_view::graphics::Rect,
        surface: &mut tui::buffer::Buffer,
        theme: &helix_view::Theme,
    ) {
        let default_fg = theme.get("ui.text").fg;
        let default_bg = theme.get("ui.background").bg;
        let resolve = |mut style: Style, fallback_bg: Option<Color>| -> Style {
            if style.fg.is_none() {
                style.fg = default_fg;
            }
            if style.bg.is_none() {
                style.bg = fallback_bg.or(default_bg);
            }
            style
        };
        let width = area.width as usize;
        let max_rows = area.height as usize;
        let blank = resolve(Style::default(), None);
        // 全量：先清区域（背景），再写内容——无跨帧状态，外部清空 surface 后必然完整重画
        for y in 0..max_rows {
            // 区域左边界若落在 buffer 里宽字符的第二格上，先清掉第一格：
            // 否则 diff 会把它当成影子格跳过，新写的边框进不了终端。
            surface.unshadow_left(area.x, area.y + y as u16);
            for x in 0..width {
                let cell = &mut surface[(area.x + x as u16, area.y + y as u16)];
                cell.reset();
                cell.set_symbol(" ");
                cell.set_style(blank);
            }
        }
        for (y, line) in lines.iter().take(max_rows).enumerate() {
            let line_bg = line
                .base_style
                .as_ref()
                .and_then(|scope| theme.try_get(scope))
                .and_then(|style| style.bg);
            let mut x = 0usize;
            for span in &line.spans {
                let style = resolve(
                    span.style
                        .as_ref()
                        .map(|s| theme.get(s))
                        .unwrap_or_default(),
                    line_bg,
                );
                // 按 grapheme 的显示列宽写格:宽字符(CJK/全角/emoji)占 width 列并重置后续格——
                // 旧实现逐字符 x+=1,宽字符只占 1 格,含宽字符的行右侧边框/后续列全部错位。
                for g in span.text.graphemes(true) {
                    let gw = g.width();
                    if gw == 0 {
                        continue;
                    }
                    if x + gw > width {
                        break;
                    }
                    surface.set_grapheme(area.x + x as u16, area.y + y as u16, g, gw, style);
                    x += gw;
                }
                if x >= width {
                    break;
                }
            }
        }
    }
}

/// 透明渲染器：只写有显式 style 的 span，**不清空 area**。
///
/// 用于“浮层只覆盖底部一块、其余仍是编辑器”的场景（命令行浮层）。
/// 没有 style 的 span 视为透明：只推进 x，不写格子。
pub struct TransparentRenderer;

impl TransparentRenderer {
    pub fn render(
        &mut self,
        lines: &[StyledLine],
        area: helix_view::graphics::Rect,
        surface: &mut tui::buffer::Buffer,
        theme: &helix_view::Theme,
    ) {
        let default_fg = theme.get("ui.text").fg;
        let default_bg = theme.get("ui.background").bg;
        let resolve = |mut style: Style, fallback_bg: Option<Color>| -> Style {
            if style.fg.is_none() {
                style.fg = default_fg;
            }
            if style.bg.is_none() {
                style.bg = fallback_bg.or(default_bg);
            }
            style
        };
        let width = area.width as usize;
        let max_rows = area.height as usize;
        for (y, line) in lines.iter().take(max_rows).enumerate() {
            let line_base = line
                .base_style
                .as_ref()
                .and_then(|scope| theme.try_get(scope));
            let line_bg = line_base.and_then(|style| style.bg);
            let mut x = 0usize;
            for span in &line.spans {
                let raw = match span.style.as_ref() {
                    Some(scope) => theme.get(scope),
                    None if line_base.is_some() => {
                        theme.get(line.base_style.as_deref().unwrap_or_default())
                    }
                    None => {
                        x += span.text.width();
                        continue;
                    }
                };
                let style = resolve(raw, line_bg);
                for g in span.text.graphemes(true) {
                    let gw = g.width();
                    if gw == 0 {
                        continue;
                    }
                    if x + gw > width {
                        break;
                    }
                    surface.set_grapheme(area.x + x as u16, area.y + y as u16, g, gw, style);
                    x += gw;
                }
                if x >= width {
                    break;
                }
            }
        }
    }
}

fn spans_width(spans: &[TextSpan]) -> u16 {
    spans
        .iter()
        .map(|s| s.text.as_str().width() as u16)
        .fold(0u16, |acc, w| acc.saturating_add(w))
}

fn push_styled_text(spans: &mut Vec<TextSpan>, text: &str, style: &Option<String>) {
    if let Some(last) = spans.last_mut() {
        if &last.style == style {
            last.text.push_str(text);
            return;
        }
    }
    spans.push(TextSpan {
        text: text.to_string(),
        style: style.clone(),
    });
}

fn truncate_to_width(text: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut width = 0usize;
    for grapheme in text.graphemes(true) {
        let gw = grapheme.width();
        if width + gw > max_width {
            break;
        }
        out.push_str(grapheme);
        width += gw;
    }
    out
}

fn node_id(node: &UiNode) -> Option<&str> {
    match &node.kind {
        UiNodeKind::Text { .. }
        | UiNodeKind::RichText { .. }
        | UiNodeKind::Button { .. }
        | UiNodeKind::Input { .. } => Some(&node.key),
        _ => None,
    }
}

/// 一个节点的**可视尺寸**（用于鼠标命中；与 `layout` 的常规路径一致）。
fn measure(node: &UiNode, viewport: (u16, u16)) -> (u16, u16) {
    match &node.kind {
        UiNodeKind::Text { .. } | UiNodeKind::RichText { .. } => {
            let spans = node_spans(node);
            let width = node.layout.width;
            let wrap = node.layout.wrap;
            let limit = width.unwrap_or(viewport.0).min(viewport.0);
            let total = spans_width(&spans);
            let w = if width.is_some() {
                limit
            } else {
                total.min(limit)
            };
            let h = if wrap && limit > 0 && total > limit {
                total.div_ceil(limit).max(1)
            } else {
                1
            };
            (w, h)
        }
        UiNodeKind::Button {
            label, disabled, ..
        } => {
            let label = if *disabled {
                format!("{label} (disabled)")
            } else {
                label.clone()
            };
            let width = node.layout.width;
            let limit = width.unwrap_or(u16::MAX).min(viewport.0.saturating_sub(2)) as usize;
            let used = (label.chars().count() as usize).min(limit);
            let total = (2usize + used + 2).min(viewport.0 as usize) as u16;
            (total, 1)
        }
        UiNodeKind::Input { value, cursor, .. } => {
            let width = node.layout.width;
            let multiline = node.layout.multiline;
            let limit = width.unwrap_or(u16::MAX).min(viewport.0) as usize;
            if multiline {
                let lines: Vec<&str> = value.split('\n').collect();
                let mut remaining = (*cursor).min(value.chars().count());
                let mut w = 0usize;
                for line in &lines {
                    let llen = line.chars().count();
                    let extra = usize::from(remaining <= llen);
                    w = w.max((llen + extra).min(limit));
                    if remaining <= llen {
                        break;
                    }
                    remaining = remaining.saturating_sub(llen + 1);
                }
                (
                    (w.min(viewport.0 as usize)) as u16,
                    lines.len().max(1) as u16,
                )
            } else {
                let w = (value.chars().count().saturating_add(1)).min(limit);
                (w as u16, 1)
            }
        }
        UiNodeKind::Row { gap } => {
            let mut w = 0u16;
            let mut h = 0u16;
            for (i, child) in node.children.iter().enumerate() {
                if i > 0 {
                    w = w.saturating_add(*gap);
                }
                let (cw, ch) = measure(child, viewport);
                w = w.saturating_add(cw).min(viewport.0);
                h = h.max(ch);
                if w >= viewport.0 {
                    break;
                }
            }
            (w.min(viewport.0), h.min(viewport.1))
        }
        UiNodeKind::Col { gap } => {
            let mut w = 0u16;
            let mut h = 0u16;
            for (i, child) in node.children.iter().enumerate() {
                if i > 0 {
                    h = h.saturating_add(*gap);
                }
                let (cw, ch) = measure(child, viewport);
                w = w.max(cw);
                h = h.saturating_add(ch);
                if h >= viewport.1 {
                    break;
                }
            }
            (w.min(viewport.0), h.min(viewport.1))
        }
        UiNodeKind::Box {
            border,
            width,
            height,
            ..
        } => {
            let spec = BorderSpec::parse(border.as_deref());
            let pad = spec.pad();
            let outer_w = width
                .or(node.layout.width)
                .unwrap_or(viewport.0)
                .min(viewport.0);
            let inner_w = outer_w.saturating_sub(pad).max(1);
            let inner_h = height.map(|h| h.saturating_sub(pad)).unwrap_or(viewport.1);
            let (_, measured_h) = measure_col(&node.children, 0, (inner_w, inner_h));
            let outer_h = height
                .unwrap_or(measured_h.saturating_add(pad))
                .min(viewport.1);
            (outer_w, outer_h)
        }
        UiNodeKind::Scroll { height, .. } => {
            let (_, content_h) = measure_col(&node.children, 0, (viewport.0, 1000));
            (viewport.0, (*height).min(content_h).min(viewport.1))
        }
    }
}

fn measure_col(children: &[UiNode], gap: u16, viewport: (u16, u16)) -> (u16, u16) {
    let mut w = 0u16;
    let mut h = 0u16;
    for (i, child) in children.iter().enumerate() {
        if i > 0 {
            h = h.saturating_add(gap);
        }
        let (cw, ch) = measure(child, viewport);
        w = w.max(cw);
        h = h.saturating_add(ch);
        if h >= viewport.1 {
            break;
        }
    }
    (w.min(viewport.0), h.min(viewport.1))
}

fn place(node: &UiNode, origin: (u16, u16), viewport: (u16, u16), out: &mut Vec<(String, Rect)>) {
    place_with(node, origin, viewport, out, None);
}

fn place_with(
    node: &UiNode,
    origin: (u16, u16),
    viewport: (u16, u16),
    out: &mut Vec<(String, Rect)>,
    forced: Option<(Option<u16>, Option<u16>)>,
) {
    let (measured_w, measured_h) = measure(node, viewport);
    let w = forced.and_then(|f| f.0).unwrap_or(measured_w);
    let h = forced.and_then(|f| f.1).unwrap_or(measured_h);
    if w == 0 || h == 0 {
        return;
    }
    if let Some(id) = node_id(node) {
        out.push((
            id.to_string(),
            Rect {
                x: origin.0,
                y: origin.1,
                width: w,
                height: h,
            },
        ));
    }
    match &node.kind {
        UiNodeKind::Row { gap } => {
            let widths = flex_allocs(node, viewport.0, viewport.1, *gap, true);
            let mut x = origin.0;
            for (child, cw) in node.children.iter().zip(widths) {
                if flex_of(child).is_some() {
                    place_with(
                        child,
                        (x, origin.1),
                        (cw, viewport.1),
                        out,
                        Some((Some(cw), None)),
                    );
                } else {
                    place(
                        child,
                        (x, origin.1),
                        (viewport.0.saturating_sub(x - origin.0).max(cw), viewport.1),
                        out,
                    );
                }
                x = x.saturating_add(cw).saturating_add(*gap);
                if x >= origin.0.saturating_add(viewport.0) {
                    break;
                }
            }
        }
        UiNodeKind::Col { gap } => {
            let heights = flex_allocs(node, viewport.1, viewport.0, *gap, false);
            let mut y = origin.1;
            for (child, ch) in node.children.iter().zip(heights) {
                if flex_of(child).is_some() {
                    place_with(
                        child,
                        (origin.0, y),
                        (viewport.0, ch),
                        out,
                        Some((None, Some(ch))),
                    );
                } else {
                    place(
                        child,
                        (origin.0, y),
                        (viewport.0, viewport.1.saturating_sub(y - origin.1).max(ch)),
                        out,
                    );
                }
                y = y.saturating_add(ch).saturating_add(*gap);
                if y >= origin.1.saturating_add(viewport.1) {
                    break;
                }
            }
        }
        UiNodeKind::Box { border, .. } => {
            let pad = BorderSpec::parse(border.as_deref()).pad();
            let inner_origin = (
                origin.0.saturating_add(pad / 2),
                origin.1.saturating_add(pad / 2),
            );
            let inner_view = (w.saturating_sub(pad).max(1), h.saturating_sub(pad).max(1));
            let start = out.len();
            let mut y = inner_origin.1;
            for child in &node.children {
                let (_, ch) = measure(
                    child,
                    (
                        inner_view.0,
                        inner_view.1.saturating_sub(y - inner_origin.1),
                    ),
                );
                place(child, (inner_origin.0, y), inner_view, out);
                y = y.saturating_add(ch);
            }
            clip_new_rects(
                out,
                start,
                Rect {
                    x: inner_origin.0,
                    y: inner_origin.1,
                    width: inner_view.0,
                    height: inner_view.1,
                },
            );
        }
        UiNodeKind::Scroll { height, offset } => {
            let visible_h = measure(node, viewport).1;
            if visible_h == 0 {
                return;
            }
            let heights: Vec<u16> = node
                .children
                .iter()
                .map(|child| measure(child, (viewport.0, visible_h)).1)
                .collect();
            let total: u16 = heights
                .iter()
                .copied()
                .fold(0u16, |acc, h| acc.saturating_add(h));
            let skip = match offset {
                Some(off) => (*off).min(total),
                None => total.saturating_sub(visible_h),
            };
            let clip = Rect {
                x: origin.0,
                y: origin.1,
                width: w,
                height: visible_h.min(*height).min(viewport.1),
            };
            let start = out.len();
            let mut line = 0u16;
            for (child, ch) in node.children.iter().zip(heights.iter()) {
                let child_start = line;
                line = line.saturating_add(*ch);
                if line <= skip {
                    continue;
                }
                if child_start >= skip.saturating_add(visible_h) {
                    break;
                }
                let clipped_top = skip.saturating_sub(child_start);
                if clipped_top == 0 {
                    let dy = child_start.saturating_sub(skip);
                    let remaining_h = visible_h.saturating_sub(dy);
                    place(
                        child,
                        (origin.0, origin.1.saturating_add(dy)),
                        (viewport.0, remaining_h),
                        out,
                    );
                } else {
                    let mut tmp = Vec::new();
                    let child_view_h = clipped_top.saturating_add(visible_h);
                    place(child, (0, 0), (viewport.0, child_view_h), &mut tmp);
                    for (id, r) in tmp {
                        let mut y = r.y;
                        let mut height = r.height;
                        if y < clipped_top {
                            let cut = clipped_top - y;
                            if cut >= height {
                                continue;
                            }
                            y = 0;
                            height -= cut;
                        } else {
                            y -= clipped_top;
                        }
                        out.push((
                            id,
                            Rect {
                                x: origin.0.saturating_add(r.x),
                                y: origin.1.saturating_add(y),
                                width: r.width,
                                height,
                            },
                        ));
                    }
                }
            }
            clip_new_rects(out, start, clip);
        }
        _ => {}
    }
}

/// Per-child extents matching the rendering flex layout for hit-map placement.
fn flex_allocs(node: &UiNode, available: u16, cross: u16, gap: u16, horizontal: bool) -> Vec<u16> {
    let children = &node.children;
    let total_flex: u32 = children.iter().filter_map(flex_of).map(|f| f as u32).sum();
    let measure_one = |child: &UiNode| -> u16 {
        if horizontal {
            measure(child, (available, cross)).0
        } else {
            measure(child, (cross, available)).1
        }
    };
    if total_flex == 0 {
        return children.iter().map(measure_one).collect();
    }
    let mut extents = vec![0usize; children.len()];
    let mut fixed = 0usize;
    for (i, child) in children.iter().enumerate() {
        if flex_of(child).is_none() {
            let m = measure_one(child);
            extents[i] = m as usize;
            fixed += m as usize;
        }
    }
    let gaps = children.len().saturating_sub(1) * gap as usize;
    let remaining = (available as usize)
        .saturating_sub(fixed)
        .saturating_sub(gaps);
    let mut acc = 0u32;
    for (i, child) in children.iter().enumerate() {
        if let Some(f) = flex_of(child) {
            let lo = (acc as usize * remaining) / total_flex as usize;
            acc += f as u32;
            let hi = (acc as usize * remaining) / total_flex as usize;
            extents[i] = hi - lo;
        }
    }
    extents
        .into_iter()
        .map(|v| v.min(u16::MAX as usize) as u16)
        .collect()
}

fn clip_new_rects(out: &mut Vec<(String, Rect)>, start: usize, clip: Rect) {
    if start >= out.len() {
        return;
    }
    let clip_x1 = clip.x.saturating_add(clip.width);
    let clip_y1 = clip.y.saturating_add(clip.height);
    let mut kept = Vec::with_capacity(out.len() - start);
    for (id, r) in out.drain(start..) {
        let x0 = r.x.max(clip.x);
        let y0 = r.y.max(clip.y);
        let x1 = r.x.saturating_add(r.width).min(clip_x1);
        let y1 = r.y.saturating_add(r.height).min(clip_y1);
        if x1 > x0 && y1 > y0 {
            kept.push((
                id,
                Rect {
                    x: x0,
                    y: y0,
                    width: x1 - x0,
                    height: y1 - y0,
                },
            ));
        }
    }
    out.extend(kept);
}

/// 在已算好的 hit map 里找最内层命中（`JsSurface` 每帧缓存一份，避免每次鼠标移动重建）。
pub fn hit_map_at(map: &[(String, Rect)], x: u16, y: u16) -> Option<String> {
    map.iter()
        .rev()
        .find(|(_, r)| {
            x >= r.x
                && y >= r.y
                && x < r.x.saturating_add(r.width)
                && y < r.y.saturating_add(r.height)
        })
        .map(|(id, _)| id.clone())
}

/// 树里所有可命中节点的屏幕矩形（相对 surface 左上角）。
pub fn hit_map(node: &UiNode, viewport: (u16, u16)) -> Vec<(String, Rect)> {
    let mut out = Vec::new();
    place(node, (0, 0), viewport, &mut out);
    out
}

/// 命中 `(x, y)` 的**最内层**节点 id（后序节点覆盖先序；无命中 ⇒ `None`）。
pub fn hit_test(node: &UiNode, viewport: (u16, u16), x: u16, y: u16) -> Option<String> {
    if x >= viewport.0 || y >= viewport.1 {
        return None;
    }
    hit_map_at(&hit_map(node, viewport), x, y)
}

#[cfg(test)]
fn t_text(
    spans: Vec<TextSpan>,
    width: Option<u16>,
    id: Option<String>,
    flex: Option<u16>,
    wrap: bool,
) -> UiNode {
    let spans: Vec<helix_protocol::UiTextSpan> = spans
        .into_iter()
        .map(|span| helix_protocol::UiTextSpan {
            text: span.text,
            style: span.style,
        })
        .collect();
    let key = id.unwrap_or_else(|| "text".to_string());
    let kind = if spans.len() <= 1 {
        UiNodeKind::Text {
            text: spans
                .first()
                .map(|span| span.text.clone())
                .unwrap_or_default(),
            style: spans.first().and_then(|span| span.style.clone()),
        }
    } else {
        UiNodeKind::RichText { spans }
    };
    UiNode::new(key, kind).with_layout(helix_protocol::UiNodeLayout {
        width,
        flex,
        wrap,
        multiline: false,
    })
}

#[cfg(test)]
fn t_row(children: Vec<UiNode>, gap: u16, flex: Option<u16>) -> UiNode {
    UiNode::new("row", UiNodeKind::Row { gap })
        .with_layout(helix_protocol::UiNodeLayout {
            width: None,
            flex,
            wrap: false,
            multiline: false,
        })
        .with_children(children)
}

#[cfg(test)]
fn t_col(children: Vec<UiNode>, gap: u16, flex: Option<u16>) -> UiNode {
    UiNode::new("col", UiNodeKind::Col { gap })
        .with_layout(helix_protocol::UiNodeLayout {
            width: None,
            flex,
            wrap: false,
            multiline: false,
        })
        .with_children(children)
}

#[cfg(test)]
fn t_scroll(children: Vec<UiNode>, height: u16, offset: Option<u16>) -> UiNode {
    UiNode::new("scroll", UiNodeKind::Scroll { height, offset }).with_children(children)
}

#[cfg(test)]
fn t_button(
    label: Vec<TextSpan>,
    width: Option<u16>,
    id: String,
    flex: Option<u16>,
    style: Option<String>,
) -> UiNode {
    let label = label.into_iter().map(|span| span.text).collect::<String>();
    UiNode::new(
        id,
        UiNodeKind::Button {
            label,
            disabled: false,
            style,
        },
    )
    .with_layout(helix_protocol::UiNodeLayout {
        width,
        flex,
        wrap: false,
        multiline: false,
    })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn t_input(
    value: String,
    cursor: usize,
    width: Option<u16>,
    id: String,
    flex: Option<u16>,
    multiline: bool,
    style: Option<String>,
) -> UiNode {
    UiNode::new(
        id,
        UiNodeKind::Input {
            value,
            cursor,
            focused: false,
            style,
        },
    )
    .with_layout(helix_protocol::UiNodeLayout {
        width,
        flex,
        wrap: false,
        multiline,
    })
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn t_box(
    children: Vec<UiNode>,
    border: Option<String>,
    title: Vec<TextSpan>,
    style: Option<String>,
    width: Option<u16>,
    height: Option<u16>,
    flex: Option<u16>,
) -> UiNode {
    let title = title
        .into_iter()
        .map(|span| helix_protocol::UiTextSpan {
            text: span.text,
            style: span.style,
        })
        .collect();
    UiNode::new(
        "box",
        UiNodeKind::Box {
            border,
            title,
            style,
            width,
            height,
        },
    )
    .with_layout(helix_protocol::UiNodeLayout {
        width: None,
        flex,
        wrap: false,
        multiline: false,
    })
    .with_children(children)
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_js::TextSpan;

    fn text(t: &str) -> UiNode {
        t_text(
            vec![TextSpan {
                text: t.into(),
                style: None,
            }],
            None,
            None,
            None,
            false,
        )
    }

    fn styled(t: &str, s: &str) -> UiNode {
        t_text(
            vec![TextSpan {
                text: t.into(),
                style: Some(s.into()),
            }],
            None,
            None,
            None,
            false,
        )
    }

    fn texts(ts: &[&str]) -> Vec<UiNode> {
        ts.iter().map(|t| text(t)).collect()
    }

    fn line(t: &str) -> StyledLine {
        StyledLine::plain(t)
    }
    #[test]
    fn base_style_background_inherits_for_child_spans() {
        use helix_view::graphics::Rect;
        use helix_view::theme::DEFAULT_THEME;
        use tui::buffer::Buffer as Surface;

        let theme = DEFAULT_THEME.clone();
        let popup_bg = theme.get("ui.popup").bg;
        let selection_bg = theme.get("ui.selection").bg;
        let lines = vec![StyledLine {
            spans: vec![
                TextSpan {
                    text: "ab".into(),
                    style: Some("ui.text".into()),
                },
                TextSpan {
                    text: "cd".into(),
                    style: Some("ui.selection".into()),
                },
            ],
            base_style: Some("ui.popup".into()),
        }];
        let area = Rect::new(0, 0, 4, 1);
        let mut buf = Surface::empty(area);
        DiffRenderer.render(&lines, area, &mut buf, &theme);
        assert_eq!(Some(buf[(0, 0)].bg), popup_bg, "普通文字继承行基样式背景");
        assert_eq!(
            Some(buf[(2, 0)].bg),
            selection_bg,
            "显式带 bg 的 span 覆盖行基样式"
        );

        let mut trans = Surface::empty(area);
        TransparentRenderer.render(&lines, area, &mut trans, &theme);
        assert_eq!(Some(trans[(0, 0)].bg), popup_bg, "透明渲染器同样继承盒背景");
    }

    #[test]
    fn transparent_renderer_keeps_untouched_cells() {
        use helix_view::graphics::Rect;
        use tui::buffer::Buffer as Surface;

        let area = Rect::new(0, 0, 6, 1);
        let mut surface = Surface::empty(area);
        surface[(0, 0)].set_symbol("X");

        let lines = vec![StyledLine {
            spans: vec![
                TextSpan {
                    text: "  ".into(),
                    style: None,
                },
                TextSpan {
                    text: "ab".into(),
                    style: Some("ui.text".into()),
                },
            ],
            base_style: None,
        }];
        let theme = helix_view::Theme::default();
        TransparentRenderer.render(&lines, area, &mut surface, &theme);

        assert_eq!(&*surface[(0, 0)].symbol, "X", "未绘制的格子保持编辑器内容");
        assert_eq!(&*surface[(2, 0)].symbol, "a");
        assert_eq!(&*surface[(3, 0)].symbol, "b");
    }

    /// 回归:DiffRenderer 按 grapheme 显示列宽写格——宽字符(此处中)占 2 格,
    /// 后续内容(竖线)落在其右侧对齐列。旧实现逐字符 x+=1,宽字符只占 1 格,
    /// 含中文的行右框/后续列全部错位。
    #[test]
    fn diff_renderer_wide_grapheme_keeps_following_column_aligned() {
        use helix_view::graphics::Rect;
        let mut buf = tui::buffer::Buffer::empty(Rect::new(0, 0, 10, 1));
        let theme = helix_view::Theme::default();
        let line = StyledLine {
            spans: vec![TextSpan {
                text: "中│".into(),
                style: None,
            }],
            base_style: None,
        };
        super::DiffRenderer.render(&[line], Rect::new(0, 0, 10, 1), &mut buf, &theme);
        let sym = |i: usize| buf.content[i].symbol.as_str().to_string();
        assert_eq!(sym(0), "中", "宽字符占据首格");
        assert_eq!(sym(1), " ", "宽字符续格被清空(不携带陈旧符号)");
        assert_eq!(sym(2), "│", "后续内容落在宽字符之后第 2 列(列对齐)");
        assert_eq!(sym(3), " ", "其后空白不受影响");
    }

    fn line_text(l: &StyledLine) -> String {
        l.spans.iter().map(|sp| sp.text.as_str()).collect()
    }

    #[test]
    fn scroll_full_window_outputs_all_rows() {
        // 模拟 filetree：viewport (32, 40)，scroll height 39，children 39 行
        let children: Vec<UiNode> = (0..39).map(|i| text(&format!("row{i:02}"))).collect();
        let node = t_scroll(children, 39, None);
        let out = layout(&node, (32, 40));
        assert_eq!(out.len(), 39, "scroll 应输出全部 39 行，实际 {}", out.len());
        // 行内容应是前 39 行（skip=0）
        assert_eq!(line_text(&out[0]), "row00");
        assert_eq!(line_text(&out[38]), "row38");
    }

    #[test]
    fn scroll_truncates_to_viewport() {
        // children 100 行，viewport 高度 40，height 39 → 保留最后 39 行
        let children: Vec<UiNode> = (0..100).map(|i| text(&format!("r{i:03}"))).collect();
        let node = t_scroll(children, 39, None);
        let out = layout(&node, (32, 40));
        assert_eq!(out.len(), 39, "scroll 应截断到 39 行");
        assert_eq!(line_text(&out[0]), "r061", "保留最后 39 行的第一行");
    }

    #[test]
    fn row_mixed_styles_keep_spans() {
        // 多 span 行模型：row 混合样式不再坍缩——每段独立保留
        let node = t_row(
            vec![
                t_text(
                    vec![TextSpan {
                        text: "a".into(),
                        style: None,
                    }],
                    None,
                    None,
                    None,
                    false,
                ),
                t_text(
                    vec![TextSpan {
                        text: "b".into(),
                        style: Some("error".into()),
                    }],
                    None,
                    None,
                    None,
                    false,
                ),
            ],
            0,
            None,
        );
        let out = layout(&node, (40, 10));
        assert_eq!(out.len(), 1);
        assert_eq!(line_text(&out[0]), "ab");
        assert_eq!(out[0].spans[0].style, None);
        assert_eq!(out[0].spans[1].style.as_deref(), Some("error"));
    }

    #[test]
    fn text_single_line_and_width_truncation() {
        assert_eq!(layout(&text("hello"), (40, 10)), vec![line("hello")]);
        // width 截断
        assert_eq!(
            layout(
                &t_text(
                    vec![TextSpan {
                        text: "hello".into(),
                        style: None
                    }],
                    Some(3),
                    None,
                    None,
                    false
                ),
                (40, 10)
            ),
            vec![line("hel")]
        );
        // viewport 宽度优先于 width
        assert_eq!(
            layout(
                &t_text(
                    vec![TextSpan {
                        text: "hello".into(),
                        style: None
                    }],
                    Some(10),
                    None,
                    None,
                    false
                ),
                (3, 10)
            ),
            vec![line("hel")]
        );
    }

    #[test]
    fn text_style_kept() {
        assert_eq!(
            layout(&styled("err", "error"), (40, 10)),
            vec![StyledLine::styled("err", "error")]
        );
    }

    fn input_node(value: &str, cursor: usize) -> UiNode {
        t_input(value.into(), cursor, None, "q".into(), None, false, None)
    }

    #[test]
    fn input_renders_cursor_bar_in_place() {
        // 光标处插入 "|"（char 索引），其余文本原样
        assert_eq!(layout(&input_node("abc", 1), (40, 10)), vec![line("a|bc")]);
        // 末尾光标
        assert_eq!(layout(&input_node("abc", 3), (40, 10)), vec![line("abc|")]);
        // 空值 → 只有光标
        assert_eq!(layout(&input_node("", 0), (40, 10)), vec![line("|")]);
        // 多字节按 char 索引（非字节），中文中间插入
        assert_eq!(
            layout(&input_node("中文", 1), (40, 10)),
            vec![line("中|文")]
        );
    }

    #[test]
    fn input_cursor_clamps_and_truncates() {
        // cursor 越界 → clamp 末尾
        assert_eq!(layout(&input_node("abc", 99), (40, 10)), vec![line("abc|")]);
        // width 截断（先插 "|" 再截断：cursor 0 + width 3 → "|ab"）
        let node = t_input("abc".into(), 0, Some(3), "q".into(), None, false, None);
        assert_eq!(layout(&node, (40, 10)), vec![line("|ab")]);
        // viewport 宽度优先于 width
        let node = t_input("abc".into(), 1, Some(10), "q".into(), None, false, None);
        assert_eq!(layout(&node, (2, 10)), vec![line("a|")]);
    }

    #[test]
    fn input_multiline_renders_lines_with_cursor() {
        // 多行：按 \n 分行渲染，光标所在行插 "|"，其余行原样
        assert_eq!(
            layout(&input_node_ml("ab\ncd", 4), (40, 10)),
            vec![line("ab"), line("c|d")]
        );
        // 光标落在 \n 位置（上一行行尾）→ 光标在上一行末尾
        assert_eq!(
            layout(&input_node_ml("ab\ncd", 2), (40, 10)),
            vec![line("ab|"), line("cd")]
        );
        // 末行末尾光标
        assert_eq!(
            layout(&input_node_ml("ab\ncd", 5), (40, 10)),
            vec![line("ab"), line("cd|")]
        );
        // 空值 → 单行光标（退化）
        assert_eq!(layout(&input_node_ml("", 0), (40, 10)), vec![line("|")]);
        // 宽度截断每行（先插 "|" 再截断）
        let node = t_input("abc\ndef".into(), 1, Some(2), "q".into(), None, true, None);
        assert_eq!(layout(&node, (40, 10)), vec![line("a|"), line("de")]);
    }

    fn input_node_ml(value: &str, cursor: usize) -> UiNode {
        t_input(value.into(), cursor, None, "q".into(), None, true, None)
    }

    #[test]
    fn col_stacks_and_clamps_to_viewport() {
        let node = t_col(texts(&["a", "b", "c"]), 0, None);
        assert_eq!(
            layout(&node, (40, 10)),
            vec![line("a"), line("b"), line("c")]
        );
        // viewport 高度限制
        assert_eq!(layout(&node, (40, 2)), vec![line("a"), line("b")]);
    }

    #[test]
    fn col_gap_inserts_blank_lines() {
        let node = t_col(texts(&["a", "b"]), 1, None);
        assert_eq!(
            layout(&node, (40, 10)),
            vec![line("a"), line(""), line("b")]
        );
    }

    #[test]
    fn row_side_by_side_with_gap() {
        let node = t_row(texts(&["left", "right"]), 1, None);
        let out = layout(&node, (40, 10));
        assert_eq!(line_text(&out[0]), "left right");
        assert_eq!(out[0].spans.len(), 3); // left + gap + right（每段独立 span）
    }

    #[test]
    fn row_pads_shorter_children() {
        // 子节点高度不一致：短子补空行（第 2 行 = 长子第 2 行，短子为空）
        let node = t_row(
            vec![t_col(texts(&["a1", "a2"]), 0, None), text("b")],
            0,
            None,
        );
        let out = layout(&node, (40, 10));
        assert_eq!(line_text(&out[0]), "a1b");
        assert_eq!(line_text(&out[1]), "a2");
    }

    #[test]
    fn row_width_sum_and_viewport_truncation() {
        let node = t_row(texts(&["aaaa", "bbbb"]), 1, None);
        // 宽度求和 + gap
        let out = layout(&node, (40, 10));
        assert_eq!(line_text(&out[0]), "aaaa bbbb");
        // 超 viewport 截断
        let out = layout(&node, (6, 10));
        assert_eq!(line_text(&out[0]), "aaaa b");
    }

    #[test]
    fn scroll_keeps_last_height_lines() {
        let node = t_scroll(texts(&["s1", "s2"]), 1, None);
        assert_eq!(layout(&node, (40, 10)), vec![line("s2")]);
        // height 超 viewport → clamp 到视口
        let node = t_scroll(texts(&["s1", "s2"]), 10, None);
        assert_eq!(layout(&node, (40, 1)), vec![line("s2")]);
    }

    #[test]
    fn scroll_offset_shows_window() {
        // 10 个单行子节点, offset=3, height=4 → 恰产出第 3..7 行
        let children = (0..10)
            .map(|i| text(&format!("row{i}")))
            .collect::<Vec<_>>();
        let node = t_scroll(children, 4, Some(3));
        let lines = layout(&node, (40, 20));
        assert_eq!(lines.len(), 4);
        let joined = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>();
        assert_eq!(joined, vec!["row3", "row4", "row5", "row6"]);
    }

    #[test]
    fn scroll_no_offset_keeps_tail() {
        // 回归: 无 offset → 现状"取末 height 行"
        let children = (0..10)
            .map(|i| text(&format!("row{i}")))
            .collect::<Vec<_>>();
        let node = t_scroll(children, 4, None);
        let lines = layout(&node, (40, 20));
        let joined = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>();
        assert_eq!(joined, vec!["row6", "row7", "row8", "row9"]);
    }

    #[test]
    fn scroll_offset_past_end_yields_empty() {
        let children = (0..3).map(|i| text(&format!("row{i}"))).collect::<Vec<_>>();
        let node = t_scroll(children, 4, Some(10));
        assert!(layout(&node, (40, 20)).is_empty());
    }

    #[test]
    fn scroll_offset_mixed_height_slow_path() {
        // 混合: 单行 + wrap 多行子节点 → 慢路径按行号跳过也正确
        let children = vec![
            text("a"),
            t_text(
                vec![TextSpan {
                    text: "0123456789".into(),
                    style: None,
                }],
                Some(5),
                None,
                None,
                true,
            ),
            text("c"),
        ];
        // 内容行: a / 01234 / 56789 / c → 4 行; offset=2 → 56789 / c
        let node = t_scroll(children, 10, Some(2));
        let lines = layout(&node, (40, 20));
        let joined = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>();
        assert_eq!(joined, vec!["56789", "c"]);
    }

    #[test]
    fn nested_col_row_text() {
        let node = t_col(
            vec![
                styled("title", "error"),
                t_row(texts(&["left", "right"]), 1, None),
                t_scroll(texts(&["s1", "s2"]), 1, None),
            ],
            0,
            None,
        );
        let out = layout(&node, (40, 10));
        assert_eq!(line_text(&out[0]), "title");
        assert_eq!(out[0].spans[0].style.as_deref(), Some("error"));
        assert_eq!(line_text(&out[1]), "left right");
        assert_eq!(out[1].spans.len(), 3, "left + gap + right");
        assert_eq!(line_text(&out[2]), "s2");
    }

    #[test]
    fn row_flex_allocates_ratio() {
        // viewport (100, 10); flex:1 + flex:2 → 两列按 1:2 分(减 1 个 gap)
        let node = t_row(
            vec![
                t_text(
                    vec![TextSpan {
                        text: "a".into(),
                        style: None,
                    }],
                    None,
                    None,
                    Some(1),
                    false,
                ),
                t_text(
                    vec![TextSpan {
                        text: "b".into(),
                        style: None,
                    }],
                    None,
                    None,
                    Some(2),
                    false,
                ),
            ],
            1,
            None,
        );
        let lines = layout(&node, (100, 10));
        let text = lines[0]
            .spans
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>();
        // 内容 "a" + 空格 + "b" + 空格填充: 总宽 100, a 列 33, b 列 66(减 gap 1)
        assert_eq!(text.chars().count(), 100);
        let a = text.find('a').unwrap();
        let b = text.find('b').unwrap();
        assert!(
            b - a > 30 && b - a < 36,
            "1:2 比例: b 距 a {}(期望 ~33)",
            b - a
        );
    }

    #[test]
    fn hit_map_matches_row_flex_allocation() {
        let node = t_row(
            vec![
                t_text(
                    vec![TextSpan {
                        text: "a".into(),
                        style: None,
                    }],
                    None,
                    Some("a".into()),
                    Some(1),
                    false,
                ),
                t_text(
                    vec![TextSpan {
                        text: "b".into(),
                        style: None,
                    }],
                    None,
                    Some("b".into()),
                    Some(1),
                    false,
                ),
            ],
            1,
            None,
        );
        let map = hit_map(&node, (100, 10));
        let a = map.iter().find(|(k, _)| k == "a").unwrap().1;
        let b = map.iter().find(|(k, _)| k == "b").unwrap().1;
        assert_eq!(a.x, 0);
        assert_eq!(b.x, 50, "second flex child starts after first + gap");
        assert_eq!(a.width + b.width, 99);
    }

    #[test]
    fn row_flex_max_u16_no_overflow() {
        // 信任边界: 插件可传 flex 到 u16::MAX(el 解析上限),两个 65535 之和 131070 溢出 u16
        // → u16 累加在 debug panic / release 回绕成错误比值;必须不 panic 且比例合理
        let node = t_row(
            vec![
                t_text(
                    vec![TextSpan {
                        text: "a".into(),
                        style: None,
                    }],
                    None,
                    None,
                    Some(u16::MAX),
                    false,
                ),
                t_text(
                    vec![TextSpan {
                        text: "b".into(),
                        style: None,
                    }],
                    None,
                    None,
                    Some(u16::MAX),
                    false,
                ),
            ],
            1,
            None,
        );
        let lines = layout(&node, (100, 10));
        let text = lines[0]
            .spans
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>();
        // 不 panic;总宽 = 两列分配(各约一半)+ gap 1 = 100
        assert_eq!(text.chars().count(), 100);
        let a = text.find('a').unwrap();
        let b = text.find('b').unwrap();
        assert!(a < 60 && b > 40, "两 flex 相等 → 大致对半分: a@{a} b@{b}");
    }

    #[test]
    fn row_flex_zero_keeps_content_width() {
        // flex:0(缺省) + 固定 width:8 → 总宽 = 内容 + 8 + gap
        let node = t_row(
            vec![
                t_text(
                    vec![TextSpan {
                        text: "hello".into(),
                        style: None,
                    }],
                    None,
                    None,
                    None,
                    false,
                ),
                t_text(
                    vec![TextSpan {
                        text: "size".into(),
                        style: None,
                    }],
                    Some(8),
                    None,
                    None,
                    false,
                ),
            ],
            1,
            None,
        );
        let lines = layout(&node, (100, 10));
        let text = lines[0]
            .spans
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>();
        assert_eq!(text.chars().count(), 5 + 1 + 8);
    }

    #[test]
    fn col_flex_allocates_height_ratio() {
        // flex:1 + flex:2 的 Col → 剩余高度按 1:2 分: a 槽 2 行(内容 1 + 空行 1), b 槽 4 行
        let node = t_col(
            vec![
                t_text(
                    vec![TextSpan {
                        text: "a".into(),
                        style: None,
                    }],
                    None,
                    None,
                    Some(1),
                    false,
                ),
                t_text(
                    vec![TextSpan {
                        text: "b".into(),
                        style: None,
                    }],
                    None,
                    None,
                    Some(2),
                    false,
                ),
            ],
            0,
            None,
        );
        let out = layout(&node, (10, 6));
        let texts: Vec<String> = out.iter().map(line_text).collect();
        assert_eq!(out.len(), 6, "a 槽 2 行 + b 槽 4 行");
        assert_eq!(texts[0], "a");
        assert_eq!(texts[1], "");
        assert_eq!(texts[2], "b");
        assert!(texts[3..].iter().all(|t| t.is_empty()), "b 槽余下为空行");
    }

    #[test]
    fn col_flex_truncates_overflow_to_slot() {
        // wrap 子节点行数 > 分配高时截断到槽内,不溢入下一兄弟槽
        let node = t_col(
            vec![
                t_text(
                    vec![TextSpan {
                        text: "abcdefghijklmnop".into(),
                        style: None,
                    }],
                    None,
                    None,
                    Some(1),
                    true,
                ),
                t_text(
                    vec![TextSpan {
                        text: "x".into(),
                        style: None,
                    }],
                    None,
                    None,
                    Some(1),
                    false,
                ),
            ],
            0,
            None,
        );
        // 16 字符 limit 4 → wrap 4 行,但两槽各只分 2 行:必须截断,不能把 "x" 挤出视口
        let out = layout(&node, (4, 4));
        let texts: Vec<String> = out.iter().map(line_text).collect();
        assert_eq!(out.len(), 4, "两槽各 2 行,总行数 = 分配和");
        assert_eq!(texts[0], "abcd");
        assert_eq!(texts[1], "efgh");
        assert_eq!(texts[2], "x");
        assert_eq!(texts[3], "");
    }

    #[test]
    fn text_wrap_multiline() {
        // wrap=true, width=5: "abcdefghij" → 两行 "abcde" / "fghij"
        let node = t_text(
            vec![TextSpan {
                text: "abcdefghij".into(),
                style: None,
            }],
            Some(5),
            None,
            None,
            true,
        );
        let lines = layout(&node, (5, 10));
        assert_eq!(lines.len(), 2);
        let joined = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>();
        assert_eq!(joined, vec!["abcde", "fghij"]);
    }

    #[test]
    fn text_wrap_cjk_keeps_chars() {
        // 中文 6 字符 width=4 → 两行,不切坏字符
        let node = t_text(
            vec![TextSpan {
                text: "中文测试文本".into(),
                style: None,
            }],
            Some(4),
            None,
            None,
            true,
        );
        let lines = layout(&node, (4, 10));
        let joined: String = lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.text.as_str()))
            .collect();
        assert_eq!(joined, "中文测试文本");
        assert!(lines.iter().all(|l| l.width() <= 4));
    }

    #[test]
    fn text_wrap_false_truncates() {
        // 回归: 无 wrap → 现状截断
        let node = t_text(
            vec![TextSpan {
                text: "hello world".into(),
                style: None,
            }],
            Some(5),
            None,
            None,
            false,
        );
        assert_eq!(layout(&node, (100, 10)).len(), 1);
    }

    #[test]
    fn layout_row_joins_children() {
        let node = t_row(texts(&["a", "b"]), 0, None);
        let out = layout(&node, (40, 10));
        assert_eq!(line_text(&out[0]), "ab");
    }
}

#[cfg(test)]
mod box_tests {
    use super::*;
    use helix_js::TextSpan;

    fn text(t: &str) -> UiNode {
        t_text(
            vec![TextSpan {
                text: t.into(),
                style: None,
            }],
            None,
            None,
            None,
            false,
        )
    }

    fn boxed(children: Vec<UiNode>, w: Option<u16>, h: Option<u16>) -> UiNode {
        t_box(
            children,
            Some("round".to_string()),
            vec![TextSpan {
                text: "hi".into(),
                style: None,
            }],
            None,
            w,
            h,
            None,
        )
    }

    fn joined(lines: &[StyledLine], i: usize) -> String {
        lines[i].spans.iter().map(|s| s.text.as_str()).collect()
    }

    /// 框 + 子内容:子节点在框内(col),宽高各加 2
    #[test]
    fn box_wraps_children_in_frame() {
        let node = boxed(vec![text("ab"), text("cd")], Some(6), None);
        let lines = layout(&node, (20, 10));
        assert_eq!(lines.len(), 4, "2 行内容 + 上下边框");
        assert_eq!(joined(&lines, 0), "╭ hi ╮");
        assert_eq!(joined(&lines, 1), "│ab  │");
        assert_eq!(joined(&lines, 2), "│cd  │");
        assert_eq!(joined(&lines, 3), "╰────╯");
    }

    /// 显式 height ⇒ 内区多余的行留白(仍被框住)
    #[test]
    fn box_explicit_height_pads_inside() {
        let node = boxed(vec![text("x")], Some(5), Some(4));
        let lines = layout(&node, (20, 10));
        assert_eq!(lines.len(), 4);
        assert_eq!(joined(&lines, 1), "│x  │");
        assert_eq!(joined(&lines, 2), "│   │");
    }

    /// 无边框 ⇒ 不占边框格,子内容原样;标题也无处可画(忽略)
    #[test]
    fn box_without_border_is_just_a_group() {
        let mut node = boxed(vec![text("ab")], Some(4), None);
        if let UiNodeKind::Box { border, .. } = &mut node.kind {
            *border = Some("none".to_string());
        }
        let lines = layout(&node, (10, 5));
        assert_eq!(lines.len(), 1);
        assert_eq!(joined(&lines, 0), "ab", "无边框 ⇒ 不画框也不补空格");
    }

    /// 框内的 button 仍然可聚焦(焦点提取与容器无关)
    #[test]
    fn box_children_stay_focusable() {
        let child = t_button(
            vec![TextSpan {
                text: "ok".into(),
                style: None,
            }],
            None,
            "b1".into(),
            None,
            None,
        );
        let node = boxed(vec![child], Some(6), None);
        let mut ids = Vec::new();
        helix_js::focusable_node_ids(&node, &mut ids);
        assert_eq!(ids, vec!["b1".to_string()]);
        let lines = layout(&node, (20, 10));
        assert!(joined(&lines, 1).contains("ok"));
    }
}

#[cfg(test)]
mod hit_tests {
    use super::*;
    use helix_js::TextSpan;

    fn button(id: &str, label: &str) -> UiNode {
        t_button(
            vec![TextSpan {
                text: label.into(),
                style: None,
            }],
            None,
            id.into(),
            None,
            None,
        )
    }

    #[test]
    fn col_hits_each_button() {
        let node = t_col(vec![button("a", "aa"), button("b", "bb")], 0, None);
        assert_eq!(hit_test(&node, (10, 5), 0, 0).as_deref(), Some("a"));
        assert_eq!(hit_test(&node, (10, 5), 0, 1).as_deref(), Some("b"));
        assert_eq!(hit_test(&node, (10, 5), 0, 2), None);
        assert_eq!(hit_test(&node, (10, 5), 9, 0), None);
    }

    #[test]
    fn row_hits_by_column() {
        let node = t_row(vec![button("a", "aa"), button("b", "bb")], 1, None);
        // 按钮渲染成 `[ aa ]`（宽 6），不是 label 宽度 2
        assert_eq!(hit_test(&node, (10, 5), 0, 0).as_deref(), Some("a"));
        assert_eq!(hit_test(&node, (10, 5), 5, 0).as_deref(), Some("a"));
        assert_eq!(hit_test(&node, (10, 5), 6, 0), None, "gap 不是命中区");
        assert_eq!(hit_test(&node, (10, 5), 7, 0).as_deref(), Some("b"));
    }

    #[test]
    fn box_offsets_children_by_border() {
        let node = t_box(
            vec![button("b", "ok")],
            Some("round".to_string()),
            Vec::new(),
            None,
            Some(8),
            Some(4),
            None,
        );
        // 边框占 1 格：内层从 (1,1) 开始
        assert_eq!(hit_test(&node, (20, 10), 0, 0), None);
        assert_eq!(hit_test(&node, (20, 10), 1, 1).as_deref(), Some("b"));
    }

    #[test]
    fn innermost_id_wins() {
        let node = t_box(
            vec![t_col(vec![button("inner", "x")], 0, None)],
            Some("round".to_string()),
            Vec::new(),
            None,
            Some(10),
            Some(5),
            None,
        );
        // Box 没有 id ⇒ 命中的是内层 button
        assert_eq!(hit_test(&node, (20, 10), 1, 1).as_deref(), Some("inner"));
    }

    #[test]
    fn text_with_id_is_hittable() {
        let node = t_text(
            vec![TextSpan {
                text: "hello".into(),
                style: None,
            }],
            None,
            Some("note".into()),
            None,
            false,
        );
        assert_eq!(hit_test(&node, (20, 3), 3, 0).as_deref(), Some("note"));
        assert_eq!(hit_test(&node, (20, 3), 6, 0), None);
    }

    #[test]
    fn button_label_is_clickable() {
        let node = button("run", "run");
        // `[ run ]` = 7 列；点 label 中间（x=3）必须命中
        assert_eq!(hit_test(&node, (20, 3), 3, 0).as_deref(), Some("run"));
        assert_eq!(hit_test(&node, (20, 3), 6, 0).as_deref(), Some("run"));
        assert_eq!(hit_test(&node, (20, 3), 7, 0), None);
    }

    #[test]
    fn box_stacks_children() {
        let node = t_box(
            vec![button("a", "a"), button("b", "b")],
            Some("round".to_string()),
            Vec::new(),
            None,
            Some(12),
            Some(6),
            None,
        );
        // 边框 1 格：两个按钮应在 y=1 / y=2，而不是同一行
        assert_eq!(hit_test(&node, (20, 10), 1, 1).as_deref(), Some("a"));
        assert_eq!(hit_test(&node, (20, 10), 1, 2).as_deref(), Some("b"));
    }

    #[test]
    fn fixed_height_box_clips_children() {
        let node = t_box(
            vec![button("a", "a"), button("b", "b")],
            Some("round".to_string()),
            Vec::new(),
            None,
            Some(12),
            Some(3),
            None,
        );
        assert_eq!(hit_test(&node, (20, 10), 1, 1).as_deref(), Some("a"));
        assert_eq!(hit_test(&node, (20, 10), 1, 2), None, "框外不命中");
    }

    #[test]
    fn scroll_offset_maps_visible_rows() {
        let node = t_scroll(
            vec![button("a", "a"), button("b", "b"), button("c", "c")],
            2,
            Some(1),
        );
        // offset=1 ⇒ 显示 b,c；点第一行应是 b，不是 a
        assert_eq!(hit_test(&node, (10, 10), 0, 0).as_deref(), Some("b"));
        assert_eq!(hit_test(&node, (10, 10), 0, 1).as_deref(), Some("c"));
        assert_eq!(hit_test(&node, (10, 10), 0, 2), None, "scroll 外不命中");
    }

    #[test]
    fn scroll_offset_inside_multiline_child_clips_hit_rects() {
        let node = t_scroll(
            vec![
                t_col(vec![button("a", "a"), button("b", "b")], 0, None),
                button("c", "c"),
            ],
            2,
            Some(1),
        );
        assert_eq!(hit_test(&node, (10, 10), 0, 0).as_deref(), Some("b"));
        assert_eq!(hit_test(&node, (10, 10), 0, 1).as_deref(), Some("c"));
        assert_eq!(hit_test(&node, (10, 10), 0, 2), None);
    }

    #[test]
    fn scroll_without_offset_shows_last_rows() {
        let node = t_scroll(
            vec![button("a", "a"), button("b", "b"), button("c", "c")],
            2,
            None,
        );
        assert_eq!(hit_test(&node, (10, 10), 0, 0).as_deref(), Some("b"));
        assert_eq!(hit_test(&node, (10, 10), 0, 1).as_deref(), Some("c"));
    }

    #[test]
    fn input_width_matches_rendered_text() {
        let input = t_input("x".into(), 1, Some(20), "i".into(), None, false, None);
        let node = t_row(vec![input, button("b", "bb")], 1, None);
        // input 实际只画 "x|"（2 列），button 从 x=3 开始；不是从 21
        assert_eq!(hit_test(&node, (30, 5), 0, 0).as_deref(), Some("i"));
        assert_eq!(hit_test(&node, (30, 5), 2, 0), None, "gap");
        assert_eq!(hit_test(&node, (30, 5), 3, 0).as_deref(), Some("b"));
    }
}
