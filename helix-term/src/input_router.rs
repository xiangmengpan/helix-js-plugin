//! 输入层（Input Layer）：把"模式"统一成**有序栈** —— 一个路由点、一套提示、一套徽标。
//!
//! 设计见 `docs/superpowers/specs/2026-10-27-input-layer-design.md`。
//!
//! 现状（本文件落地的是"骨架 + 平级模式层 + 调试层"）：
//!
//! ```text
//! 栈顶  Transient(Ask)        命令行/picker（由 compositor 的 layers 决定，本文件只管徽标占位）
//!       Transient(DebugPaused) 会话暂停 ⇒ dap_keymap()，未绑定的键**让下层**
//!       PaneAction(PaneMode)   C-w/h/g ⇒ pane 键位，未绑定的键吞掉（Locked 全让）
//! 栈底  Editing(Mode)         永驻（keymap 按 Mode 取表，本文件不参与）
//! ```
//!
//! 之所以先做这三层：它们正是"散沙"最明显的部分（路由在 compositor 与 editor 各一处、
//! 提示各一套、`Esc` 语义各一套）。终端输入层（`TermInputMode`）与 `Esc` 统一是下一步。

use crate::commands::MappableCommand;
use crate::compositor::{PaneMode, PanePrefix};
use helix_view::input::{KeyCode, KeyEvent, KeyModifiers};

/// 本层的键位没命中时，未绑定的键怎么处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Swallow {
    /// 吞掉（本层独占；平级模式默认如此）
    Consume,
    /// 继续问下层（调试层：`i`/`a`/`d`… 必须落到编辑器）
    Pass,
}

/// 层的种类。新增能力 = 加一个变体 + 一张键位表 + 一行徽标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    /// 命令行/搜索/picker 等瞬态层（compositor 的 `layers` 管键，这里只借它算徽标）
    Transient,
    /// 调试暂停接管
    DebugPaused,
    /// 平级模式（zellij）
    Pane(PaneMode),
    /// 终端输入（焦点在终端叶子且它在 Insert 直通态）
    TerminalInput,
    /// **插件层**（B 阶段）：当前焦点在带 `scope` 的弹层/面板上，
    /// 键先归它的 `onKey`（`passthrough` 里的键除外）。徽标 = 作用域名大写。
    Plugin,
    /// 编辑模式（栈底，永驻）
    Editing,
}

/// 一层：`(种类, 徽标, 未命中策略)`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layer {
    pub kind: LayerKind,
    /// 状态栏徽标（空串 = 不显示）
    pub badge: &'static str,
    pub swallow: Swallow,
}

/// 从"当前状态"算出有序层栈（栈顶在前）。**徽标、提示、路由都从它推出来。**
pub fn layers(pane: PaneMode, debug_paused: bool) -> Vec<Layer> {
    layers_with_terminal(pane, debug_paused, false)
}

/// 同上，外加"焦点在终端的 Insert 直通态"。终端层**不参与本文件的路由**
/// （它的键由终端组件自己转给 PTY，见设计稿 §5 的偏差说明），只提供徽标。
pub fn layers_with_terminal(
    pane: PaneMode,
    debug_paused: bool,
    terminal_insert: bool,
) -> Vec<Layer> {
    layers_with_terminal_and_plugin(pane, debug_paused, terminal_insert, None)
}

/// 同上，外加**插件层**（栈序：终端 → 插件 → 调试 → 平级模式）。
///
/// 位置的选择：插件层比 `DEBUG`/`PANE` 更靠**内**（它是"某个叶子/弹层自己的键"，
/// 而调试与平级模式是"更外面的接管"）⇒ 徽标顺序 `TERM│FILETREE│DEBUG│PANE`。
/// 注意：本函数只负责**显示**；按键路由仍由 `plan_layered` 决定（Esc 兜底见 compositor）。
pub fn layers_with_terminal_and_plugin(
    pane: PaneMode,
    debug_paused: bool,
    terminal_insert: bool,
    plugin_scope: Option<&str>,
) -> Vec<Layer> {
    mode_stack(pane, debug_paused, terminal_insert, plugin_scope)
        .layers
        .into_iter()
        .map(|m| {
            use helix_view::scene::{ModeLayerKind as K, ModeSwallow as S};
            let kind = match m.kind {
                K::Transient => LayerKind::Transient,
                K::DebugPaused => LayerKind::DebugPaused,
                K::Pane => LayerKind::Pane(pane),
                K::TerminalInput => LayerKind::TerminalInput,
                K::Plugin => LayerKind::Plugin,
                K::Editing => LayerKind::Editing,
            };
            let badge: &'static str = match m.kind {
                K::Editing => "",
                K::TerminalInput => "TERM",
                K::DebugPaused => "DEBUG",
                K::Pane => {
                    if m.badge == "LOCKED" {
                        "LOCKED"
                    } else {
                        "PANE"
                    }
                }
                K::Plugin => plugin_badge(m.scope.as_deref().unwrap_or("")),
                K::Transient => "",
            };
            Layer {
                kind,
                badge,
                swallow: match m.swallow {
                    S::Consume => Swallow::Consume,
                    S::Pass => Swallow::Pass,
                },
            }
        })
        .collect()
}

