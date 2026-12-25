//! 原生终端视图:PTY 输出交给 alacritty_terminal 引擎解析,渲染到 tui surface。
//!
//! `TerminalGrid` 是引擎(alacritty_terminal,与 zellij 的屏幕仿真同源)的薄封装,
//! `TerminalCell` 退化为取屏时的渲染视图;`PluginTerminal` 是布局叶子组件:
//! 跟随 Helix 的 Normal/Insert 模式（Insert 直通 pty、Normal 经 Helix keymap 只读导航/复制）、
//! 尺寸变化实时 TIOCSWINSZ；销毁叶子时 Drop 杀 pty。
//!
//! 引擎不自己写 pty:DA/DSR/OSC 查询的答复经 `TermSink` 回转,由本层写回(见 `take_replies`)。

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

use alacritty_terminal::event::{Event as EngineEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Grid as EngineGrid, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell as EngineCell, Flags};
use alacritty_terminal::term::{
    ClipboardType as EngineClipboard, Config as TermConfig, Term, TermMode as ModeBits,
};
use alacritty_terminal::vte::ansi::{Color as EngineColor, NamedColor, Processor, StdSyncHandler};

use helix_view::document::Mode;
use helix_view::graphics::{Color, Modifier, Rect, Style, UnderlineStyle};
use tui::buffer::Buffer as Surface;

use crate::compositor::{Component, Compositor, Context, Event, EventResult};
use crate::ui::displayable::{CloseOutcome, CloseReason, ContentCaps, ContentKind, Displayable};

/// 单个终端网格单元的渲染视图:字符 + 颜色 + 属性 + 显示宽度。
/// 宽字符(CJK):主格 width=2,后续格 width=0(render 跳过、背景连续)。
/// 引擎是唯一真源,本类型只在取屏时按需构造。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCell {
    pub ch: char,
    /// 显示宽度:0 = 被前一个宽字符占用的占位格,1 = 普通,2 = 宽字符主格
    pub width: u8,
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
    pub strikethrough: bool,
}

impl Default for TerminalCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            width: 1,
            fg: None,
            bg: None,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
            inverse: false,
            strikethrough: false,
        }
    }
}

/// 引擎历史缓冲上限(可滚回行数)
const SCROLLBACK_MAX: usize = 1000;

/// 引擎 → 宿主的回调出口。
///
/// 引擎对 DA/DSR/OSC 查询的**答复不是自己写的**:它以 `PtyWrite` 事件交给宿主,
/// 由宿主写进 pty(忽略它,那些"先问终端再决定"的 TUI 会卡)。OSC 52 写剪贴板
/// 经 `ClipboardStore` 排队,由宿主接系统剪贴板。
/// `EventListener::send_event` 取 `&self`,故用 `Arc<Mutex<..>>` 做内部可变性
/// (该 trait 本身无 `Send + Sync` 约束,但 `PluginTerminal` 要经 `job::dispatch_blocking`
/// 的 `Send` 闭包构造,所以不能用 `Rc<RefCell<..>>`)。
#[derive(Clone, Default)]
struct TermSink {
    title: Arc<Mutex<Option<String>>>,
    replies: Arc<Mutex<Vec<u8>>>,
    clipboard: Arc<Mutex<Vec<(char, String)>>>,
}

/// 取锁但不容忍中毒:send_event 在解析中途被调,panic 掉锁会连带毁掉后续所有输出。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl EventListener for TermSink {
    fn send_event(&self, event: EngineEvent) {
        match event {
            EngineEvent::Title(t) => *lock(&self.title) = Some(t),
            EngineEvent::ResetTitle => *lock(&self.title) = None,
            EngineEvent::PtyWrite(s) => lock(&self.replies).extend_from_slice(s.as_bytes()),
            EngineEvent::ClipboardStore(kind, text) => {
                // OSC 52 的选区要保留:clipboard → '+'，primary → '*'
                let reg = match kind {
                    EngineClipboard::Selection => '*',
                    EngineClipboard::Clipboard => '+',
                };
                lock(&self.clipboard).push((reg, text));
            }
            // ColorRequest / TextAreaSizeRequest / ClipboardLoad:已知未接(见设计文档)
            _ => {}
        }
    }
}

/// 引擎尺寸:可见区 + 历史。
/// **必须给历史**:否则 reflow 溢出的内容会被直接丢弃(探路实测过)。
#[derive(Clone, Copy)]
struct GridDims {
    cols: usize,
    rows: usize,
    history: usize,
}

impl Dimensions for GridDims {
    fn total_lines(&self) -> usize {
        self.rows + self.history
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

fn engine_config(history: usize) -> TermConfig {
    TermConfig {
        scrolling_history: history,
        ..TermConfig::default()
    }
}

/// 终端内的**本地**鼠标选择（不经过 pty 应用）。
///
/// 用**绝对行**（含滚回）+ 显示列定位：这样滚回/回底后高亮仍贴着同一批文字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TermSelection {
    /// 锚点（按下处）
    anchor: (i32, usize),
    /// 活动端（拖到哪）
    cursor: (i32, usize),
}

impl TermSelection {
    /// 规范化成阅读顺序（左上→右下）
    fn normalized(&self) -> ((i32, usize), (i32, usize)) {
        if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        }
    }

    fn is_point(&self) -> bool {
        self.anchor == self.cursor
    }
}

/// 终端网格(引擎支撑)。
///
/// 公开方法与旧手写实现同形,调用方(PluginTerminal / 单测)基本不用改;
/// 差别:`cell()` 返回拥有值而不是引用(引擎的 `Cell` 是另一种类型)。
pub struct TerminalGrid {
    term: Term<TermSink>,
    processor: Processor<StdSyncHandler>,
    dims: GridDims,
    cols: u16,
    rows: u16,
    sink: TermSink,
    /// 最近一次 OSC 0/2 标题(持久;`get_component_state` 的 title 字段)
    title: String,
    /// 已到达但尚未被 `take_title()` 取走的标题(钩子消费用)
    pending_title: Option<String>,
}

impl TerminalGrid {
    pub fn new(rows: u16, cols: u16) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let dims = GridDims {
            cols: cols as usize,
            rows: rows as usize,
            history: SCROLLBACK_MAX,
        };
        let sink = TermSink::default();
        let term = Term::new(engine_config(dims.history), &dims, sink.clone());
        Self {
            term,
            processor: Processor::new(),
            dims,
            cols,
            rows,
            sink,
            title: String::new(),
            pending_title: None,
        }
    }

    pub fn rows(&self) -> u16 {
        self.rows
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// 可见区内光标位置(0-based)。已随滚回偏移折算并夹取到可见区。
    pub fn cursor(&self) -> (u16, u16) {
        let content = self.term.renderable_content();
        let off = content.display_offset as i32;
        let p = content.cursor.point;
        let row = (p.line.0 + off).clamp(0, self.rows as i32 - 1) as u16;
        let col = (p.column.0 as u16).min(self.cols - 1);
        (row, col)
    }

    /// 可见区某格(0-based)。宽字符占位格返回 width=0 的视图。
    pub fn cell(&self, row: u16, col: u16) -> Option<TerminalCell> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        let grid = self.term.grid();
        let line = Line(row as i32 - grid.display_offset() as i32);
        Some(cell_view(&grid[line][Column(col as usize)]))
    }

    pub fn in_alt(&self) -> bool {
        self.term.mode().contains(ModeBits::ALT_SCREEN)
    }

    /// 引擎当前模式位(写侧判断依据:鼠标上报/括号粘贴/应用光标键等)
    pub fn engine_mode(&self) -> ModeBits {
        *self.term.mode()
    }

    /// 历史缓冲已有行数
    pub fn scrollback_len(&self) -> usize {
        self.term.grid().history_size()
    }

    /// 当前滚回偏移(0 = 显示活动区)
    pub fn scroll_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn set_scroll_offset(&mut self, offset: usize) {
        // 引擎的 `Scroll::Delta(+n)` 是**增大**偏移(向上滚入历史),
        // 所以由当前偏移走到目标偏移要传 `offset - cur`,不是反过来
        let cur = self.term.grid().display_offset() as i32;
        let delta = offset as i32 - cur;
        if delta != 0 {
            self.term.grid_mut().scroll_display(Scroll::Delta(delta));
        }
    }

    pub fn scroll_up_view(&mut self, n: usize) {
        self.term.grid_mut().scroll_display(Scroll::Delta(n as i32));
    }

    pub fn scroll_down_view(&mut self, n: usize) {
        self.term
            .grid_mut()
            .scroll_display(Scroll::Delta(-(n as i32)));
    }

    pub fn has_scrollback(&self) -> bool {
        self.term.grid().history_size() > 0
    }

    /// 取走最近一次 OSC 0/2 标题(取后清空,钩子消费用;pull 语义)
    pub fn take_title(&mut self) -> Option<String> {
        self.pending_title.take()
    }

    /// 最近一次标题(持久;`get_component_state` 用)
    pub fn title(&self) -> String {
        self.title.clone()
    }

    /// 取走引擎要求写回 pty 的字节(DA/DSR/OSC 查询答复)
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut *lock(&self.sink.replies))
    }

    /// 取走引擎收到的 OSC 52 剪贴板写入请求(选区寄存器字符 + 文本)
    pub fn take_clipboard(&mut self) -> Vec<(char, String)> {
        std::mem::take(&mut *lock(&self.sink.clipboard))
    }

    /// 喂一块 PTY 输出(字节;多字节 UTF-8 跨块安全)
    pub fn feed(&mut self, bytes: &[u8]) {
        self.processor.advance(&mut self.term, bytes);
        // 标题由引擎经事件 push 出来:在此汇入持久字段与 pending 槽
        if let Some(t) = lock(&self.sink.title).take() {
            self.title = t.clone();
            self.pending_title = Some(t);
        }
    }

    /// 清屏并复位解析器(引擎无 in-place 清屏 API,重建;尺寸与历史配置保留)
    pub fn clear(&mut self) {
        self.term = Term::new(
            engine_config(self.dims.history),
            &self.dims,
            self.sink.clone(),
        );
        self.processor = Processor::new();
        let _ = self.take_replies();
    }

    /// 改尺寸(引擎带 reflow:长行重排,而不是截断销毁)
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if rows == self.rows && cols == self.cols {
            return;
        }
        self.rows = rows;
        self.cols = cols;
        self.dims = GridDims {
            cols: cols as usize,
            rows: rows as usize,
            history: SCROLLBACK_MAX,
        };
        self.term.resize(self.dims);
    }

    /// 把可见区画到 surface
    pub fn render(&self, area: Rect, surface: &mut Surface) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        let content = self.term.renderable_content();
        let off = content.display_offset as i32;
        for indexed in content.display_iter {
            let row = indexed.point.line.0 + off;
            if row < 0 || row >= area.height as i32 {
                continue;
            }
            let col = indexed.point.column.0 as u16;
            if col >= area.width {
                continue;
            }
            let view = cell_view(indexed.cell);
            if view.width == 0 {
                continue; // 宽字符占位格:保持背景连续
            }
            let Some(sc) = surface.get_mut(area.x + col, area.y + row as u16) else {
                continue;
            };
            let mut style = Style::default();
            if view.bold {
                style.add_modifier |= Modifier::BOLD;
            }
            if view.dim {
                style.add_modifier |= Modifier::DIM;
            }
            if view.italic {
                style.add_modifier |= Modifier::ITALIC;
            }
            if view.inverse {
                style.add_modifier |= Modifier::REVERSED;
            }
            if view.strikethrough {
                style.add_modifier |= Modifier::CROSSED_OUT;
            }
            if view.underline {
                style.underline_style = Some(UnderlineStyle::Line);
            }
            style.underline_color = indexed.cell.underline_color().and_then(map_color);
            style.fg = view.fg;
            style.bg = view.bg;
            // 组合字符(零宽)跟在基字符后一并写格
            let mut buf = [0u8; 4];
            let base = view.ch.encode_utf8(&mut buf);
            if let Some(zw) = indexed.cell.zerowidth() {
                let mut symbol = String::with_capacity(base.len() + 8);
                symbol.push_str(base);
                symbol.extend(zw.iter());
                sc.set_symbol(&symbol);
            } else {
                sc.set_symbol(base);
            }
            sc.set_style(style);
        }
    }

    /// 可视区纯文本(含滚回偏移带入的行;跳过宽字符占位格、去行尾空白)
    pub fn visible_text(&self) -> String {
        let grid = self.term.grid();
        let off = grid.display_offset() as i32;
        let mut out = String::new();
        for row in 0..self.rows as i32 {
            out.push_str(&row_text(grid, Line(row - off), self.cols as usize));
            out.push('\n');
        }
        out
    }

    /// 全部内容纯文本(历史 + 可见区)
    pub fn full_text(&self) -> String {
        let grid = self.term.grid();
        let mut out = String::new();
        for l in grid.topmost_line().0..=grid.bottommost_line().0 {
            out.push_str(&row_text(grid, Line(l), self.cols as usize));
            out.push('\n');
        }
        out
    }

    /// pane 内容区坐标(左上角 = 0,0) → 绝对 (行, 显示列)。
    /// 绝对行包含滚回偏移 ⇒ 选区不随滚回飘移。
    fn cell_pos(&self, row: u16, col: u16) -> (i32, usize) {
        let off = self.term.grid().display_offset() as i32;
        (row as i32 - off, col as usize)
    }

    /// 取某行 `[c0, c1)` 显示列范围的文本(宽字符占位格跳过、零宽跟随、去行尾空白)
    fn row_text_range(&self, line: Line, c0: usize, c1: usize) -> String {
        let grid = self.term.grid();
        let mut s = String::new();
        for col in c0..c1.min(self.cols as usize) {
            let c = &grid[line][Column(col)];
            if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            s.push(if c.c == '\t' { ' ' } else { c.c });
            if let Some(zw) = c.zerowidth() {
                s.extend(zw.iter());
            }
        }
        s.trim_end().to_string()
    }

    /// 选区文本(多行 `\n` 连接;首行从起列开始、末行到止列结束)
    fn selection_text(&self, sel: &TermSelection) -> String {
        let (start, end) = sel.normalized();
        let grid = self.term.grid();
        // 内容可能因 resize/clear 缩水:先夹进网格的真实行范围（越界索引会 panic）
        let (lo, hi) = (grid.topmost_line().0, grid.bottommost_line().0);
        let start = (start.0.clamp(lo, hi), start.1);
        let end = (end.0.clamp(lo, hi), end.1);
        let mut out = String::new();
        for line in start.0..=end.0 {
            if line > start.0 {
                out.push('\n');
            }
            let c0 = if line == start.0 { start.1 } else { 0 };
            let c1 = if line == end.0 {
                end.1 + 1
            } else {
                self.cols as usize
            };
            out.push_str(&self.row_text_range(Line(line), c0, c1));
        }
        out
    }

    /// 网格允许的绝对行列范围（含 scrollback）。
    fn line_bounds(&self) -> (i32, i32) {
        let grid = self.term.grid();
        (grid.topmost_line().0, grid.bottommost_line().0)
    }

    fn clamp_cell(&self, line: i32, col: usize) -> (i32, usize) {
        let (lo, hi) = self.line_bounds();
        let max_col = self.cols.saturating_sub(1) as usize;
        (line.clamp(lo, hi), col.min(max_col))
    }

    fn current_abs_cell(&self) -> (i32, usize) {
        let (row, col) = self.cursor();
        self.cell_pos(row, col)
    }
}