/// 从当前会话状态派生统一模式栈（`Scene::modes` 与 `layers()` 的单一来源）。
pub fn mode_stack(
    pane: PaneMode,
    debug_paused: bool,
    terminal_insert: bool,
    plugin_scope: Option<&str>,
) -> helix_view::scene::ModeStack {
    use helix_view::scene::{ModeLayer, ModeLayerKind as K, ModeStack, ModeSwallow as S};
    let mut layers = Vec::new();
    if terminal_insert {
        layers.push(ModeLayer {
            kind: K::TerminalInput,
            label: "TERM".into(),
            badge: "TERM".into(),
            swallow: S::Pass,
            scope: None,
        });
    }
    if let Some(scope) = plugin_scope {
        layers.push(ModeLayer {
            kind: K::Plugin,
            label: scope.to_string(),
            badge: scope.to_uppercase(),
            swallow: S::Consume,
            scope: Some(scope.to_string()),
        });
    }
    if debug_paused {
        layers.push(ModeLayer {
            kind: K::DebugPaused,
            label: "DEBUG".into(),
            badge: "DEBUG".into(),
            swallow: S::Pass,
            scope: None,
        });
    }
    if pane != PaneMode::Normal {
        layers.push(ModeLayer {
            kind: K::Pane,
            label: pane_badge(pane).into(),
            badge: pane_badge(pane).into(),
            swallow: if pane == PaneMode::Locked {
                S::Pass
            } else {
                S::Consume
            },
            scope: None,
        });
    }
    layers.push(ModeLayer {
        kind: K::Editing,
        label: String::new(),
        badge: String::new(),
        swallow: S::Pass,
        scope: None,
    });
    ModeStack { layers }
}

/// 作用域名 → `'static` 的大写徽标。
///
/// `Layer::badge` 是 `&'static str`（栈里就那几个字面量），而作用域名是运行期字符串。
/// 这里用一个**小缓存**把每个作用域名 leak 一次：数量 = 插件作用域数（个位数），
/// 且与进程同寿命 —— 比起把 `badge` 改成 `Cow` 去动十几处调用点，这个代价更小。
fn plugin_badge(scope: &str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(b) = cache.get(scope) {
        return b;
    }
    let leaked: &'static str = Box::leak(scope.to_uppercase().into_boxed_str());
    cache.insert(scope.to_string(), leaked);
    leaked
}

fn pane_badge(mode: PaneMode) -> &'static str {
    match mode {
        PaneMode::Normal => "",
        PaneMode::Locked => "LOCKED",
        PaneMode::Pane => "PANE",
    }
}

/// 状态栏徽标串：`DEBUG│PANE`（从栈顶往下，跳过无徽标的层）。
pub fn badges(pane: PaneMode, debug_paused: bool) -> String {
    badges_with_terminal(pane, debug_paused, false)
}

/// 同上，外加**插件层**（`helix.keymap.scope` 声明的名字，B 阶段）。
///
/// 插件层在栈上意味着"当前的键先归这个插件"（弹层/面板），徽标 = 作用域名大写
/// （`FILETREE`）—— 与 `PANE`/`DEBUG` 同一条显示通道，状态栏的 `layers` 段自动带上。
pub fn badges_with_plugin(
    pane: PaneMode,
    debug_paused: bool,
    terminal_insert: bool,
    plugin_scope: Option<&str>,
) -> String {
    layers_with_terminal_and_plugin(pane, debug_paused, terminal_insert, plugin_scope)
        .iter()
        .map(|l| l.badge)
        .filter(|b| !b.is_empty())
        .collect::<Vec<_>>()
        .join("│")
}

/// 同上，带终端直通态。
pub fn badges_with_terminal(pane: PaneMode, debug_paused: bool, terminal_insert: bool) -> String {
    layers_with_terminal(pane, debug_paused, terminal_insert)
        .iter()
        .map(|l| l.badge)
        .filter(|b| !b.is_empty())
        .collect::<Vec<_>>()
        .join("│")
}

/// 一次按键在层栈上的**决策**（纯函数，不改状态；执行留给 compositor）。
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// 前缀键：进入/切换某个平级模式（同一个键再按一次 = 退出，zellij 语义）
    Toggle(PaneMode),
    /// 平级模式内的按键：交给 compositor 的分发器，`consumed=false` 表示放行给叶子
    PaneKey(PaneMode, bool),
    /// 栈顶是 `Esc` / `Enter`：弹掉栈顶层（平级模式 → Normal）
    Pop,
    /// 调试层的命令（已解析好）
    Debug(MappableCommand),
    /// 终端直通层：键原样交给终端叶子（Router 只做"归它"的判定）
    Terminal,
    /// 本层不管，继续往下（最终落到叶子/编辑器）
    Pass,
}

/// 前缀键 → 平级模式。
fn prefix_mode(key: &KeyEvent) -> Option<PaneMode> {
    if !key.modifiers.contains(KeyModifiers::CONTROL) {
        return None;
    }
    match key.code {
        KeyCode::Char('g') => Some(PaneMode::Locked),
        // `C-w` 与上游 Window 前缀一致；`C-p` 保留为兼容别名。
        KeyCode::Char('w') | KeyCode::Char('p') => Some(PaneMode::Pane),
        _ => None,
    }
}

/// **唯一的路由决策点**：给定当前层栈状态与一次按键，决定它归谁。
///
/// 规则（与文档 §2 一一对应）：
/// 1. 平级模式**在栈上**时：前缀键 = 切换/退出；`Esc`/`Enter` = 弹层（`Enter` 即
///    “确认并进入当前窗格”）；其余键归该模式
///    （`Locked` 例外：除 `C-g` 外全部放行）。
/// 2. 平级模式不在栈上时：`Ctrl` 前缀键进模式（`C-g` 永不豁免；其余前缀在
///    Insert / 终端直通 / 输入态层前让路 —— 这是既有语义，写在 `allow_prefix` 里）。
/// 3. 调试层：查 `dap_keymap()`（未命中 ⇒ `Pass`，让编辑照旧）。
///
/// `allow_prefix` 由调用方给（它需要读 `editor.mode()` 与 compositor 的 layers），
/// 保持本函数**纯**：只做决策，不摸 `&mut`。
pub fn plan(pane: PaneMode, debug_paused: bool, key: KeyEvent, allow_prefix: bool) -> Plan {
    plan_layered(pane, debug_paused, false, key, allow_prefix)
}

/// 同上，外加"焦点在终端直通态"。终端层在调试/平级**之下**、编辑之上：
/// 直通时键归 PTY（`C-g` 是唯一例外），调试键与平级前缀都不抢。
pub fn plan_layered(
    pane: PaneMode,
    debug_paused: bool,
    terminal_insert: bool,
    key: KeyEvent,
    allow_prefix: bool,
) -> Plan {
    // ⓪ 终端直通
    if terminal_insert {
        if matches!(prefix_mode(&key), Some(PaneMode::Locked)) {
            return Plan::Toggle(PaneMode::Locked);
        }
        return Plan::Terminal;
    }

    // ① 平级模式在栈上
    if pane != PaneMode::Normal {
        if pane == PaneMode::Locked {
            // Locked：`C-g` 退出，其余全部放行
            return match prefix_mode(&key) {
                Some(PaneMode::Locked) => Plan::Toggle(PaneMode::Locked),
                _ => Plan::PaneKey(PaneMode::Locked, false),
            };
        }
        if let Some(m) = prefix_mode(&key) {
            return Plan::Toggle(m);
        }
        // `Esc` / `Enter` 都是"完事"：弹掉本层回到 Normal（Enter 是显式确认 ——
        // “进入这个窗格”，手感上补足“选好窗格后怎么离开模式”这一个动作）。
        // 除 Locked（前面已返回）外，四种模式里 Enter 都没有别的语义，不会抢键。
        if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
            return Plan::Pop;
        }
        return Plan::PaneKey(pane, true);
    }

    // ② 不在平级模式：前缀键进模式（`C-g` 不受 allow_prefix 限制）
    if let Some(m) = prefix_mode(&key) {
        if m == PaneMode::Locked || allow_prefix {
            return Plan::Toggle(m);
        }
    }

    // ③ 调试层
    if debug_paused {
        if let Some(cmd) = debug_key(key) {
            return Plan::Debug(cmd);
        }
    }

    Plan::Pass
}

/// 当前平级模式的一份**全局镜像**（compositor 每帧写入）。
///
/// 为什么需要：`:keys` 这类 typed 命令只有 `&mut Editor`，拿不到 `Compositor::pane_mode()`。
static CUR_PANE_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn set_current_pane_mode(mode: PaneMode) {
    use crate::compositor::PaneMode as M;
    let n = match mode {
        M::Normal => 0,
        M::Locked => 1,
        M::Pane => 2,
    };
    CUR_PANE_MODE.store(n, std::sync::atomic::Ordering::Relaxed);
}

pub fn current_pane_mode() -> PaneMode {
    use crate::compositor::PaneMode as M;
    match CUR_PANE_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => M::Locked,
        2 => M::Pane,
        _ => M::Normal,
    }
}

/// 当前应当显示的提示（栈顶**有提示表**的那一层）：`(标题, 条目)`。
///
/// 调试层优先（它在栈顶）：标题 `Debug`，条目来自 `dap_keymap()`；否则看平级模式。
pub fn hints(pane: PaneMode, debug_paused: bool) -> Option<(String, Vec<(String, String)>)> {
    hints_with_prefix(pane, debug_paused, PanePrefix::None)
}