/// 引擎单元 → 渲染视图
fn cell_view(c: &EngineCell) -> TerminalCell {
    let f = c.flags;
    // 引擎用字面 '\t' 单元格作制表标记(本身不代表一个可见字符):
    // 渲染上它就是空格,否则 surface 会被写入真制表符而错位。
    let ch = if c.c == '\t' { ' ' } else { c.c };
    TerminalCell {
        ch,
        width: if f.contains(Flags::WIDE_CHAR) {
            2
        } else if f.contains(Flags::WIDE_CHAR_SPACER) {
            0
        } else {
            1
        },
        fg: map_color(c.fg),
        bg: map_color(c.bg),
        bold: f.contains(Flags::BOLD),
        dim: f.contains(Flags::DIM),
        italic: f.contains(Flags::ITALIC),
        underline: f.contains(Flags::UNDERLINE),
        inverse: f.contains(Flags::INVERSE),
        strikethrough: f.contains(Flags::STRIKEOUT),
    }
}

/// 一行的纯文本(去行尾空白;宽字符占位格跳过;组合字符带上)
fn row_text(grid: &EngineGrid<EngineCell>, line: Line, cols: usize) -> String {
    let mut s = String::new();
    for col in 0..cols {
        let c = &grid[line][Column(col)];
        if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        // 制表标记按空格展开:与“所见即所得”一致(复制/导出不再出现真制表符)
        s.push(if c.c == '\t' { ' ' } else { c.c });
        if let Some(zw) = c.zerowidth() {
            s.extend(zw.iter());
        }
    }
    s.trim_end().to_string()
}

/// 引擎颜色 → 主题颜色。
///
/// 默认前景/背景/光标(`Foreground`/`Background`/`Cursor`/`BrightForeground`/`DimForeground`)
/// 映射为 `None`,让 helix 主题的默认色生效;调色板 16 色按 ANSI 语义映射
/// (索引 7 = 白 → `Gray`,8 = 亮黑 → `LightGray`)。
fn map_color(c: EngineColor) -> Option<Color> {
    Some(match c {
        EngineColor::Named(n) => {
            use NamedColor::*;
            match n {
                Black | DimBlack => Color::Black,
                Red | DimRed => Color::Red,
                Green | DimGreen => Color::Green,
                Yellow | DimYellow => Color::Yellow,
                Blue | DimBlue => Color::Blue,
                Magenta | DimMagenta => Color::Magenta,
                Cyan | DimCyan => Color::Cyan,
                White | DimWhite => Color::Gray,
                BrightBlack => Color::LightGray,
                BrightRed => Color::LightRed,
                BrightGreen => Color::LightGreen,
                BrightYellow => Color::LightYellow,
                BrightBlue => Color::LightBlue,
                BrightMagenta => Color::LightMagenta,
                BrightCyan => Color::LightCyan,
                BrightWhite => Color::White,
                // 默认色 / 光标色:交给主题
                Foreground | Background | Cursor | BrightForeground | DimForeground => return None,
            }
        }
        EngineColor::Indexed(i) => Color::Indexed(i),
        EngineColor::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
    })
}

/// 鼠标按钮 → X10 按钮码
fn btn_code(b: helix_view::input::MouseButton) -> u16 {
    use helix_view::input::MouseButton;
    match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

/// X10 风格鼠标编码的单字节码位。
/// 1005(UTF-8)模式直接按码位编;否则必须落在 ASCII 内——超出就放弃(不发出错的报告)。
fn push_x10(out: &mut String, v: u16, utf8: bool) -> Option<()> {
    if utf8 {
        out.push(char::from_u32(v as u32)?);
        Some(())
    } else if v < 0x80 {
        out.push(v as u8 as char);
        Some(())
    } else {
        None
    }
}

/// 把按键转成发给 pty 的字节序列。
/// 支持：普通字符、Ctrl 组合（C-a → \x01 等）、Enter/Backspace/Tab、
/// 方向键/Home/End/PageUp/PageDown/Delete/Insert（xterm 应序）。
fn key_to_term_bytes(key: &helix_view::input::KeyEvent, mode: ModeBits) -> Option<String> {
    use helix_view::input::{KeyCode, KeyModifiers};
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    // 应用光标键模式(DECCKM,`?1h`):方向键/Home/End 发 SS3(`\eOA`)而不是 CSI(`\e[A`)。
    // vim/less 开了该模式后期望 SS3。
    let app = mode.contains(ModeBits::APP_CURSOR);
    let csi = |c: char| {
        if app {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        }
    };
    let base = match key.code {
        KeyCode::Char(c) => {
            if ctrl {
                // Ctrl 组合：C-a..C-z → \x01..\x1a；非 ASCII 的 Ctrl 组合无标准字节，丢弃。
                if !c.is_ascii() {
                    return None;
                }
                let b = (c.to_ascii_lowercase() as u8) & 0x1f;
                if (1..=26).contains(&b) {
                    Some((b as char).to_string())
                } else if c == ' ' {
                    Some("\0".into())
                } else {
                    None
                }
            } else {
                Some(c.to_string())
            }
        }
        KeyCode::Enter => Some("\r".into()),
        KeyCode::Backspace => Some("\u{7f}".into()),
        KeyCode::Tab => Some(if shift { "\x1b[Z".into() } else { "\t".into() }),
        KeyCode::Up => Some(csi('A')),
        KeyCode::Down => Some(csi('B')),
        KeyCode::Right => Some(csi('C')),
        KeyCode::Left => Some(csi('D')),
        KeyCode::Home => Some(csi('H')),
        KeyCode::End => Some(csi('F')),
        KeyCode::PageUp => Some("\x1b[5~".into()),
        KeyCode::PageDown => Some("\x1b[6~".into()),
        KeyCode::Delete => Some("\x1b[3~".into()),
        KeyCode::Insert => Some("\x1b[2~".into()),
        _ => None,
    };
    base.map(|seq| if alt { format!("\x1b{seq}") } else { seq })
}

/// 原生终端内容：vte 网格渲染 + pty 输入 + 尺寸联动 TIOCSWINSZ。
/// 它是布局树里的普通叶子，没有独立的浮动/最小化/全屏显示模式；
/// 模态直接跟随 `Editor::mode`（Normal / Insert）。
///
/// 会话级终端渲染尺寸缓存：挂在 `Editor` 扩展槽里；按实例 id 以有界 LRU 保存
/// 上次渲染并下发的（行,列）尺寸，组件只持 id，不保存渲染尺寸状态。
#[derive(Default)]
pub(crate) struct TerminalSizeCache {
    next_id: u64,
    entries: HashMap<u64, (u16, u16)>,
    order: VecDeque<u64>,
}

const MAX_CACHED_TERMINAL_SIZES: usize = 64;

impl TerminalSizeCache {
    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.saturating_add(1).max(1);
        self.next_id
    }

    fn touch(&mut self, id: u64) {
        if let Some(pos) = self.order.iter().position(|&old| old == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id);
        while self.order.len() > MAX_CACHED_TERMINAL_SIZES {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }

    fn get(&mut self, id: u64) -> Option<(u16, u16)> {
        let size = self.entries.get(&id).copied();
        if size.is_some() {
            self.touch(id);
        }
        size
    }

    fn put(&mut self, id: u64, size: (u16, u16)) {
        self.touch(id);
        self.entries.insert(id, size);
    }
}

/// 会话级终端引擎状态：挂在 `Editor` 扩展槽里；按实例 engine id 保存网格、模式、
/// 输入模式、尺寸与本地选区。组件只持 cache id 与共享句柄（无 Context 的
/// feed/render/scroll/mouse/key/Drop 路径也经共享句柄访问）。条目随实例分配并在
/// `PluginTerminal` Drop 时移除，只保留存活终端的引擎状态。
#[derive(Clone, Default)]
pub(crate) struct TerminalEngineCache {
    inner: Rc<RefCell<TerminalEngineCacheInner>>,
}

#[derive(Default)]
struct TerminalEngineCacheInner {
    next_id: u64,
    entries: HashMap<u64, TerminalEngineState>,
}

struct TerminalEngineState {
    grid: TerminalGrid,
    size: u16,
    /// Normal 模式经 Helix keymap 解析时的待决前缀键（如 `g` / `space`）。
    pending_keys: Vec<helix_view::input::KeyEvent>,
    /// 键盘可视选区是否激活（与鼠标本地选区共用 `sel`）。
    keyboard_selecting: bool,
    /// 本地选区（鼠标拖选 / Normal 键盘 `v` 选择）
    sel: Option<TermSelection>,
}

impl TerminalEngineState {
    fn new(rows: u16, cols: u16, size: u16) -> Self {
        Self {
            grid: TerminalGrid::new(rows, cols),
            size,
            pending_keys: Vec::new(),
            keyboard_selecting: false,
            sel: None,
        }
    }

    fn clear_terminal_selection(&mut self) {
        self.sel = None;
        self.keyboard_selecting = false;
    }

    fn clear_pending_and_selection(&mut self) {
        self.pending_keys.clear();
        self.clear_terminal_selection();
    }

    fn start_keyboard_selection(&mut self) {
        let cell = self.grid.current_abs_cell();
        self.sel = Some(TermSelection {
            anchor: cell,
            cursor: cell,
        });
        self.keyboard_selecting = true;
    }

    fn ensure_selection_visible(&mut self, line: i32) {
        let rows = self.grid.rows() as i32;
        let off = self.grid.scroll_offset() as i32;
        let row = line + off;
        if row < 0 || row >= rows {
            let want = (-line).clamp(0, self.grid.scrollback_len() as i32);
            self.grid.set_scroll_offset(want as usize);
        }
    }

    fn move_selection_to(&mut self, line: i32, col: usize) {
        let Some(sel) = self.sel else { return };
        let cell = self.grid.clamp_cell(line, col);
        self.sel = Some(TermSelection {
            anchor: sel.anchor,
            cursor: cell,
        });
        self.ensure_selection_visible(cell.0);
    }

    fn move_selection_by(&mut self, dline: i32, dcol: i32) {
        let Some(sel) = self.sel else { return };
        let max_col = self.grid.cols().saturating_sub(1) as i32;
        let line = sel.cursor.0.saturating_add(dline);
        let col = (sel.cursor.1 as i32 + dcol).clamp(0, max_col) as usize;
        self.move_selection_to(line, col);
    }

    fn selection_line_start(&mut self) {
        let Some(sel) = self.sel else { return };
        self.move_selection_to(sel.cursor.0, 0);
    }

    fn selection_line_end(&mut self) {
        let Some(sel) = self.sel else { return };
        let col = self.grid.cols().saturating_sub(1) as usize;
        self.move_selection_to(sel.cursor.0, col);
    }

    fn selection_top(&mut self) {
        let (lo, _) = self.grid.line_bounds();
        let col = self.sel.map_or(0, |sel| sel.cursor.1);
        self.move_selection_to(lo, col);
    }

    fn selection_bottom(&mut self) {
        let (_, hi) = self.grid.line_bounds();
        let col = self.sel.map_or(0, |sel| sel.cursor.1);
        self.move_selection_to(hi, col);
    }

    fn yank_text(&self) -> String {
        if self.keyboard_selecting {
            if let Some(sel) = self.sel.as_ref() {
                return self.grid.selection_text(sel);
            }
        }
        self.grid.visible_text()
    }
}

impl TerminalEngineCache {
    fn insert(&self, state: TerminalEngineState) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.next_id = inner.next_id.saturating_add(1).max(1);
        let id = inner.next_id;
        inner.entries.insert(id, state);
        id
    }

    fn take(&self, id: u64) -> Option<TerminalEngineState> {
        self.inner.borrow_mut().entries.remove(&id)
    }

    fn remove(&self, id: u64) {
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.entries.remove(&id);
        }
    }

    fn with_state<R>(&self, id: u64, f: impl FnOnce(&TerminalEngineState) -> R) -> R {
        let inner = self.inner.borrow();
        match inner.entries.get(&id) {
            Some(state) => f(state),
            None => f(&TerminalEngineState::new(24, 80, 80)),
        }
    }

    fn with_state_mut<R>(&self, id: u64, f: impl FnOnce(&mut TerminalEngineState) -> R) -> R {
        let mut inner = self.inner.borrow_mut();
        match inner.entries.get_mut(&id) {
            Some(state) => f(state),
            None => f(&mut TerminalEngineState::new(24, 80, 80)),
        }
    }
}

pub struct PluginTerminal {
    /// find_id 路由用的静态 id（每实例 Box::leak，组件生命周期同层）
    id: &'static str,
    view_id: u64,
    pty_id: u64,
    /// 会话级引擎状态句柄（`Editor` 扩展槽持有同一份）与实例 engine id。
    engine_cache: TerminalEngineCache,
    engine_id: u64,
    /// 会话级渲染尺寸缓存 id（见 `TerminalSizeCache`）；组件不保存尺寸状态。
    size_cache_id: u64,
    /// 标题条脏格 diff 渲染器(JS 视图层内容只重绘变化格)
    /// 创建该终端的插件属主（用于隐藏内容描述符关联 provider）。
    owner: Option<String>,
    /// 启动命令文本（选择器展示用）。
    cmd: String,
    /// 工作目录（选择器展示用）。
    cwd: Option<String>,
    /// 复用键（如 DAP `"dap"`）。
    reuse_key: Option<String>,
    /// 进程退出码（None = 运行中）。
    exit_code: Option<i32>,
    /// 本会话宿主态句柄（构造时捕获；Drop/渲染/键入都用显式宿主态）
    host_state: Option<std::rc::Rc<helix_js::host::HostState>>,
}

impl PluginTerminal {
    pub fn new(view_id: u64, pty_id: u64, size: u16) -> Self {
        let id: &'static str = Box::leak(format!("plugin-terminal-{view_id}").into_boxed_str());
        let cols = size.max(1);
        let engine_cache = TerminalEngineCache::default();
        let engine_id = engine_cache.insert(TerminalEngineState::new(24, cols, size));
        Self {
            id,
            view_id,
            pty_id,
            engine_cache,
            engine_id,
            size_cache_id: 0,
            owner: None,
            cmd: String::new(),
            cwd: None,
            reuse_key: None,
            exit_code: None,
            host_state: None,
        }
    }

    /// 绑定会话级终端引擎状态缓存（由 `Editor` 扩展槽持有；组件只保存 cache id 与句柄）。
    pub(crate) fn with_session_cache(mut self, editor: &helix_view::Editor) -> Self {
        let cache = editor.with_extension::<TerminalEngineCache, _>(|cache| cache.clone());
        let state = self
            .engine_cache
            .take(self.engine_id)
            .unwrap_or_else(|| TerminalEngineState::new(24, 80, 80));
        self.engine_id = cache.insert(state);
        self.engine_cache = cache;
        self
    }

    fn engine_state<R>(&self, f: impl FnOnce(&TerminalEngineState) -> R) -> R {
        self.engine_cache.with_state(self.engine_id, f)
    }

    fn engine_state_mut<R>(&mut self, f: impl FnOnce(&mut TerminalEngineState) -> R) -> R {
        self.engine_cache.with_state_mut(self.engine_id, f)
    }

    fn engine_mode(&self) -> ModeBits {
        self.engine_state(|state| state.grid.engine_mode())
    }

    /// 绑定本会话宿主态句柄（构造期捕获，供无 Context 的 Drop 与 feed 使用）。
    pub fn with_host_state(mut self, st: Option<std::rc::Rc<helix_js::host::HostState>>) -> Self {
        self.host_state = st;
        self
    }

    /// 标记插件属主：只影响内容持久化匹配，不改变终端行为。
    pub fn with_owner(mut self, owner: Option<String>) -> Self {
        self.owner = owner;
        self
    }

    /// 记录启动命令（终端选择器展示用）。
    pub fn with_cmd(mut self, cmd: impl Into<String>) -> Self {
        self.cmd = cmd.into();
        self
    }

    /// 记录工作目录（终端选择器展示用）。
    pub fn with_cwd(mut self, cwd: Option<String>) -> Self {
        self.cwd = cwd;
        self
    }

    /// 记录复用键（如 DAP `"dap"`）。
    pub fn with_reuse_key(mut self, reuse_key: Option<String>) -> Self {
        self.reuse_key = reuse_key;
        self
    }

    pub(crate) fn set_size(&mut self, size: u16) {
        self.engine_state_mut(|state| state.size = size.max(1));
    }

    pub(crate) fn clear(&mut self) {
        self.engine_state_mut(|state| {
            state.grid.clear();
            state.sel = None; // 内容没了，选区也不再指着文字
            state.keyboard_selecting = false;
        });
    }

    pub fn view_id(&self) -> u64 {
        self.view_id
    }

    pub fn pty_id(&self) -> u64 {
        self.pty_id
    }

    pub fn cmd(&self) -> &str {
        &self.cmd
    }

    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    pub fn reuse_key(&self) -> Option<&str> {
        self.reuse_key.as_deref()
    }