/// 同 [`hints`]，但把平级模式的**子前缀**（resize/scroll）也算进去。
///
/// `C-w` 只是入口；`r`/`y` 进入子前缀后，which-key/Info 必须显示子表，
/// 否则用户会看到“按什么都是 C-w”。（旧实现只传 `PaneMode`，把子前缀丢了。）
pub(crate) fn hints_with_prefix(
    pane: PaneMode,
    debug_paused: bool,
    prefix: PanePrefix,
) -> Option<(String, Vec<(String, String)>)> {
    // **与 plan() 同序**：平级模式在栈上时键先归它 ⇒ 提示也先显示它；
    // 没有平级模式时才轮到调试层。（早先写反了：暂停中进 Pane 模式会显示 Debug 表。）
    if pane != PaneMode::Normal {
        let (title, entries) = pane_hints_with_prefix(pane, prefix);
        return Some((
            title.to_string(),
            entries
                .into_iter()
                .map(|(k, zh, _en, _)| (k.to_string(), zh.to_string()))
                .collect(),
        ));
    }
    if debug_paused {
        let tree = crate::keymap::default::debug_keymap();
        if let crate::keymap::KeyTrie::Node(node) = tree.as_ref().clone() {
            let entries: Vec<(String, String)> = node.entries().into_iter().collect();
            if !entries.is_empty() {
                return Some(("Debug".to_string(), entries));
            }
        }
    }
    None
}

/// 内置 Info 专用：平级模式用**英文**说明（中文只在 which-key 里按 `language` 选）。
///
/// `:keys` / picker 仍走 [`hints_with_prefix`]（中文），两者互不影响。
pub(crate) fn hints_with_prefix_en(
    pane: PaneMode,
    debug_paused: bool,
    prefix: PanePrefix,
) -> Option<(String, Vec<(String, String)>)> {
    if pane != PaneMode::Normal {
        let (title, entries) = pane_hints_with_prefix(pane, prefix);
        return Some((
            title.to_string(),
            entries
                .into_iter()
                .map(|(k, _zh, en, _)| (k.to_string(), en.to_string()))
                .collect(),
        ));
    }
    if debug_paused {
        let tree = crate::keymap::default::debug_keymap();
        if let crate::keymap::KeyTrie::Node(node) = tree.as_ref().clone() {
            let entries: Vec<(String, String)> = node.entries().into_iter().collect();
            if !entries.is_empty() {
                return Some(("Debug".to_string(), entries));
            }
        }
    }
    None
}

/// 当前焦点是否在 dapui 面板（tree / bottom）。
///
/// 调试单键（`dap_keymap()`）只在**这个焦点**下生效：编辑器聚焦时完全不抢
/// `n/c/p/r/...`。焦点由 `Compositor` 在每次按键分发前/每帧渲染时同步到
/// [`Editor::debug_panel_focus`](helix_view::editor::Editor::debug_panel_focus)。
pub fn is_dapui_scope(scope: Option<&str>) -> bool {
    matches!(scope, Some("dapui") | Some("dapui.bottom"))
}

/// 编辑器聚焦、但调试会话处于暂停时，状态栏/提示行使用的**精简键表**。
///
/// 只列全局键（F 键 + `space G`），避免提示里出现"按了却没反应"的 `n/s/o`
/// （那些键现在要聚焦 dapui 才生效）。
pub fn debug_global_hints() -> Vec<(String, String)> {
    [
        ("F5", "start / continue"),
        ("F9", "toggle breakpoint"),
        ("F10", "step over"),
        ("F11", "step in"),
        ("S-F11", "step out"),
        ("S-F10", "step back"),
        ("F6", "focus dapui (n/s/o there)"),
        ("space G", "debug menu"),
    ]
    .iter()
    .map(|(k, d)| (k.to_string(), d.to_string()))
    .collect()
}