    /// 清除复用键（detach 后保留终端继续运行，但不再被下一次调试会话复用/替换）。
    pub(crate) fn clear_reuse_key(&mut self) {
        self.reuse_key = None;
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    /// 引擎收到的 OSC 标题（可能为空串）。
    pub fn title_text(&self) -> String {
        self.engine_state(|state| state.grid.title())
    }

    /// 运行状态文本：`running` 或 `exited N`。
    pub fn status_text(&self) -> String {
        match self.exit_code {
            Some(code) => format!("exited {code}"),
            None => "running".to_string(),
        }
    }

    pub(crate) fn set_exit_code(&mut self, code: i32) {
        self.exit_code = Some(code);
    }

    /// 按行滚动回看(正值向上滚入历史,负值回底;Scroll 模式用)
    pub fn scroll_by(&mut self, lines: i32) {
        self.engine_state_mut(|state| {
            if lines >= 0 {
                state.grid.scroll_up_view(lines as usize);
            } else {
                state.grid.scroll_down_view((-lines) as usize);
            }
        });
    }

    pub(crate) fn scroll_page(&mut self, up: bool) {
        self.engine_state_mut(|state| {
            let n = state.grid.rows().max(1) as usize;
            if up {
                state.grid.scroll_up_view(n);
            } else {
                state.grid.scroll_down_view(n);
            }
        });
    }

    fn scroll_half_page(&mut self, up: bool) {
        self.engine_state_mut(|state| {
            let n = (state.grid.rows().max(1) / 2).max(1) as usize;
            if up {
                state.grid.scroll_up_view(n);
            } else {
                state.grid.scroll_down_view(n);
            }
        });
    }

    pub(crate) fn scroll_top(&mut self) {
        self.engine_state_mut(|state| {
            let top = state.grid.scrollback_len();
            state.grid.set_scroll_offset(top);
        });
    }

    pub(crate) fn scroll_bottom(&mut self) {
        self.engine_state_mut(|state| state.grid.set_scroll_offset(0));
    }

    pub(crate) fn yank_visible_text(&self) -> String {
        self.engine_state(|state| state.yank_text())
    }

    fn clear_terminal_selection(&mut self) {
        self.engine_state_mut(|state| state.clear_terminal_selection());
    }

    fn clear_pending_and_selection(&mut self) {
        self.engine_state_mut(|state| state.clear_pending_and_selection());
    }

    fn start_keyboard_selection(&mut self) {
        self.engine_state_mut(|state| state.start_keyboard_selection());
    }

    fn move_selection_by(&mut self, dline: i32, dcol: i32) {
        self.engine_state_mut(|state| state.move_selection_by(dline, dcol));
    }

    fn selection_line_start(&mut self) {
        self.engine_state_mut(|state| state.selection_line_start());
    }

    fn selection_line_end(&mut self) {
        self.engine_state_mut(|state| state.selection_line_end());
    }

    fn selection_top(&mut self) {
        self.engine_state_mut(|state| state.selection_top());
    }

    fn selection_bottom(&mut self) {
        self.engine_state_mut(|state| state.selection_bottom());
    }

    fn take_pending_keys(&mut self) -> Vec<helix_view::input::KeyEvent> {
        self.engine_state_mut(|state| std::mem::take(&mut state.pending_keys))
    }

    fn set_pending_keys(&mut self, keys: Vec<helix_view::input::KeyEvent>) {
        self.engine_state_mut(|state| state.pending_keys = keys);
    }

    fn keyboard_selecting(&self) -> bool {
        self.engine_state(|state| state.keyboard_selecting)
    }

    fn apply_mode(&mut self, cx: &mut Context, mode: Mode) {
        if cx.editor.mode() == mode {
            return;
        }
        cx.editor.mode = mode;
        let name = match mode {
            Mode::Insert => "insert",
            Mode::Select => "select",
            Mode::Normal => "normal",
        };
        crate::commands::typed::emit_plugin_event_with(
            cx.js.as_deref_mut(),
            cx.editor,
            "mode-change",
            Some(name),
        );
    }

    /// 清空脏格 diff 状态(测试向不同 surface 渲染时需要重置)
    pub(crate) fn reset_render_state(&mut self) {}

    /// 把一块 PTY 输出喂进网格（TermFeed 请求路由到此处）
    /// ⚠️ 本函数里会发 `term-title`;调用方是 `job::dispatch_blocking` 的 Send 闭包
    /// (TermFeed 臂)⇒ 拿不到 `&mut JsHost`(宿主 !Send)⇒ 该事件永久走 legacy 隐式解析。
    pub fn feed(&mut self, chunk: &str) {
        let title = self.engine_state_mut(|state| {
            state.grid.feed(chunk.as_bytes());
            state.grid.take_title()
        });
        let st = self.host_state.clone();
        if let Some(title) = title {
            if let Some(st) = st.as_deref() {
                helix_js::emit_term_title_in(st, self.pty_id, &title);
            }
        }
        // 引擎对 DA/DSR/OSC 查询的答复必须写回 pty(引擎不自己写):
        // 不接的话,那些“先问终端再决定”的 TUI 会一直等回包
        let replies = self.engine_state_mut(|state| state.grid.take_replies());
        if !replies.is_empty() {
            if let Some(st) = st.as_deref() {
                let _ =
                    helix_js::term_write_with(st, self.pty_id, &String::from_utf8_lossy(&replies));
            }
        }
    }

    /// 粘贴给 pty 的载荷:应用开了括号粘贴(2004)就包上 \e[200~ … \e[201~
    fn paste_payload(&self, contents: &str) -> String {
        if self.engine_mode().contains(ModeBits::BRACKETED_PASTE) {
            format!("\x1b[200~{contents}\x1b[201~")
        } else {
            contents.to_string()
        }
    }

    /// 把鼠标事件编码成发给 pty 的 CSI 序列。
    ///
    /// 应用未开鼠标上报、该模式不报告此类事件、或坐标超出编码范围时返回 `None`
    /// (调用方回退到本地滚动回看)。坐标从屏幕坐标换算成 pane 内 1-based。
    fn mouse_report(&self, mouse: &helix_view::input::MouseEvent, area: Rect) -> Option<String> {
        use helix_view::input::{KeyModifiers, MouseEventKind};

        let mode = self.engine_mode();
        if !mode.intersects(ModeBits::MOUSE_MODE) {
            return None;
        }
        if mouse.column < area.x
            || mouse.row < area.y
            || mouse.column >= area.x + area.width
            || mouse.row >= area.y + area.height
        {
            return None;
        }
        let col = mouse.column - area.x + 1;
        let row = mouse.row - area.y + 1;

        // 按钮码:0 左 / 1 中 / 2 右;3 = 释放(X10);拖动 +32;无按钮移动 35;滚轮 64..67
        let (code, release) = match mouse.kind {
            MouseEventKind::Down(b) => (btn_code(b), false),
            MouseEventKind::Up(_) => (3, true),
            MouseEventKind::Drag(b) => (btn_code(b) + 32, false),
            MouseEventKind::Moved => (35, false),
            MouseEventKind::ScrollUp => (64, false),
            MouseEventKind::ScrollDown => (65, false),
            MouseEventKind::ScrollLeft => (66, false),
            MouseEventKind::ScrollRight => (67, false),
        };

        // 该模式是否报告「移动」类事件:1002 只报按住拖动,1003 报全部移动
        match mouse.kind {
            MouseEventKind::Drag(_) if mode.contains(ModeBits::MOUSE_DRAG) => {}
            MouseEventKind::Drag(_) | MouseEventKind::Moved
                if mode.contains(ModeBits::MOUSE_MOTION) => {}
            MouseEventKind::Drag(_) | MouseEventKind::Moved => return None,
            _ => {}
        }

        let mut code = code;
        if mouse.modifiers.contains(KeyModifiers::SHIFT) {
            code += 4;
        }
        if mouse.modifiers.contains(KeyModifiers::ALT) {
            code += 8;
        }
        if mouse.modifiers.contains(KeyModifiers::CONTROL) {
            code += 16;
        }

        if mode.contains(ModeBits::SGR_MOUSE) {
            // 1006:十进制、分号分隔、大坐标无上限;释放用 'm'
            let end = if release { 'm' } else { 'M' };
            return Some(format!("\x1b[<{code};{col};{row}{end}"));
        }

        // X10 风格:ESC [ M + 单字节码位(1005 用 UTF-8 编,否则必须落在 ASCII 内)
        let utf8 = mode.contains(ModeBits::UTF8_MOUSE);
        let mut out = String::from("\x1b[M");
        push_x10(&mut out, 32 + code, utf8)?;
        push_x10(&mut out, 32 + col, utf8)?;
        push_x10(&mut out, 32 + row, utf8)?;
        Some(out)
    }

    /// 全部内容纯文本（scrollback + 屏幕；term-save 导出用）
    pub(crate) fn full_text(&self) -> String {
        self.engine_state(|state| state.grid.full_text())
    }

    /// 鼠标：**本地选择优先**（Shift 强制本地 / 应用未开鼠标上报时也走本地），
    /// 否则把事件编成 CSI 上报给 pty；滚轮回退到本地回看。
    ///
    /// 为什么要 Shift 优先：vim/htop 这类应用一开 `?1000h` 就把鼠标全吃走了，
    /// 不给一个“抢回本地选择”的键就只能右键系统菜单。这也是 tmux/zellij/xterm 的约定。
    fn on_mouse(
        &mut self,
        mouse: &helix_view::input::MouseEvent,
        grid_area: Rect,
        host_state: Option<&helix_js::host::HostState>,
    ) -> EventResult {
        use helix_view::input::{KeyModifiers, MouseEventKind};
        let report = self.mouse_report(mouse, grid_area);
        let force_local = mouse.modifiers.contains(KeyModifiers::SHIFT);
        if force_local || report.is_none() {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    self.engine_state_mut(|state| state.grid.scroll_up_view(3));
                    return EventResult::Consumed(None);
                }
                MouseEventKind::ScrollDown => {
                    self.engine_state_mut(|state| state.grid.scroll_down_view(3));
                    return EventResult::Consumed(None);
                }
                MouseEventKind::Down(_) | MouseEventKind::Drag(_) | MouseEventKind::Up(_) => {
                    if let Some(r) = self.local_select(mouse, grid_area) {
                        return r;
                    }
                }
                _ => {}
            }
            if force_local {
                return EventResult::Consumed(None);
            }
        }
        match report {
            Some(report) => {
                if let Some(st) = host_state {
                    let _ = helix_js::term_write_with(st, self.pty_id, &report);
                }
                EventResult::Consumed(None)
            }
            None => EventResult::Ignored(None),
        }
    }

    /// 终端内的本地选择：Down 起锚、Drag 伸到、Up 复制。
    /// 高亮在 Up 后**保留**（能看到到底复制了什么），下次点击/按键时清除。
    /// 返回 `None` = 这次事件不归本地选择（没选区或单击），让调用方继续往下走。
    fn local_select(
        &mut self,
        mouse: &helix_view::input::MouseEvent,
        area: Rect,
    ) -> Option<EventResult> {
        use helix_view::input::{MouseButton, MouseEventKind};
        if area.width == 0 || area.height == 0 {
            return None;
        }
        // 拖到 pane 外也继续选：夹进内容区（不靠事件坐标合法性）
        let row = mouse
            .row
            .saturating_sub(area.y)
            .min(area.height.saturating_sub(1));
        let col = mouse
            .column
            .saturating_sub(area.x)
            .min(area.width.saturating_sub(1));
        let copied = self.engine_state_mut(|state| {
            let cell = state.grid.cell_pos(row, col);
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    state.keyboard_selecting = false;
                    state.sel = Some(TermSelection {
                        anchor: cell,
                        cursor: cell,
                    });
                    Some(None)
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    let sel = state.sel.as_mut()?;
                    sel.cursor = cell;
                    Some(None)
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    let sel = state.sel?;
                    if sel.is_point() {
                        state.sel = None; // 单击：不复制，也不吞事件
                        return None;
                    }
                    let text = state.grid.selection_text(&sel);
                    if text.trim().is_empty() {
                        state.sel = None; // 白空格选区：不往寄存器里塞空格
                        return None;
                    }
                    Some(Some(text))
                }
                _ => None,
            }
        });
        match copied? {
            None => Some(EventResult::Consumed(None)),
            Some(text) => Some(EventResult::Consumed(Some(Box::new(
                move |_compositor, cx| {
                    let values = vec![text.clone()];
                    let _ = cx.editor.registers.write('"', values.clone());
                    let _ = cx.editor.registers.write('+', values);
                    cx.editor.set_status(format!(
                        "终端选区已复制：{} 行 / {} 字符（p 粘贴）",
                        text.lines().count().max(1),
                        text.chars().count()
                    ));
                },
            )))),
        }
    }

    /// 把选区画成高亮（只换底色，保留终端自己的前景色）
    fn paint_selection(&self, area: Rect, surface: &mut Surface, theme: &helix_view::theme::Theme) {
        let (sel, off) = self.engine_state(|state| (state.sel, state.grid.scroll_offset() as i32));
        let Some(sel) = sel else { return };
        let bg = theme
            .get("ui.selection")
            .bg
            .or_else(|| theme.get("ui.cursor").bg);
        let (start, end) = sel.normalized();
        let last_col = (area.width as usize).saturating_sub(1);
        for line in start.0..=end.0 {
            let row = line + off;
            if row < 0 || row >= area.height as i32 {
                continue;
            }
            let (c0, c1) = if start.0 == end.0 {
                (start.1, end.1)
            } else if line == start.0 {
                (start.1, last_col)
            } else if line == end.0 {
                (0, end.1)
            } else {
                (0, last_col)
            };
            for col in c0..=c1.min(last_col) {
                if let Some(cell) = surface.get_mut(area.x + col as u16, area.y + row as u16) {
                    match bg {
                        Some(c) => {
                            let mut st = cell.style();
                            st.bg = Some(c);
                            cell.set_style(st);
                        }
                        None => {
                            let mut st = cell.style();
                            st.add_modifier |= Modifier::REVERSED;
                            cell.set_style(st);
                        }
                    }
                }
            }
        }
    }

    /// 粘贴：Insert 模式写给 pty；Normal 模式消费但不写入终端或隐藏文档。
    fn on_paste(
        &mut self,
        contents: &str,
        mode: Mode,
        host_state: Option<&helix_js::host::HostState>,
    ) -> EventResult {
        if mode != Mode::Insert {
            return EventResult::Consumed(None);
        }
        let payload = self.paste_payload(contents);
        if let Some(st) = host_state {
            let _ = helix_js::term_write_with(st, self.pty_id, &payload);
        }
        EventResult::Consumed(None)
    }

    /// 按键总入口：使用 Helix 的 Normal/Insert 模态语义。
    fn on_key(&mut self, key: &helix_view::input::KeyEvent, cx: &mut Context) -> EventResult {
        use helix_view::input::{KeyCode, KeyModifiers};
        let host_state = self.host_state.clone().or_else(|| cx.session_state());
        let st = host_state.as_deref();
        let mode = cx.editor.mode();
        if key.code == KeyCode::Esc {
            self.clear_pending_and_selection();
            if mode == Mode::Insert {
                self.apply_mode(cx, Mode::Normal);
            }
            return EventResult::Consumed(None);
        }
        if mode == Mode::Insert {
            self.clear_pending_and_selection();
            return self.insert_mode_key(key, st);
        }
        let plain = !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        if plain && key.code == KeyCode::Char(':') {
            // 让事件冒泡到编辑器叶子，由 Helix normal keymap 打开 `:` 提示符。
            self.engine_state_mut(|state| state.pending_keys.clear());
            return EventResult::Ignored(None);
        }
        if !self.keyboard_selecting() {
            // 鼠标本地选区在按键后清除；键盘选区由 normal keymap 回调维护。
            self.engine_state_mut(|state| state.sel = None);
        }
        let key = *key;
        EventResult::Consumed(Some(Box::new(move |compositor, cx| {
            handle_terminal_normal_key(compositor, cx, key);
        })))
    }

    /// 终端 Insert 模式：`Esc` 已由 handle_esc/on_key 切到 Normal；其余键直通 pty。
    fn insert_mode_key(
        &mut self,
        key: &helix_view::input::KeyEvent,
        host_state: Option<&helix_js::host::HostState>,
    ) -> EventResult {
        if let Some(bytes) = key_to_term_bytes(key, self.engine_mode()) {
            if let Some(st) = host_state {
                let _ = helix_js::term_write_with(st, self.pty_id, &bytes);
            }
        }
        EventResult::Consumed(None)
    }
}

fn parse_terminal_count(args: Option<&str>, default: usize) -> usize {
    args.and_then(|raw| raw.trim().parse::<usize>().ok())
        .unwrap_or(default)
}

/// Normal 键经 Helix Normal keymap 解析后映射到终端只读动作。
fn execute_terminal_mapped(
    compositor: &mut Compositor,
    cx: &mut Context,
    command: &crate::commands::MappableCommand,
) {
    use crate::commands::MappableCommand;
    let (name, args) = match command {
        MappableCommand::Typable { name, args, .. } => (name.as_str(), Some(args.as_str())),
        MappableCommand::Static { name, .. } => (*name, None),
        MappableCommand::Macro { .. } => return,
    };
    match name {
        "term-scroll-up" => {
            let n = parse_terminal_count(args, 1).min(i32::MAX as usize) as i32;
            compositor.with_active_terminal_mut(|term| term.scroll_by(n));
            return;
        }
        "term-scroll-down" => {
            let n = parse_terminal_count(args, 1).min(i32::MAX as usize) as i32;
            compositor.with_active_terminal_mut(|term| term.scroll_by(-n));
            return;
        }
        "term-scroll-page-up" => {
            compositor.with_active_terminal_mut(|term| term.scroll_page(true));
            return;
        }
        "term-scroll-page-down" => {
            compositor.with_active_terminal_mut(|term| term.scroll_page(false));
            return;
        }
        "term-scroll-top" => {
            compositor.with_active_terminal_mut(|term| term.scroll_top());
            return;
        }
        "term-scroll-bottom" => {
            compositor.with_active_terminal_mut(|term| term.scroll_bottom());
            return;
        }
        "term-yank" | "yank" => {
            let Some(text) = compositor.with_active_terminal_mut(|term| {
                let text = term.yank_visible_text();
                term.clear_terminal_selection();
                text
            }) else {
                return;
            };
            let values = vec![text];
            let _ = cx.editor.registers.write('"', values.clone());
            let _ = cx.editor.registers.write('+', values);
            cx.editor.set_status("终端选区已复制（p 粘贴）");
            return;
        }
        _ => {}
    }
    let selecting = compositor
        .with_active_terminal_mut(|term| term.keyboard_selecting())
        .unwrap_or(false);
    if selecting {
        compositor.with_active_terminal_mut(|term| match name {
            "move_char_left" => term.move_selection_by(0, -1),
            "move_char_right" => term.move_selection_by(0, 1),
            "move_visual_line_down" | "move_line_down" => term.move_selection_by(1, 0),
            "move_visual_line_up" | "move_line_up" => term.move_selection_by(-1, 0),
            "goto_line_start" => term.selection_line_start(),
            "goto_line_end" => term.selection_line_end(),
            "goto_file_start" => term.selection_top(),
            "goto_line" | "goto_last_line" => term.selection_bottom(),
            "select_mode" => term.clear_terminal_selection(),
            "insert_mode" | "append_mode" => {
                term.clear_terminal_selection();
                term.apply_mode(cx, Mode::Insert);
            }
            _ => {}
        });
        return;
    }
    compositor.with_active_terminal_mut(|term| match name {
        "move_visual_line_down" => term.scroll_by(-1),
        "move_visual_line_up" => term.scroll_by(1),
        "page_down" => term.scroll_page(false),
        "page_up" => term.scroll_page(true),
        "page_cursor_half_down" => term.scroll_half_page(false),
        "page_cursor_half_up" => term.scroll_half_page(true),
        "goto_file_start" => term.scroll_top(),
        "goto_line" | "goto_last_line" => term.scroll_bottom(),
        "insert_mode" | "append_mode" => term.apply_mode(cx, Mode::Insert),
        "select_mode" => term.start_keyboard_selection(),
        _ => {}
    });
}

/// Normal 模式按键：用 `PluginTerminal::pending_keys` 解析活动键表；未识别命令消费不落入隐藏文档。
fn handle_terminal_normal_key(
    compositor: &mut Compositor,
    cx: &mut Context,
    key: helix_view::input::KeyEvent,
) {
    let Some(mut pending) = compositor.with_active_terminal_mut(|term| term.take_pending_keys())
    else {
        return;
    };
    let result = match compositor.find::<crate::ui::EditorView>() {
        Some(view) => view.keymaps.resolve_normal_with(&mut pending, key),
        None => {
            compositor.with_active_terminal_mut(|term| term.set_pending_keys(pending));
            return;
        }
    };
    match result {
        crate::keymap::KeymapResult::Pending(_) => {
            compositor.with_active_terminal_mut(|term| term.set_pending_keys(pending));
        }
        crate::keymap::KeymapResult::Matched(command) => {
            execute_terminal_mapped(compositor, cx, &command);
        }
        crate::keymap::KeymapResult::MatchedSequence(commands) => {
            for command in commands {
                execute_terminal_mapped(compositor, cx, &command);
            }
        }
        crate::keymap::KeymapResult::NotFound | crate::keymap::KeymapResult::Cancelled(_) => {}
    }
}

impl Drop for PluginTerminal {
    fn drop(&mut self) {
        // 关闭面板（Esc/层移除）→ 杀 pty；未知 id（已退出）静默
        //
        // `host_state` 在创建组件的 job 闭包内捕获并随组件保存，`Send` 闭包本身
        // 不携带 `Rc<HostState>`；清理时直接使用这份显式状态，不查全局宿主。
        if let Some(st) = self.host_state.as_deref() {
            let _ = helix_js::term_kill_with(st, self.pty_id);
            helix_js::unregister_component_state(st, self.view_id);
        }
        self.engine_cache.remove(self.engine_id);
    }
}

impl Displayable for PluginTerminal {
    fn kind(&self) -> ContentKind {
        ContentKind::Terminal
    }

    fn title(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Owned(self.engine_state(|state| state.grid.title()))
    }

    fn capabilities(&self) -> ContentCaps {
        ContentCaps::SCROLLABLE | ContentCaps::CLOSABLE
    }

    fn owner(&self) -> Option<String> {
        self.owner.clone()
    }

    fn close(&mut self, _reason: CloseReason) -> CloseOutcome {
        CloseOutcome::Destroy
    }
}

impl Component for PluginTerminal {
    fn as_displayable(&self) -> Option<&dyn Displayable> {
        Some(self)
    }

    fn as_displayable_mut(&mut self) -> Option<&mut dyn Displayable> {
        Some(self)
    }

    fn is_input_layer(&self) -> bool {
        false
    }

    fn handle_esc(
        &mut self,
        _key: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        self.clear_pending_and_selection();
        if cx.editor.mode() == Mode::Insert {
            self.apply_mode(cx, Mode::Normal);
        }
        Some(EventResult::Consumed(None))
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, cx: &mut Context) -> EventResult {
        if let Event::Mouse(mouse) = event {
            self.engine_state_mut(|state| state.pending_keys.clear());
            let st = self.host_state.clone().or_else(|| cx.session_state());
            return self.on_mouse(mouse, area, st.as_deref());
        }
        self.handle_event(event, cx)
    }