/// 平级模式的键位表（**唯一来源**）：内置提示与 `helix.pane_mode.keymap()` 都从这里取。
pub fn pane_hints(
    mode: PaneMode,
) -> (
    &'static str,
    Vec<(&'static str, &'static str, &'static str, bool)>,
) {
    pane_hints_with_prefix(mode, PanePrefix::None)
}

/// 平级模式 + 子前缀的键位表。
///
/// 标题直接写成用户实际按的序列（`C-w`、`C-w r`、`C-w y`），不再给子前缀
/// 复用 `C-w` 的标题。这样 which-key 的弹层标题与内容天然一致。
pub(crate) fn pane_hints_with_prefix(
    mode: PaneMode,
    prefix: PanePrefix,
) -> (
    &'static str,
    Vec<(&'static str, &'static str, &'static str, bool)>,
) {
    match mode {
        PaneMode::Normal => ("Normal", Vec::new()),
        PaneMode::Locked => (
            "C-g",
            vec![(
                "C-g",
                "退出 locked(其余键原样交给当前窗口)",
                "exit locked (other keys go to current window)",
                true,
            )],
        ),
        PaneMode::Pane => match prefix {
            PanePrefix::None => (
                "C-w",
                vec![
                    (
                        "h j k l",
                        "聚焦(左/下/上/右)",
                        "focus (left/down/up/right)",
                        true,
                    ),
                    ("H J K L", "交换", "swap", true),
                    ("w", "rotate(切到下一个窗口)", "rotate (next window)", true),
                    (
                        "p / P / Tab",
                        "切到下一个/上一个窗口",
                        "next/previous window",
                        true,
                    ),
                    (
                        "s / v",
                        "下分 / 右分(切当前窗口)",
                        "split down / right (current window)",
                        true,
                    ),
                    (
                        "n / d / D / R",
                        "新 scratch / 下分 / 整宽下分 / 整高右分",
                        "new scratch / split down / full-width down / full-height right",
                        true,
                    ),
                    (
                        "q",
                        "关闭 pane(buffer 关 View;终端/面板销毁)",
                        "close pane (buffer: close view; terminal/panel: destroy)",
                        true,
                    ),
                    (
                        "o",
                        "最小化其它 pane(仅保留当前)",
                        "minimize other panes (keep current)",
                        true,
                    ),
                    (
                        "t",
                        "交换当前组的切分方向",
                        "swap split direction of current group",
                        true,
                    ),
                    (
                        "f / F",
                        "goto file 下分 / 右分",
                        "goto file split down / right",
                        true,
                    ),
                    ("r", "进入 resize 子前缀", "enter resize sub-prefix", true),
                    ("y", "进入 scroll 子前缀", "enter scroll sub-prefix", true),
                    ("=", "均分当前组", "equalize current group", true),
                    ("a", "avy 标签聚焦", "avy label focus", true),
                    (
                        "T",
                        "整宽终端(跨整个区域,靠 terminal 插件)",
                        "full-width terminal (entire area, via terminal plugin)",
                        true,
                    ),
                    (
                        "b",
                        "把当前 buffer 放入此 pane",
                        "put current buffer into this pane",
                        true,
                    ),
                    (
                        "x",
                        "隐藏终端/面板(buffer 拒绝)",
                        "hide terminal/panel (buffer rejected)",
                        true,
                    ),
                    (
                        "X",
                        "销毁非 buffer 内容(终端/面板)",
                        "destroy non-buffer content (terminal/panel)",
                        true,
                    ),
                    ("m", "最大化/还原", "maximize/restore", true),
                    ("z", "最小化/还原", "minimize/restore", true),
                    ("e", "浮动 / 收回平铺", "float / unfloat", true),
                    (
                        "i",
                        "pin(浮动时置顶)",
                        "pin (always on top when floating)",
                        true,
                    ),
                    (
                        "S",
                        "堆叠(与兄弟窗合并)",
                        "stack (merge with sibling)",
                        true,
                    ),
                    (
                        "Enter / Esc",
                        "退出并进入当前窗格",
                        "exit and focus current pane",
                        true,
                    ),
                ],
            ),
            PanePrefix::Resize => (
                "C-w r",
                vec![
                    ("h / l", "宽度 -5% / +5%", "width -5% / +5%", true),
                    ("j / k", "高度 -5% / +5%", "height -5% / +5%", true),
                    (
                        "H / L",
                        "宽度 +5% / -5%(反向)",
                        "width +5% / -5% (reverse)",
                        true,
                    ),
                    (
                        "J / K",
                        "高度 +5% / -5%(反向)",
                        "height +5% / -5% (reverse)",
                        true,
                    ),
                    (
                        "= / +",
                        "宽度 +5%(浮动窗双轴放大)",
                        "width +5% (float: grow both axes)",
                        true,
                    ),
                    (
                        "-",
                        "宽度 -5%(浮动窗双轴缩小)",
                        "width -5% (float: shrink both axes)",
                        true,
                    ),
                    ("Esc", "返回 Pane 主表", "back to Pane main table", true),
                ],
            ),
            PanePrefix::Scroll => (
                "C-w y",
                vec![
                    ("j / k", "向下 / 向上 3 行", "down / up 3 lines", true),
                    (
                        "d / u",
                        "向下 / 向上半页(12 行)",
                        "down / up half page (12 lines)",
                        true,
                    ),
                    ("f / l", "向下翻页(24 行)", "page down (24 lines)", true),
                    ("b / h", "向上翻页(24 行)", "page up (24 lines)", true),
                    ("↓ / ↑", "向下 / 向上 3 行", "down / up 3 lines", true),
                    (
                        "PgDn / PgUp",
                        "向下 / 向上 24 行",
                        "down / up 24 lines",
                        true,
                    ),
                    ("Esc", "返回 Pane 主表", "back to Pane main table", true),
                ],
            ),
        },
    }
}

/// 调试层：把一次按键解析成 `dap_keymap()` 里的命令。
///
/// **SHIFT 兜底**：终端送大写字母是 `Char('T') + SHIFT`，而键位表里 `"T"` 编码成
/// `Char('T')`（无修饰）—— `KeyEvent` 的 `Hash/Eq` 比修饰位，直接查会"按了没反应"。
pub fn debug_key(event: KeyEvent) -> Option<MappableCommand> {
    // 用**运行时生效**的表（含用户 `[keys.debug]` 覆盖），不是内置表
    let tree = crate::keymap::default::debug_keymap();
    let lookup = |ev: &KeyEvent| match tree.search(std::slice::from_ref(ev)) {
        Some(crate::keymap::KeyTrie::MappableCommand(cmd)) => Some(cmd.clone()),
        _ => None,
    };
    if let Some(cmd) = lookup(&event) {
        return Some(cmd);
    }
    if matches!(event.code, KeyCode::Char(_)) {
        let mut alt = event;
        alt.modifiers.toggle(KeyModifiers::SHIFT);
        return lookup(&alt);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 徽标顺序 = 栈序（调试在平级之上）。
    #[test]
    fn mode_stack_matches_legacy_layers() {
        for (pane, debug, term, plugin) in [
            (PaneMode::Normal, false, false, None),
            (PaneMode::Pane, false, false, None),
            (PaneMode::Locked, false, true, None),
            (PaneMode::Pane, true, false, Some("filetree")),
        ] {
            let legacy = layers_with_terminal_and_plugin(pane, debug, term, plugin);
            let stack = mode_stack(pane, debug, term, plugin);
            assert_eq!(stack.layers.len(), legacy.len());
            for (m, l) in stack.layers.iter().zip(legacy.iter()) {
                assert_eq!(
                    match m.kind {
                        helix_view::scene::ModeLayerKind::TerminalInput => LayerKind::TerminalInput,
                        helix_view::scene::ModeLayerKind::Plugin => LayerKind::Plugin,
                        helix_view::scene::ModeLayerKind::DebugPaused => LayerKind::DebugPaused,
                        helix_view::scene::ModeLayerKind::Pane => LayerKind::Pane(pane),
                        helix_view::scene::ModeLayerKind::Editing => LayerKind::Editing,
                        helix_view::scene::ModeLayerKind::Transient => LayerKind::Transient,
                    },
                    l.kind
                );
                assert_eq!(
                    m.badge.is_empty(),
                    l.badge.is_empty(),
                    "badge presence matches"
                );
                assert_eq!(
                    matches!(m.swallow, helix_view::scene::ModeSwallow::Pass),
                    matches!(l.swallow, Swallow::Pass)
                );
            }
            assert_eq!(
                stack.badges(),
                legacy
                    .iter()
                    .map(|l| l.badge)
                    .filter(|b| !b.is_empty())
                    .collect::<Vec<_>>()
                    .join("│")
            );
        }
    }

    #[test]
    fn badges_follow_stack_order() {
        assert_eq!(badges(PaneMode::Normal, false), "");
        assert_eq!(badges(PaneMode::Normal, true), "DEBUG");
        assert_eq!(badges(PaneMode::Pane, false), "PANE");
        assert_eq!(badges(PaneMode::Pane, true), "DEBUG│PANE");
        assert_eq!(badges(PaneMode::Locked, true), "DEBUG│LOCKED");
    }

    /// 未命中策略：调试层放行、平级模式吞掉、Locked 放行。
    /// B 阶段：插件层进栈 ⇒ 徽标 = 作用域名大写，栈序在 `DEBUG`/`PANE` 之内
    #[test]
    fn plugin_layer_badge() {
        assert_eq!(
            badges_with_plugin(PaneMode::Normal, false, false, Some("filetree")),
            "FILETREE",
            "插件层单独在栈上"
        );
        assert_eq!(
            badges_with_plugin(PaneMode::Normal, false, false, None),
            "",
            "没有插件层 ⇒ 与改动前一致（不留空徽标）"
        );
        assert_eq!(
            badges_with_plugin(PaneMode::Pane, true, false, Some("dapui")),
            "DAPUI│DEBUG│PANE",
            "栈序：终端 → 插件 → 调试 → 平级模式"
        );
        // 同一个名字多次查不会重复 leak（缓存命中）
        assert_eq!(
            plugin_badge("filetree"),
            plugin_badge("filetree"),
            "徽标缓存应命中同一个 'static"
        );
    }

    #[test]
    fn swallow_policy_per_layer() {
        let l = layers(PaneMode::Pane, true);
        assert_eq!(l[0].kind, LayerKind::DebugPaused);
        assert_eq!(l[0].swallow, Swallow::Pass, "调试层必须放行未绑定的键");
        assert_eq!(l[1].swallow, Swallow::Consume, "平级模式独占");
        assert_eq!(layers(PaneMode::Locked, false)[0].swallow, Swallow::Pass);
        assert_eq!(
            layers(PaneMode::Normal, false).last().unwrap().kind,
            LayerKind::Editing,
            "编辑模式永远在栈底"
        );
    }

    /// 每个平级模式都有提示表（否则状态栏/which-key 会有空档）。
    #[test]
    fn every_pane_mode_has_hints() {
        for m in [PaneMode::Locked, PaneMode::Pane] {
            let (title, entries) = pane_hints(m);
            assert!(!title.is_empty());
            assert!(!entries.is_empty(), "{m:?} 缺提示条目");
        }
    }

    /// 每条平级模式提示都要有英文（which-key `language = "en"` 用）。
    #[test]
    fn every_pane_hint_has_english() {
        for (mode, prefix) in [
            (PaneMode::Locked, PanePrefix::None),
            (PaneMode::Pane, PanePrefix::None),
            (PaneMode::Pane, PanePrefix::Resize),
            (PaneMode::Pane, PanePrefix::Scroll),
        ] {
            let (_, entries) = pane_hints_with_prefix(mode, prefix);
            for (key, zh, en, _) in entries {
                assert!(!zh.is_empty(), "{mode:?}/{prefix:?} {key} 缺中文");
                assert!(!en.is_empty(), "{mode:?}/{prefix:?} {key} 缺英文");
            }
        }
    }

    /// 内置 Info（没有 which-key）用英文说明；`:keys` 的中文表不受影响。
    #[test]
    fn builtin_info_pane_hints_are_english() {
        let (_, entries) =
            hints_with_prefix_en(PaneMode::Pane, false, PanePrefix::None).expect("Pane 应有提示");
        let focus = entries
            .iter()
            .find(|(k, _)| k == "h j k l")
            .map(|(_, d)| d.as_str())
            .unwrap_or_default();
        assert!(focus.contains("focus"), "内置 Info 应为英文: {focus}");
        assert!(
            !focus
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "内置 Info 不应留下中文: {focus}"
        );
        // `:keys` 那条路径仍是中文。
        let (_, zh_entries) =
            hints_with_prefix(PaneMode::Pane, false, PanePrefix::None).expect("Pane 应有提示");
        assert!(zh_entries
            .iter()
            .any(|(k, d)| k == "h j k l" && d.contains("聚焦")));
    }

    /// Pane 的子前缀必须有自己的标题/表，不能再复用 `C-w`。
    #[test]
    fn pane_subprefix_hints_switch() {
        let (title, entries) = pane_hints_with_prefix(PaneMode::Pane, PanePrefix::Resize);
        assert_eq!(title, "C-w r");
        assert!(
            entries.iter().any(|(k, _, _, _)| *k == "h / l"),
            "resize 表缺 h/l: {entries:?}"
        );

        let (title, entries) = pane_hints_with_prefix(PaneMode::Pane, PanePrefix::Scroll);
        assert_eq!(title, "C-w y");
        assert!(
            entries.iter().any(|(k, _, _, _)| *k == "PgDn / PgUp"),
            "scroll 表缺 PgDn/PgUp: {entries:?}"
        );

        // 主表仍是 C-w；子前缀不会泄漏到其他模式。
        let (title, _) = pane_hints_with_prefix(PaneMode::Pane, PanePrefix::None);
        assert_eq!(title, "C-w");
        let (title, _) = pane_hints_with_prefix(PaneMode::Locked, PanePrefix::Resize);
        assert_eq!(title, "C-g");
    }

    /// 路由决策：前缀键、Esc 弹层、Locked 放行、调试层、Pass。
    #[test]
    fn plan_routing_rules() {
        use helix_view::input::{KeyEvent, KeyModifiers};
        let ctrl_p = KeyEvent {
            code: KeyCode::Char('p'),
            modifiers: KeyModifiers::CONTROL,
        };
        let ctrl_g = KeyEvent {
            code: KeyCode::Char('g'),
            modifiers: KeyModifiers::CONTROL,
        };
        let esc = KeyEvent {
            code: KeyCode::Esc,
            modifiers: KeyModifiers::NONE,
        };
        let n = KeyEvent {
            code: KeyCode::Char('n'),
            modifiers: KeyModifiers::NONE,
        };
        let i = KeyEvent {
            code: KeyCode::Char('i'),
            modifiers: KeyModifiers::NONE,
        };

        // 不在模式：前缀键进模式（C-g 不受 allow_prefix 限制）
        assert_eq!(
            plan(PaneMode::Normal, false, ctrl_p, true),
            Plan::Toggle(PaneMode::Pane)
        );
        assert_eq!(
            plan(PaneMode::Normal, false, ctrl_p, false),
            Plan::Pass,
            "Insert/输入层里让路"
        );
        assert_eq!(
            plan(PaneMode::Normal, false, ctrl_g, false),
            Plan::Toggle(PaneMode::Locked)
        );

        // 在模式：同一个键退出、Esc 弹层、其它键归该模式
        assert_eq!(
            plan(PaneMode::Pane, false, ctrl_p, true),
            Plan::Toggle(PaneMode::Pane)
        );
        assert_eq!(plan(PaneMode::Pane, false, esc, true), Plan::Pop);
        // `Enter` 与 `Esc` 同义：确认并**进入**当前窗格
        let enter = KeyEvent {
            code: KeyCode::Enter,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(
            plan(PaneMode::Pane, false, enter, true),
            Plan::Pop,
            "Pane 里 Enter"
        );
        assert_eq!(
            plan(PaneMode::Locked, false, enter, true),
            Plan::PaneKey(PaneMode::Locked, false),
            "Locked 里 Enter 必须放行给叶子"
        );
        assert_eq!(
            plan(PaneMode::Pane, false, n, true),
            Plan::PaneKey(PaneMode::Pane, true)
        );

        // Locked：除 C-g 外全部放行
        assert_eq!(
            plan(PaneMode::Locked, false, n, true),
            Plan::PaneKey(PaneMode::Locked, false)
        );
        assert_eq!(
            plan(PaneMode::Locked, false, ctrl_g, true),
            Plan::Toggle(PaneMode::Locked)
        );

        // 调试层：命中的键是 Debug，未命中（i）落到 Pass
        match plan(PaneMode::Normal, true, n, true) {
            Plan::Debug(_) => {}
            other => panic!("暂停时 n 应是 Debug 命令，实际 {other:?}"),
        }
        assert_eq!(
            plan(PaneMode::Normal, true, i, true),
            Plan::Pass,
            "i 必须落到编辑器(插入)"
        );
    }

    /// 终端直通层：除 C-g 外全部归终端；调试/平级层不抢。
    #[test]
    fn plan_terminal_layer() {
        use helix_view::input::{KeyEvent, KeyModifiers};
        let n = KeyEvent {
            code: KeyCode::Char('n'),
            modifiers: KeyModifiers::NONE,
        };
        let ctrl_g = KeyEvent {
            code: KeyCode::Char('g'),
            modifiers: KeyModifiers::CONTROL,
        };
        let ctrl_p = KeyEvent {
            code: KeyCode::Char('p'),
            modifiers: KeyModifiers::CONTROL,
        };
        assert_eq!(
            plan_layered(PaneMode::Normal, true, true, n, true),
            Plan::Terminal,
            "终端直通时 n 必须归终端（即使调试暂停）"
        );
        assert_eq!(
            plan_layered(PaneMode::Normal, false, true, ctrl_p, true),
            Plan::Terminal,
            "直通时 C-w 也让路（与旧行为一致）"
        );
        assert_eq!(
            plan_layered(PaneMode::Normal, false, true, ctrl_g, true),
            Plan::Toggle(PaneMode::Locked),
            "C-g 是唯一例外"
        );
    }

    /// 提示顺序与 plan() 一致：平级模式优先，没进模式才显示调试层。
    #[test]
    fn hints_follow_routing_order() {
        let (title, entries) = hints(PaneMode::Normal, true).expect("暂停时应显示调试表");
        assert_eq!(title, "Debug");
        assert!(!entries.is_empty());
        // 暂停 + 在 Pane 模式：键先归 Pane ⇒ 提示也是 Pane
        let (title3, _) = hints(PaneMode::Pane, true).expect("应有提示");
        assert_eq!(title3, "C-w", "此刻键归平级模式，提示必须跟着它");
        assert!(hints(PaneMode::Normal, false).is_none());
    }

    /// 终端直通态的徽标（终端键仍由组件自己转给 PTY）。
    #[test]
    fn terminal_layer_badge() {
        assert_eq!(badges_with_terminal(PaneMode::Normal, false, true), "TERM");
        assert_eq!(
            badges_with_terminal(PaneMode::Pane, false, true),
            "TERM│PANE"
        );
    }

    /// dapui 焦点判定 + 编辑器聚焦时的精简调试提示。
    #[test]
    fn dapui_focus_and_global_debug_hints() {
        assert!(is_dapui_scope(Some("dapui")));
        assert!(is_dapui_scope(Some("dapui.bottom")));
        assert!(!is_dapui_scope(Some("filetree")));
        assert!(!is_dapui_scope(None));

        let entries = debug_global_hints();
        assert!(entries.iter().any(|(k, _)| k == "F10"), "应列出全局单步键");
        assert!(entries.iter().any(|(k, _)| k == "space G"), "应指回菜单");
        assert!(
            !entries.iter().any(|(k, _)| k == "n"),
            "n 只在 dapui 聚焦时生效，不能出现在全局提示里"
        );
    }

    /// 调试层查表：含 SHIFT 翻转兜底。
    #[test]
    fn debug_key_handles_shift() {
        use helix_view::input::KeyEvent;
        let t = KeyEvent {
            code: KeyCode::Char('T'),
            modifiers: KeyModifiers::SHIFT,
        };
        assert!(debug_key(t).is_some(), "大写 T(带 SHIFT) 必须能查到");
        let n = KeyEvent {
            code: KeyCode::Char('n'),
            modifiers: KeyModifiers::NONE,
        };
        assert!(debug_key(n).is_some(), "n 必须能查到");
        let i = KeyEvent {
            code: KeyCode::Char('i'),
            modifiers: KeyModifiers::NONE,
        };
        assert!(debug_key(i).is_none(), "i 不在调试表里 ⇒ 落到编辑器(插入)");
    }
}