    fn handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        match event {
            Event::Mouse(_) => EventResult::Ignored(None),
            Event::Paste(contents) => {
                let st = self.host_state.clone().or_else(|| cx.session_state());
                self.on_paste(contents, cx.editor.mode(), st.as_deref())
            }
            Event::Key(key) => {
                if let Some(result) = crate::compositor::dispatch_scene_focus_key(self, event, cx) {
                    return result;
                }
                self.on_key(key, cx)
            }
            _ => EventResult::Ignored(None),
        }
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        // OSC 52:引擎收到的剪贴板写入请求在此落地(只有 render 拿得到 editor)。
        // 走 registers.write 而不是直接碰 config 里的 provider:选区语义与 helix 一致。
        let clipboard = self.engine_state_mut(|state| state.grid.take_clipboard());
        for (reg, text) in clipboard {
            let _ = cx.editor.registers.write(reg, vec![text]);
        }
        if area.width == 0 || area.height == 0 {
            return;
        }
        // 组件状态快照 → get_component_state(view_id)(JS 视图层读)
        let (title, scroll_offset) =
            self.engine_state(|state| (state.grid.title(), state.grid.scroll_offset()));
        let snap = serde_json::json!({
            "mode": match cx.editor.mode() {
                Mode::Insert => "insert",
                Mode::Select => "select",
                Mode::Normal => "normal",
            },
            "title": title,
            "scroll_offset": scroll_offset,
        })
        .to_string();
        if self.host_state.is_none() {
            self.host_state = cx.session_state();
        }
        let host_state = self.host_state.clone().or_else(|| cx.session_state());
        // 显式取态(没有宿主就没人读这个快照)
        if let Some(st) = host_state.as_deref() {
            helix_js::register_component_state(st, self.view_id, move |_| snap.clone());
        }
        let grid_area = area;
        let rows = grid_area.height.max(1);
        let cols = grid_area.width.max(1);
        if self.size_cache_id == 0 {
            self.size_cache_id = cx
                .editor
                .with_extension::<TerminalSizeCache, _>(|cache| cache.alloc_id());
        }
        let last_size = cx
            .editor
            .with_extension::<TerminalSizeCache, _>(|cache| cache.get(self.size_cache_id));
        // 尺寸变化 → TIOCSWINSZ + 网格 resize（首帧无缓存项也会触发）
        if last_size != Some((rows, cols)) {
            if let Some(st) = host_state.as_deref() {
                #[cfg(unix)]
                let _ = helix_js::term_resize_with(st, self.pty_id, rows, cols);
                helix_js::emit_term_resize_in(st, self.pty_id, rows, cols);
            }
            self.engine_state_mut(|state| state.grid.resize(rows, cols));
            cx.editor.with_extension::<TerminalSizeCache, _>(|cache| {
                cache.put(self.size_cache_id, (rows, cols))
            });
        }
        self.engine_state(|state| state.grid.render(grid_area, surface));
        // 本地鼠标选区高亮（画在网格之上、光标之下：光标那块依旧反色可见）
        self.paint_selection(grid_area, surface, &cx.editor.theme);
        // 终端光标：Insert 模式在网格光标处画反色块(主题 ui.cursor)；Normal 模式隐藏(滚动查看)
        if cx.editor.mode() == Mode::Insert {
            let (row, col) = self.engine_state(|state| state.grid.cursor());
            if row < grid_area.height && col < grid_area.width {
                if let Some(cell) = surface.get_mut(grid_area.x + col, grid_area.y + row) {
                    cell.set_style(cx.editor.theme.get("ui.cursor"));
                }
            }
        }
    }

    fn id(&self) -> Option<&'static str> {
        Some(self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(rows: u16, cols: u16) -> TerminalGrid {
        TerminalGrid::new(rows, cols)
    }

    fn line_text(g: &TerminalGrid, row: u16) -> String {
        (0..g.cols()).map(|c| g.cell(row, c).unwrap().ch).collect()
    }

    fn cell_at(g: &TerminalGrid, row: u16, col: u16) -> TerminalCell {
        g.cell(row, col).unwrap()
    }

    #[test]
    fn wide_chars_occupy_two_cells() {
        // CJK 宽字符：主格 width=2，下一格占位 width=0；render 跳过占位格
        let mut g = grid(1, 6);
        g.feed("中".as_bytes());
        let main = cell_at(&g, 0, 0);
        assert_eq!(main.ch, '中');
        assert_eq!(main.width, 2, "宽字符主格 width=2");
        let place = cell_at(&g, 0, 1);
        assert_eq!(place.width, 0, "宽字符占位格 width=0");
        assert_eq!(g.cursor(), (0, 2), "宽字符占 2 列光标");
        // 后续普通字符接着写
        g.feed(b"ab");
        assert_eq!(cell_at(&g, 0, 2).ch, 'a');
        assert_eq!(cell_at(&g, 0, 3).ch, 'b');
        // 清屏重置 width
        g.clear();
        assert_eq!(cell_at(&g, 0, 0).width, 1, "清屏后 width 重置");
        // 行尾宽字符：占位格丢弃，置延迟 wrap（下一字符换行）
        let mut g2 = grid(2, 3);
        g2.feed("abc".as_bytes()); // 光标到末列 (0,3)
        g2.feed("中".as_bytes()); // wrap 到下一行再写（末列宽字符先 wrap）
        assert_eq!(g2.cursor(), (1, 2), "末列宽字符 wrap 后占 2 格");
    }

    #[test]
    fn selection_text_slices_rows_and_columns() {
        let mut g = grid(3, 20);
        g.feed(b"alpha beta\r\ngamma delta\r\nlast line");

        // 单行取列区间（末列包含）
        let one = TermSelection {
            anchor: (0, 0),
            cursor: (0, 4),
        };
        assert_eq!(g.selection_text(&one), "alpha");

        // 跨行：首行从起列、末行到止列
        let multi = TermSelection {
            anchor: (0, 6),
            cursor: (1, 4),
        };
        assert_eq!(g.selection_text(&multi), "beta\ngamma");

        // 反向拖（从下往上）与正向选中一样
        let rev = TermSelection {
            anchor: (1, 4),
            cursor: (0, 6),
        };
        assert_eq!(g.selection_text(&rev), g.selection_text(&multi));

        // 单击（起点=终点）也返回那一格
        let point = TermSelection {
            anchor: (2, 0),
            cursor: (2, 0),
        };
        assert_eq!(g.selection_text(&point), "l");

        // 宽字符：占位格跳过，不凭空多出空格
        let mut cjk = grid(1, 8);
        cjk.feed("中文ab".as_bytes());
        let sel = TermSelection {
            anchor: (0, 0),
            cursor: (0, 4),
        };
        assert_eq!(cjk.selection_text(&sel), "中文a");
    }

    #[test]
    fn selection_uses_absolute_lines_across_scrollback() {
        // 选区存绝对行 ⇒ 滚回/回底后仍指着同一批文字
        let mut g = grid(2, 8);
        g.feed(b"one\r\ntwo\r\nthree"); // "one" 进滚回
        assert_eq!(g.scrollback_len(), 1);
        g.scroll_up_view(1); // 视口上滚：屏幕第 0 行是历史里的 "one"
                             // 当前屏幕最上一行(原始坐标为负)就是滚回里的 "one"
        let sel = TermSelection {
            anchor: g.cell_pos(0, 0),
            cursor: g.cell_pos(0, 2),
        };
        assert_eq!(sel.anchor.0, -1, "绝对行含滚回（负 = 历史）");
        assert_eq!(g.selection_text(&sel), "one");
        // 回底→再上滚，绝对行不变
        g.set_scroll_offset(0);
        g.scroll_up_view(1);
        assert_eq!(g.selection_text(&sel), "one");
    }

    #[test]
    fn text_extraction_visible_and_full() {
        // 可视区/全量文本提取：scrollback + 屏幕、宽字符占位格跳过、行尾空白去除
        let mut g = grid(3, 6);
        g.feed(b"ab\r\ncd\r\nef\r\ngh"); // 3 行网格，4 次换行 → 1 行进滚回
        assert_eq!(g.scrollback_len(), 1);
        assert_eq!(
            g.visible_text(),
            "cd\nef\ngh\n",
            "可视区 = 活动区（滚回不显示）"
        );
        assert_eq!(
            g.full_text(),
            "ab\ncd\nef\ngh\n",
            "全量 = scrollback + 屏幕"
        );
        // 上滚 1 行：可视区显示滚回行 + 活动区前 2 行
        g.scroll_up_view(1);
        assert_eq!(g.visible_text(), "ab\ncd\nef\n", "滚动后可视区含滚回行");
        // 宽字符占位格跳过：不产生多余空格
        let mut g2 = grid(1, 6);
        g2.feed("中x".as_bytes());
        assert_eq!(g2.visible_text(), "中x\n", "宽字符占位格不产生空格");
    }

    #[test]
    fn scroll_view_offsets_render() {
        // 终端 normal 模式滚动缓冲：scroll_offset 让滚回行显示在顶部，活动区在底部
        let mut g = grid(2, 4);
        // 2 行网格，3 次 LF 后 2 行滚出（ab、ef），活动区剩 gh
        g.feed(b"ab\r\ncd\r\nef\r\ngh");
        assert_eq!(g.scrollback_len(), 2, "2 行滚回");
        assert!(g.has_scrollback());
        assert_eq!(g.scroll_offset(), 0);

        // 上滚 1 行：显示最后 1 行滚回（ef）+ 活动区第 0 行（gh）
        g.scroll_up_view(1);
        assert_eq!(g.scroll_offset(), 1);
        g.scroll_up_view(999); // clamp 到可用滚回
        assert_eq!(g.scroll_offset(), 2);

        // 回到底部
        g.set_scroll_offset(0);
        assert_eq!(g.scroll_offset(), 0);
        g.scroll_up_view(1);
        g.scroll_down_view(1);
        assert_eq!(g.scroll_offset(), 0);
    }

    #[test]
    fn key_to_term_bytes_ctrl_and_arrows() {
        use helix_view::input::{KeyCode, KeyEvent, KeyModifiers};
        let k = |code: KeyCode, ctrl: bool| KeyEvent {
            code,
            modifiers: if ctrl {
                KeyModifiers::CONTROL
            } else {
                KeyModifiers::NONE
            },
        };
        let kb = |code: KeyCode, ctrl: bool| key_to_term_bytes(&k(code, ctrl), ModeBits::empty());
        assert_eq!(kb(KeyCode::Char('c'), true).as_deref(), Some("\x03"), "C-c");
        assert_eq!(kb(KeyCode::Char('a'), true).as_deref(), Some("\x01"), "C-a");
        assert_eq!(kb(KeyCode::Char('x'), false).as_deref(), Some("x"));
        assert_eq!(kb(KeyCode::Up, false).as_deref(), Some("\x1b[A"), "上箭头");
        assert_eq!(
            kb(KeyCode::PageDown, false).as_deref(),
            Some("\x1b[6~"),
            "PageDown"
        );
        assert_eq!(kb(KeyCode::Home, false).as_deref(), Some("\x1b[H"), "Home");
        // C-\ 不在 key_to_term_bytes（handle_event 拦截）
        assert_eq!(kb(KeyCode::Char('\\'), true), None, "C-\\ 应被拦截");
    }

    #[test]
    fn feed_keeps_parser_state_across_chunks() {
        let mut g = grid(2, 8);
        // CSI 序列被块边界切开：parser 必须跨 feed 调用持久，否则 \x1b[3 状态丢失
        g.feed(b"\x1b[3");
        g.feed(b"2mX");
        // 完整序列 \x1b[32mX = 绿色；若每次 feed 新建 parser，SGR 参数丢失 → X 无色
        assert_eq!(
            cell_at(&g, 0, 0),
            TerminalCell {
                ch: 'X',
                fg: Some(Color::Green),
                bg: None,
                bold: false,
                width: 1,
                ..Default::default()
            }
        );
        assert_eq!(line_text(&g, 0), "X       ");
        // OSC/其他长序列同理：块边界切开的中间态不落地为可见字符
        g.feed(b"\x1b]0;ti");
        g.feed(b"tle\x07");
        assert_eq!(line_text(&g, 0), "X       "); // 标题文本未被当作内容打印
    }

    #[test]
    fn feed_print_and_wrap() {
        let mut g = grid(3, 5);
        g.feed(b"hello");
        assert_eq!(line_text(&g, 0), "hello");
        // 引擎(及 xterm)在末列用"待换行"标记:光标停在本列,下一个字符才换行
        assert_eq!(g.cursor(), (0, 4));
        // 行尾再写字符 → wrap 到下一行
        g.feed(b"X");
        assert_eq!(line_text(&g, 1), "X    ");
        assert_eq!(g.cursor(), (1, 1));
    }

    #[test]
    fn feed_newline_and_scroll() {
        let mut g = grid(2, 4);
        g.feed(b"ab\r\ncd");
        // 第 0 行 ab，光标在第 1 行第 2 列
        assert_eq!(line_text(&g, 0), "ab  ");
        assert_eq!(g.cursor(), (1, 2));
        // 底行再换行 → 整屏上滚：第 0 行进滚回，cd 到顶行，新空行在底
        g.feed(b"\r\nef");
        assert_eq!(line_text(&g, 0), "cd  ");
        assert_eq!(line_text(&g, 1), "ef  ");
        assert_eq!(g.scrollback_len(), 1);
    }

    #[test]
    fn csi_cursor_and_clear() {
        let mut g = grid(4, 6);
        g.feed(b"abcdef");
        // CUP 2;3（1-based）→ (1,2)
        g.feed(b"\x1b[2;3HX");
        assert_eq!(g.cursor(), (1, 3));
        // EL 0：清到行尾
        g.feed(b"\x1b[K");
        assert_eq!(line_text(&g, 1), "  X   ");
        // ED 2：清屏（光标不动）
        g.feed(b"\x1b[2J");
        assert_eq!(line_text(&g, 0), "      ");
        assert_eq!(g.cursor(), (1, 3));
        // CUU/CUF/CUB/CUD
        g.feed(b"\x1b[2A"); // 上 2 → (0,3)
        assert_eq!(g.cursor(), (0, 3));
        g.feed(b"\x1b[2C"); // 右 2 → (0,5)
        assert_eq!(g.cursor(), (0, 5));
        g.feed(b"\x1b[2D"); // 左 2 → (0,3)
        assert_eq!(g.cursor(), (0, 3));
        g.feed(b"\x1b[2B"); // 下 2 → (2,3)
        assert_eq!(g.cursor(), (2, 3));
        // 越界 clamp
        g.feed(b"\x1b[99A");
        assert_eq!(g.cursor(), (0, 3));
        g.feed(b"\x1b[99C");
        assert_eq!(g.cursor().1, g.cols() - 1);
    }

    #[test]
    fn sgr_colors_and_bold() {
        let mut g = grid(2, 12);
        // "red"(3) + "bold-green"(10) = 13 字符 → 第 13 个 wrap 到第 1 行
        g.feed(b"\x1b[31mred\x1b[1;32mbold-green\x1b[0mplain");
        assert_eq!(
            cell_at(&g, 0, 0),
            TerminalCell {
                ch: 'r',
                fg: Some(Color::Red),
                bg: None,
                bold: false,
                width: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            cell_at(&g, 0, 3),
            TerminalCell {
                ch: 'b',
                fg: Some(Color::Green),
                bg: None,
                bold: true,
                width: 1,
                ..Default::default()
            }
        );
        // 第 13 个字符（bold-green 的 n）wrap 到第 1 行
        assert_eq!(
            cell_at(&g, 1, 0),
            TerminalCell {
                ch: 'n',
                fg: Some(Color::Green),
                bg: None,
                bold: true,
                width: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            cell_at(&g, 1, 4),
            TerminalCell {
                ch: 'i',
                fg: None,
                bg: None,
                bold: false,
                width: 1,
                ..Default::default()
            }
        );
        // 256 色与真彩色
        g.feed(b"\x1b[38;5;42mX\x1b[48;2;1;2;3mY");
        assert_eq!(cell_at(&g, 1, 6).fg, Some(Color::Indexed(42)));
        assert_eq!(cell_at(&g, 1, 7).bg, Some(Color::Rgb(1, 2, 3)));
        // 默认前景/背景
        g.feed(b"\x1b[39;49mZ");
        assert_eq!(cell_at(&g, 1, 8).fg, None);
        assert_eq!(cell_at(&g, 1, 8).bg, None);
    }

    #[test]
    fn alt_screen_switch() {
        let mut g = grid(2, 4);
        g.feed(b"main");
        assert!(!g.in_alt());
        // 进入 alt screen：主屏清空，新内容在 alt 屏
        g.feed(b"\x1b[?1049h");
        assert!(g.in_alt());
        assert_eq!(line_text(&g, 0), "    ");
        // 真实 TUI 进 alt 后都会 home 光标;不 home 时会继承主屏的待换行标记
        // (见 alt_screen_inherits_pending_wrap)
        g.feed(b"\x1b[H");
        g.feed(b"alt!");
        assert_eq!(line_text(&g, 0), "alt!");
        // 退出:主屏恢复
        g.feed(b"\x1b[?1049l");
        assert!(!g.in_alt());
        assert_eq!(line_text(&g, 0), "main");
    }

    /// 进 alt screen 时光标(含"待换行"标记)被继承——xterm 与引擎同此行为。
    /// 主屏写满末列后进 alt,第一个字符会先换行。
    #[test]
    fn alt_screen_inherits_pending_wrap() {
        let mut g = grid(2, 4);
        g.feed(b"main"); // 写满首行 → 光标 (0,3) + 待换行
        g.feed(b"\x1b[?1049h");
        g.feed(b"a");
        assert_eq!(line_text(&g, 0), "    ");
        assert_eq!(line_text(&g, 1), "a   ");
    }

    #[test]
    fn alt_screen_resize_then_exit_no_panic() {
        let mut g = grid(3, 6);
        g.feed(b"main");
        // 进 alt：主屏 3×6 备份进 alt_saved
        g.feed(b"\x1b[?1049h");
        assert!(g.in_alt());
        g.feed(b"alt");
        // alt 中 resize（放大）：alt_saved 必须同步重排，否则 exit_alt 恢复旧尺寸 → 越界
        g.resize(4, 10);
        g.feed(b"!"); // 写字符不 panic
        g.feed(b"\x1b[?1049l"); // 退出：恢复重排后的主屏
        assert!(!g.in_alt());
        assert_eq!(line_text(&g, 0), "main      "); // 10 列：main 保留，其余空白
        assert_eq!(g.rows(), 4);
        // 缩小路径同样安全：再进 alt → 缩到 2×4 → 退出
        g.feed(b"\x1b[?1049h");
        g.resize(2, 4);
        g.feed(b"\x1b[?1049l");
        assert_eq!(line_text(&g, 0), "main");
        // "main" 恰好写满 4 列 → 光标带"待换行"标记,Z 换到下一行(不是覆盖 'n')
        g.feed(b"Z");
        assert_eq!(line_text(&g, 0), "main");
        assert_eq!(line_text(&g, 1), "Z   ");
    }

    /// 改尺寸走引擎 reflow:长行重排、字符不丢。
    /// 旧手写实现是截断销毁(`row.resize` 直接吐掉越出列的内容)——换引擎的主要收益之一。
    #[test]
    fn resize_reflows_and_conserves_text() {
        fn text_of(g: &TerminalGrid) -> String {
            g.full_text()
                .chars()
                .filter(|c| *c != '\n' && *c != ' ')
                .collect()
        }
        let mut g = grid(3, 5);
        g.feed(b"abcdefghijklmno"); // 15 字符 = 3×5
        assert_eq!(g.cursor(), (2, 4)); // 末列:待换行标记
        assert!(text_of(&g).ends_with("abcdefghijklmno"));

        // 缩到 2×4:重排成 4 行(4/4/4/3),可见区只显示最后 2 行,溢出的进历史
        g.resize(2, 4);
        assert_eq!(g.rows(), 2);
        let after = text_of(&g);
        assert!(
            after.ends_with("abcdefghijklmno"),
            "reflow 后 15 个字符必须全部存活(旧实现会只剩 8 个),实际: {after:?}"
        );

        // 放大回 4×8:行数生效,内容仍不丢
        g.resize(4, 8);
        assert_eq!(g.rows(), 4);
        let again = text_of(&g);
        assert!(again.ends_with("abcdefghijklmno"), "实际: {again:?}");
    }

    #[test]
    fn insert_delete_lines_and_scroll() {
        let mut g = grid(3, 4);
        g.feed(b"aaa\r\nbbb\r\nccc"); // 光标 (2,3)
                                      // IL 1（光标在底行）：底行 ccc 进滚回，光标行插入空行
        g.feed(b"\x1b[1L");
        assert_eq!(line_text(&g, 0), "aaa ");
        assert_eq!(line_text(&g, 1), "bbb ");
        assert_eq!(line_text(&g, 2), "    ");
        // IL 是"下滚":移出的底行被丢弃,不进历史(历史只在整屏上滚时增长)
        assert_eq!(g.scrollback_len(), 0);
        // 光标归位后 DL 1：删首行 aaa，内容上移，底行补空
        g.feed(b"\x1b[H\x1b[1M");
        assert_eq!(line_text(&g, 0), "bbb ");
        assert_eq!(line_text(&g, 2), "    ");
        // 造内容测 SU/SD：X/Y 覆盖 bbb 残余（正确行为：未清区域保留）
        g.feed(b"XY\r\nZ");
        assert_eq!(line_text(&g, 0), "XYb ");
        assert_eq!(line_text(&g, 1), "Z   ");
        // SU 1：顶行 XY 进滚回，整体上移，底行补空
        g.feed(b"\x1b[1S");
        assert_eq!(line_text(&g, 0), "Z   ");
        assert_eq!(line_text(&g, 2), "    ");
        // 历史 = DL 整屏上滚移出的 aaa(+1) + SU 移出的 XYb (+1)
        assert_eq!(g.scrollback_len(), 2);
        // SD 1：底行(空)进滚回，整体下移，顶行补空
        g.feed(b"\x1b[1T");
        assert_eq!(line_text(&g, 0), "    ");
        assert_eq!(line_text(&g, 1), "Z   ");
    }

    #[test]
    fn tab_and_backspace() {
        let mut g = grid(2, 8);
        g.feed(b"a\tb");
        // tab 到下一制表位;越过右边界时停在末列(xterm 同行为),不触发换行
        assert_eq!(line_text(&g, 0), "a      b");
        assert_eq!(line_text(&g, 1), "        ");
        assert_eq!(g.cursor(), (0, 7)); // 末列:待换行标记
        g.feed(b"\x08\x08");
        assert_eq!(g.cursor(), (0, 5));
    }

    // ── 写侧:鼠标上报 / 括号粘贴 / 查询回包 ──────────────────────────

    use helix_view::input::{KeyModifiers, MouseEventKind};

    fn test_area() -> Rect {
        Rect::new(10, 2, 70, 20)
    }

    trait MouseReportTestExt {
        fn mouse_report_t(&self, mouse: &helix_view::input::MouseEvent) -> Option<String>;
        fn on_mouse_t(
            &mut self,
            mouse: &helix_view::input::MouseEvent,
            host_state: Option<&helix_js::host::HostState>,
        ) -> EventResult;
    }

    impl MouseReportTestExt for PluginTerminal {
        fn mouse_report_t(&self, mouse: &helix_view::input::MouseEvent) -> Option<String> {
            self.mouse_report(mouse, test_area())
        }

        fn on_mouse_t(
            &mut self,
            mouse: &helix_view::input::MouseEvent,
            host_state: Option<&helix_js::host::HostState>,
        ) -> EventResult {
            self.on_mouse(mouse, test_area(), host_state)
        }
    }

    fn mouse_term(seq: &str) -> PluginTerminal {
        let mut t = PluginTerminal::new(0, 0, 80);
        t.feed(seq);
        t
    }

    /// 应用自己把鼠标吃走（`?1000h`）时，Shift 必须能把鼠标抢回本地选择。
    /// 不这样做，vim/htop 里就永远无法用鼠标选字（只能去右键系统菜单）。
    #[test]
    fn shift_click_forces_local_selection_over_app_mouse_mode() {
        use helix_view::input::{KeyModifiers, MouseButton};
        let mut t = mouse_term("");
        t.feed("\u{1b}[?1000h"); // vim/htop 的做法：打开鼠标上报
        assert!(
            t.mouse_report_t(&mouse_ev(MouseEventKind::Down(MouseButton::Left)))
                .is_some(),
            "前提：应用已要求鼠标上报"
        );

        // 普通点击：归 pty，不起本地选区
        t.on_mouse_t(&mouse_ev(MouseEventKind::Down(MouseButton::Left)), None);
        assert!(
            t.engine_state(|state| state.sel.is_none()),
            "应用要鼠标时，普通点击不该抢成本地选区"
        );

        // Shift 点击：抢回本地选区
        let mut ev = mouse_ev(MouseEventKind::Down(MouseButton::Left));
        ev.modifiers = KeyModifiers::SHIFT;
        t.on_mouse_t(&ev, None);
        assert!(
            t.engine_state(|state| state.sel.is_some()),
            "Shift 必须抢回本地选择（tmux/zellij 约定）"
        );
    }

    fn mouse_ev(kind: MouseEventKind) -> helix_view::input::MouseEvent {
        helix_view::input::MouseEvent {
            kind,
            column: 12, // -10 +1 = 3
            row: 5,     // -2  +1 = 4
            modifiers: KeyModifiers::empty(),
        }
    }

    #[test]
    fn mouse_report_sgr_press_release_wheel_drag() {
        use helix_view::input::MouseButton;
        let t = mouse_term("\x1b[?1002h\x1b[?1006h"); // 按住拖动 + SGR 编码
        assert_eq!(
            t.mouse_report_t(&mouse_ev(MouseEventKind::Down(MouseButton::Left)))
                .as_deref(),
            Some("\x1b[<0;3;4M")
        );
        assert_eq!(
            t.mouse_report_t(&mouse_ev(MouseEventKind::Up(MouseButton::Left)))
                .as_deref(),
            Some("\x1b[<3;3;4m"), // 释放用 'm'
        );
        assert_eq!(
            t.mouse_report_t(&mouse_ev(MouseEventKind::ScrollUp))
                .as_deref(),
            Some("\x1b[<64;3;4M")
        );
        assert_eq!(
            t.mouse_report_t(&mouse_ev(MouseEventKind::Drag(MouseButton::Right)))
                .as_deref(),
            Some("\x1b[<34;3;4M"), // 右鍵拖动 = 2+32
        );
    }

    #[test]
    fn mouse_report_gated_by_mode() {
        use helix_view::input::MouseButton;
        // 未开上报 → 不接管(调用方回退到本地滚回)
        assert!(mouse_term("")
            .mouse_report_t(&mouse_ev(MouseEventKind::Down(MouseButton::Left)))
            .is_none());
        // 1000(仅点击)不报移动
        let click_only = mouse_term("\x1b[?1000h");
        assert!(click_only
            .mouse_report_t(&mouse_ev(MouseEventKind::Moved))
            .is_none());
        assert!(click_only
            .mouse_report_t(&mouse_ev(MouseEventKind::Down(MouseButton::Left)))
            .is_some());
        // 1002 报拖动、不报单纯移动;1003 报全部
        let drag = mouse_term("\x1b[?1002h");
        assert!(drag
            .mouse_report_t(&mouse_ev(MouseEventKind::Moved))
            .is_none());
        assert!(drag
            .mouse_report_t(&mouse_ev(MouseEventKind::Drag(MouseButton::Left)))
            .is_some());
        let any = mouse_term("\x1b[?1003h");
        assert!(any
            .mouse_report_t(&mouse_ev(MouseEventKind::Moved))
            .is_some());
    }

    #[test]
    fn mouse_report_x10_ascii_encoding() {
        use helix_view::input::MouseButton;
        // 无 1006:ESC [ M + 单字节码位(32+code / 32+col / 32+row)
        let t = mouse_term("\x1b[?1000h");
        assert_eq!(
            t.mouse_report_t(&mouse_ev(MouseEventKind::Down(MouseButton::Left)))
                .as_deref(),
            Some("\x1b[M #$")
        );
    }

    #[test]
    fn mouse_report_ignores_events_outside_pane() {
        use helix_view::input::MouseButton;
        let t = mouse_term("\x1b[?1000h");
        let outside = helix_view::input::MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 3, // 在 area.x=10 左侧
            row: 5,
            modifiers: KeyModifiers::empty(),
        };
        assert!(t.mouse_report_t(&outside).is_none());
    }

    #[test]
    fn paste_payload_wraps_only_when_bracketed() {
        assert_eq!(mouse_term("").paste_payload("hi"), "hi");
        assert_eq!(
            mouse_term("\x1b[?2004h").paste_payload("hi"),
            "\x1b[200~hi\x1b[201~"
        );
    }

    #[test]
    fn device_query_replies_are_collected_for_pty() {
        let mut g = grid(2, 8);
        g.feed(b"\x1b[5n"); // DSR:应用状态查询
        let replies = g.take_replies();
        assert!(
            !replies.is_empty(),
            "DA/DSR 查询的答复必须经 PtyWrite 交给宿主写回 pty"
        );
        // 取走后不重复投递
        assert!(g.take_replies().is_empty());
    }

    #[test]
    fn arrow_keys_use_ss3_in_application_cursor_mode() {
        use helix_view::input::{KeyCode, KeyEvent, KeyModifiers};
        let ev = |code| KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
        };
        // 默认:CSI
        assert_eq!(
            key_to_term_bytes(&ev(KeyCode::Up), ModeBits::empty()).as_deref(),
            Some("\x1b[A")
        );
        // DECCKM(`?1h`):vym/less 期望 SS3
        assert_eq!(
            key_to_term_bytes(&ev(KeyCode::Up), ModeBits::APP_CURSOR).as_deref(),
            Some("\x1bOA")
        );
        assert_eq!(
            key_to_term_bytes(&ev(KeyCode::End), ModeBits::APP_CURSOR).as_deref(),
            Some("\x1bOF")
        );
        // 翻页键不受 DECCKM 影响
        assert_eq!(
            key_to_term_bytes(&ev(KeyCode::PageDown), ModeBits::APP_CURSOR).as_deref(),
            Some("\x1b[6~")
        );
    }

    #[test]
    fn render_writes_to_surface() {
        let mut g = grid(2, 5);
        g.feed(b"\x1b[31mhi");
        let mut surface = Surface::empty(Rect::new(0, 0, 6, 3));
        g.render(Rect::new(0, 0, 6, 3), &mut surface);
        // 网格内容画到 surface，SGR 颜色生效
        assert_eq!(surface.get(0, 0).unwrap().symbol.as_str(), "h");
        assert_eq!(surface.get(1, 0).unwrap().symbol.as_str(), "i");
        assert_eq!(surface.get(0, 0).unwrap().fg, Color::Red);
        // 网格外区域不动（保持空白）
        assert_eq!(surface.get(5, 2).unwrap().symbol.as_str(), " ");
    }

    fn bind_engine_cache(terminal: &mut PluginTerminal, cache: &TerminalEngineCache) {
        let state = terminal
            .engine_cache
            .take(terminal.engine_id)
            .expect("live terminal engine state exists");
        terminal.engine_id = cache.insert(state);
        terminal.engine_cache = cache.clone();
    }

    #[test]
    fn missing_terminal_engine_state_degrades_without_panicking() {
        let cache = TerminalEngineCache::default();
        assert_eq!(cache.with_state(999, |state| state.size), 80);
        cache.with_state_mut(999, |state| state.size = 40);
        assert_eq!(cache.with_state(999, |state| state.size), 80);
        assert!(!cache.inner.borrow().entries.contains_key(&999));
    }

    #[test]
    fn terminal_engine_cache_isolates_live_instances_and_cleans_up_on_drop() {
        let cache = TerminalEngineCache::default();
        let mut first = PluginTerminal::new(1, 101, 80);
        let mut second = PluginTerminal::new(2, 102, 80);
        bind_engine_cache(&mut first, &cache);
        bind_engine_cache(&mut second, &cache);

        first.feed("first");
        second.feed("second");
        second.set_size(40);

        assert!(first.full_text().starts_with("first\n"));
        assert!(!first.full_text().contains("second"));
        assert!(second.full_text().starts_with("second\n"));
        assert!(!second.full_text().contains("first"));
        assert_eq!(second.engine_state(|state| state.size), 40);
        assert_eq!(cache.inner.borrow().entries.len(), 2);

        let first_id = first.engine_id;
        let second_id = second.engine_id;
        assert_ne!(first_id, second_id);

        drop(first);
        {
            let inner = cache.inner.borrow();
            assert_eq!(inner.entries.len(), 1);
            assert!(!inner.entries.contains_key(&first_id));
            assert!(inner.entries.contains_key(&second_id));
        }
        drop(second);
        assert!(cache.inner.borrow().entries.is_empty());
    }

    #[test]
    fn terminal_size_cache_tracks_lru_and_eviction() {
        let mut cache = TerminalSizeCache::default();
        let first = cache.alloc_id();
        assert_eq!(cache.get(first), None);
        cache.put(first, (24, 80));
        assert_eq!(cache.get(first), Some((24, 80)));

        let others: Vec<u64> = (0..MAX_CACHED_TERMINAL_SIZES - 1)
            .map(|i| {
                let id = cache.alloc_id();
                cache.put(id, (i as u16, 1));
                id
            })
            .collect();
        // get(first) 刷新最近使用；淘汰最旧 others[0]，保留 first。
        assert_eq!(cache.get(first), Some((24, 80)));
        let newest = cache.alloc_id();
        cache.put(newest, (1, 1));
        assert_eq!(cache.entries.len(), MAX_CACHED_TERMINAL_SIZES);
        assert!(cache.entries.contains_key(&first));
        assert!(!cache.entries.contains_key(&others[0]));
        assert!(cache.entries.contains_key(&newest));
    }
}
