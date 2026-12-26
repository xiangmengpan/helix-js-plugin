use crate::{
    annotations::diagnostics::{DiagnosticFilter, InlineDiagnosticsConfig},
    clipboard::ClipboardProvider,
    document::{
        DocumentOpenError, DocumentSavedEventFuture, DocumentSavedEventResult, Mode, SavePoint,
    },
    events::{DocumentDidClose, DocumentDidOpen, DocumentFocusLost},
    graphics::CursorKind,
    handlers::Handlers,
    info::Info,
    input::KeyEvent,
    register::Registers,
    session::SessionViews,
    theme::{self, Theme},
    Document, DocumentId, View, ViewId,
};
use helix_event::dispatch;
use helix_loader::workspace_trust::{ImplicitTrustLevel, TrustQuery, WorkspaceTrust};
use helix_vcs::DiffProviderRegistry;

use futures_util::stream::select_all::SelectAll;
use futures_util::StreamExt;
use helix_lsp::{Call, LanguageServerId};
use indexmap::IndexMap;
use tokio_stream::wrappers::UnboundedReceiverStream;

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs,
    io::{self, stdin},
    num::{NonZeroU8, NonZeroUsize},
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use tokio::{
    sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender},
    time::{sleep, Duration, Instant, Sleep},
};

use anyhow::{anyhow, bail, Error};

pub use helix_core::diagnostic::Severity;
use helix_core::{
    auto_pairs::AutoPairs,
    diagnostic::DiagnosticProvider,
    syntax::{
        self,
        config::{AutoPairConfig, IndentationHeuristic, LanguageServerFeature, SoftWrap},
    },
    Change, LineEnding, Position, Range, Selection, Uri, NATIVE_LINE_ENDING,
};
use helix_dap::{self as dap, registry::DebugAdapterId};
use helix_lsp::lsp;
use helix_stdx::path::canonicalize;

use serde::{ser::SerializeMap, Deserialize, Deserializer, Serialize, Serializer};

use arc_swap::{
    access::{DynAccess, DynGuard},
    ArcSwap,
};

pub const DIR_STACK_CAP: usize = 10;
pub const DEFAULT_AUTO_SAVE_DELAY: u64 = 3000;

fn deserialize_duration_millis<'de, D>(deserializer: D) -> Result<Duration, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let millis = u64::deserialize(deserializer)?;
    Ok(Duration::from_millis(millis))
}

fn serialize_duration_millis<S>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.serialize_u64(
        duration
            .as_millis()
            .try_into()
            .map_err(|_| serde::ser::Error::custom("duration value overflowed u64"))?,
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct GutterConfig {
    /// Gutter Layout
    pub layout: Vec<GutterType>,
    /// Options specific to the "line-numbers" gutter
    pub line_numbers: GutterLineNumbersConfig,
}

impl Default for GutterConfig {
    fn default() -> Self {
        Self {
            layout: vec![
                GutterType::Diagnostics,
                GutterType::Spacer,
                GutterType::LineNumbers,
                GutterType::Spacer,
                GutterType::Diff,
            ],
            line_numbers: GutterLineNumbersConfig::default(),
        }
    }
}

impl From<Vec<GutterType>> for GutterConfig {
    fn from(x: Vec<GutterType>) -> Self {
        GutterConfig {
            layout: x,
            ..Default::default()
        }
    }
}

fn deserialize_gutter_seq_or_struct<'de, D>(deserializer: D) -> Result<GutterConfig, D::Error>
where
    D: Deserializer<'de>,
{
    struct GutterVisitor;

    impl<'de> serde::de::Visitor<'de> for GutterVisitor {
        type Value = GutterConfig;

        fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(
                formatter,
                "an array of gutter names or a detailed gutter configuration"
            )
        }

        fn visit_seq<S>(self, mut seq: S) -> Result<Self::Value, S::Error>
        where
            S: serde::de::SeqAccess<'de>,
        {
            let mut gutters = Vec::new();
            while let Some(gutter) = seq.next_element::<String>()? {
                gutters.push(
                    gutter
                        .parse::<GutterType>()
                        .map_err(serde::de::Error::custom)?,
                )
            }

            Ok(gutters.into())
        }

        fn visit_map<M>(self, map: M) -> Result<Self::Value, M::Error>
        where
            M: serde::de::MapAccess<'de>,
        {
            let deserializer = serde::de::value::MapAccessDeserializer::new(map);
            Deserialize::deserialize(deserializer)
        }
    }

    deserializer.deserialize_any(GutterVisitor)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct GutterLineNumbersConfig {
    /// Minimum number of characters to use for line number gutter. Defaults to 3.
    pub min_width: usize,
}

impl Default for GutterLineNumbersConfig {
    fn default() -> Self {
        Self { min_width: 3 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct FilePickerConfig {
    /// IgnoreOptions
    /// Enables ignoring hidden files.
    /// Whether to hide hidden files in file picker and global search results. Defaults to true.
    pub hidden: bool,
    /// Enables following symlinks.
    /// Whether to follow symbolic links in file picker and file or directory completions. Defaults to true.
    pub follow_symlinks: bool,
    /// Hides symlinks that point into the current directory. Defaults to true.
    pub deduplicate_links: bool,
    /// Enables reading ignore files from parent directories. Defaults to true.
    pub parents: bool,
    /// Enables reading `.ignore` files.
    /// Whether to hide files listed in .ignore in file picker and global search results. Defaults to true.
    pub ignore: bool,
    /// Enables reading `.gitignore` files.
    /// Whether to hide files listed in .gitignore in file picker and global search results. Defaults to true.
    pub git_ignore: bool,
    /// Enables reading global .gitignore, whose path is specified in git's config: `core.excludefile` option.
    /// Whether to hide files listed in global .gitignore in file picker and global search results. Defaults to true.
    pub git_global: bool,
    /// Enables reading `.git/info/exclude` files.
    /// Whether to hide files listed in .git/info/exclude in file picker and global search results. Defaults to true.
    pub git_exclude: bool,
    /// WalkBuilder options
    /// Maximum Depth to recurse directories in file picker and global search. Defaults to `None`.
    pub max_depth: Option<usize>,
}

impl Default for FilePickerConfig {
    fn default() -> Self {
        Self {
            hidden: true,
            follow_symlinks: true,
            deduplicate_links: true,
            parents: true,
            ignore: true,
            git_ignore: true,
            git_global: true,
            git_exclude: true,
            max_depth: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct FileExplorerConfig {
    /// IgnoreOptions
    /// Enables ignoring hidden files.
    /// Whether to hide hidden files in file explorer and global search results. Defaults to false.
    pub hidden: bool,
    /// Enables following symlinks.
    /// Whether to follow symbolic links in file picker and file or directory completions. Defaults to false.
    pub follow_symlinks: bool,
    /// Enables reading ignore files from parent directories. Defaults to false.
    pub parents: bool,
    /// Enables reading `.ignore` files.
    /// Whether to hide files listed in .ignore in file picker and global search results. Defaults to false.
    pub ignore: bool,
    /// Enables reading `.gitignore` files.
    /// Whether to hide files listed in .gitignore in file picker and global search results. Defaults to false.
    pub git_ignore: bool,
    /// Enables reading global .gitignore, whose path is specified in git's config: `core.excludefile` option.
    /// Whether to hide files listed in global .gitignore in file picker and global search results. Defaults to false.
    pub git_global: bool,
    /// Enables reading `.git/info/exclude` files.
    /// Whether to hide files listed in .git/info/exclude in file picker and global search results. Defaults to false.
    pub git_exclude: bool,
    /// Whether to flatten single-child directories in file explorer. Defaults to true.
    pub flatten_dirs: bool,
}

impl Default for FileExplorerConfig {
    fn default() -> Self {
        Self {
            hidden: false,
            follow_symlinks: false,
            parents: false,
            ignore: false,
            git_ignore: false,
            git_global: false,
            git_exclude: false,
            flatten_dirs: true,
        }
    }
}

fn serialize_alphabet<S>(alphabet: &[char], serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    let alphabet: String = alphabet.iter().collect();
    serializer.serialize_str(&alphabet)
}

fn deserialize_alphabet<'de, D>(deserializer: D) -> Result<Vec<char>, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;

    let str = String::deserialize(deserializer)?;
    let chars: Vec<_> = str.chars().collect();
    let unique_chars: HashSet<_> = chars.iter().copied().collect();
    if unique_chars.len() != chars.len() {
        return Err(<D::Error as Error>::custom(
            "jump-label-alphabet must contain unique characters",
        ));
    }
    Ok(chars)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct Config {
    /// Padding to keep between the edge of the screen and the cursor when scrolling. Defaults to 5.
    pub scrolloff: usize,
    /// Number of lines to scroll at once. Defaults to 3
    pub scroll_lines: isize,
    /// Mouse support. Defaults to true.
    pub mouse: bool,
    /// Which register to use for mouse yank.
    pub mouse_yank_register: char,
    /// Shell to use for shell commands. Defaults to ["cmd", "/C"] on Windows and ["sh", "-c"] otherwise.
    pub shell: Vec<String>,
    /// Line number mode.
    pub line_number: LineNumber,
    /// Highlight the lines cursors are currently on. Defaults to false.
    pub cursorline: bool,
    /// Highlight the columns cursors are currently on. Defaults to false.
    pub cursorcolumn: bool,
    #[serde(deserialize_with = "deserialize_gutter_seq_or_struct")]
    pub gutters: GutterConfig,
    /// Middle click paste support. Defaults to true.
    pub middle_click_paste: bool,
    /// Automatic insertion of pairs to parentheses, brackets,
    /// etc. Optionally, this can be a list of 2-tuples to specify a
    /// global list of characters to pair. Defaults to true.
    pub auto_pairs: AutoPairConfig,
    /// Automatic auto-completion, automatically pop up without user trigger. Defaults to true.
    pub auto_completion: bool,
    /// Enable filepath completion.
    /// Show files and directories if an existing path at the cursor was recognized,
    /// either absolute or relative to the current opened document or current working directory (if the buffer is not yet saved).
    /// Defaults to true.
    pub path_completion: bool,
    /// Configures completion of words from open buffers.
    /// Defaults to enabled with a trigger length of 7.
    pub word_completion: WordCompletion,
    /// Automatic formatting on save. Defaults to true.
    pub auto_format: bool,
    /// Default register used for yank/paste. Defaults to '"'
    pub default_yank_register: char,
    /// Automatic save on focus lost and/or after delay.
    /// Time delay in milliseconds since last edit after which auto save timer triggers.
    /// Time delay defaults to false with 3000ms delay. Focus lost defaults to false.
    #[serde(deserialize_with = "deserialize_auto_save")]
    pub auto_save: AutoSave,
    /// Set a global text_width
    pub text_width: usize,
    /// Time in milliseconds since last keypress before idle timers trigger.
    /// Used for various UI timeouts. Defaults to 250ms.
    #[serde(
        serialize_with = "serialize_duration_millis",
        deserialize_with = "deserialize_duration_millis"
    )]
    pub idle_timeout: Duration,
    /// Time in milliseconds after typing a word character before auto completions
    /// are shown, set to 5 for instant. Defaults to 250ms.
    #[serde(
        serialize_with = "serialize_duration_millis",
        deserialize_with = "deserialize_duration_millis"
    )]
    pub completion_timeout: Duration,
    /// Whether to insert the completion suggestion on hover. Defaults to true.
    pub preview_completion_insert: bool,
    pub completion_trigger_len: u8,
    /// Whether to instruct the LSP to replace the entire word when applying a completion
    /// or to only insert new text
    pub completion_replace: bool,
    /// `true` if helix should automatically add a line comment token if you're currently in a comment
    /// and press `enter`.
    pub continue_comments: bool,
    /// Whether to display infoboxes. Defaults to true.
    pub auto_info: bool,
    /// 命中停止时是否自动切到 debug 工作区。默认 `true`。
    ///
    /// 关掉后仍会 `ensure_debug_perspective`（保持调试布局就绪），但不抢当前工作区；
    /// 用户可随时 `space G w` / `:debug-workspace debug` 手动进入。
    /// `layout-change` 事件的投递时机(D-2 收尾的可选开关)。
    ///
    /// * `false`(默认)= **逐点发**:每个变更点当场发一条,处理器看到的是**该变更点当时**
    ///   的布局(插件侧更可信的契约;代价是这条事件走隐式宿主解析);
    /// * `true` = **批量发**:同一批变更攒到**边界**(帧首)再发,条数与顺序不变,但每条
    ///   事件都在**最终布局**上观察(省掉同一批里重复的 JS 往返)。
    pub js_layout_change_batch: bool,
    /// 焦点移动的作用域（Pane 模式的 h/j/k/l 与 `helix.pane.focus_dir`）。
    ///
    /// * `geometry`（默认）= 纯几何：按屏幕位置找最近的方向邻居，可以跨组、可以进贴边叶；
    /// * `group` = **组是导航的最小单位**：只在最近的组内部移动，走到组边界就停住
    ///   （跨组用 `p` / `P` / `Tab` 环切）。根级叶子没有更小的组 ⇒ 退化成几何。
    pub focus_scope: FocusScope,
    /// 聚焦提示方式（`[editor] focus-indicator`）。
    ///
    /// * `frame`（默认）= 相邻叶子共享 1 格边框槽，只在聚焦叶子画边框；
    ///   叶子几何不随焦点变化，终端不会因焦点切换收到 SIGWINCH；
    /// * `compact` = Zellij 紧凑样式：贴屏幕边缘不画框，只在相邻 pane 分割处
    ///   画共享分隔线，聚焦 pane 相邻部分高亮；
    /// * `none` = 不画边框、叶子占满区域，靠编辑器/终端光标定位焦点。
    pub focus_indicator: FocusIndicator,
    /// 折叠候选来源（`indent` 默认 / `manual` / `tree-sitter`(P1) / `lsp`(P2)）
    pub fold_method: FoldMethod,
    /// 光标/搜索闯进折叠区：`open`（默认，自动展开）或 `skip`（钳到折叠头）
    pub fold_jump: FoldJump,
    /// 自动折叠至少要藏几行（避免把 1 行折起来）
    pub fold_min_lines: usize,
    /// gutter 折叠标记列：`auto`（默认）/`always`/`hide`
    pub fold_column: FoldColumn,
    /// 折叠态跨会话持久化（按文件路径存到 `~/.local/state/helix/fold-state.json`）。
    /// 默认开；测试关掉（否则会写真实 HOME）。
    pub fold_persist: bool,
    pub file_picker: FilePickerConfig,
    pub file_explorer: FileExplorerConfig,
    /// Configuration of the statusline elements
    pub statusline: StatusLineConfig,
    /// Shape for cursor in each mode
    pub cursor_shape: CursorShapeConfig,
    /// Set to `true` to override automatic detection of terminal truecolor support in the event of a false negative. Defaults to `false`.
    pub true_color: bool,
    /// Set to `true` to override automatic detection of terminal undercurl support in the event of a false negative. Defaults to `false`.
    pub undercurl: bool,
    /// Search configuration.
    #[serde(default)]
    pub search: SearchConfig,
    pub lsp: LspConfig,
    pub terminal: Option<TerminalConfig>,
    /// Column numbers at which to draw the rulers. Defaults to `[]`, meaning no rulers.
    pub rulers: Vec<u16>,
    #[serde(default)]
    pub whitespace: WhitespaceConfig,
    /// Persistently display open buffers along the top
    pub bufferline: BufferLine,
    /// Vertical indent width guides.
    pub indent_guides: IndentGuidesConfig,
    /// Whether to color modes with different colors. Defaults to `false`.
    pub color_modes: bool,
    pub soft_wrap: SoftWrap,
    /// Workspace specific lsp ceiling dirs
    pub workspace_lsp_roots: Vec<PathBuf>,
    /// Which line ending to choose for new documents. Defaults to `native`. i.e. `crlf` on Windows, otherwise `lf`.
    pub default_line_ending: LineEndingConfig,
    /// Whether to automatically insert a trailing line-ending on write if missing. Defaults to `true`.
    pub insert_final_newline: bool,
    /// Whether to use atomic operations to write documents to disk.
    /// This prevents data loss if the editor is interrupted while writing the file, but may
    /// confuse some file watching/hot reloading programs. Defaults to `true`.
    pub atomic_save: bool,
    /// Whether to automatically remove all trailing line-endings after the final one on write.
    /// Defaults to `false`.
    pub trim_final_newlines: bool,
    /// Whether to automatically remove all whitespace characters preceding line-endings on write.
    /// Defaults to `false`.
    pub trim_trailing_whitespace: bool,
    /// Enables smart tab
    pub smart_tab: Option<SmartTabConfig>,
    /// Draw border around popups.
    pub popup_border: PopupBorderConfig,
    /// Which indent heuristic to use when a new line is inserted
    #[serde(default)]
    pub indent_heuristic: IndentationHeuristic,
    /// labels characters used in jumpmode
    #[serde(
        serialize_with = "serialize_alphabet",
        deserialize_with = "deserialize_alphabet"
    )]
    pub jump_label_alphabet: Vec<char>,
    /// Display diagnostic below the line they occur.
    pub inline_diagnostics: InlineDiagnosticsConfig,
    pub end_of_line_diagnostics: DiagnosticFilter,
    // Set to override the default clipboard provider
    pub clipboard_provider: ClipboardProvider,
    /// Whether to read settings from [EditorConfig](https://editorconfig.org) files. Defaults to
    /// `true`.
    pub editor_config: bool,
    /// Whether to render rainbow colors for matching brackets. Defaults to `false`.
    pub rainbow_brackets: bool,
    /// Whether to enable Kitty Keyboard Protocol
    pub kitty_keyboard_protocol: KittyKeyboardProtocolConfig,
    pub buffer_picker: BufferPickerConfig,
    /// Workspace-trust configuration.
    pub workspace_trust: WorkspaceTrustConfig,
}

/// User-facing configuration for `[editor.workspace-trust]`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct WorkspaceTrustConfig {
    /// What to trust implicitly without an explicit grant. See [`ImplicitTrustLevelConfig`].
    pub level: ImplicitTrustLevelConfig,
    /// Whether opening a file in an untrusted workspace surfaces the trust modal. The statusline
    /// `[⚠]` indicator is always shown either way; disabling the prompt is for users who would
    /// rather act explicitly via `:workspace-trust` than be interrupted. Defaults to `true`.
    pub prompt: bool,
    /// Glob patterns whose matching workspaces are implicitly trusted.
    pub trusted: Vec<String>,
}

impl Default for WorkspaceTrustConfig {
    fn default() -> Self {
        Self {
            level: ImplicitTrustLevelConfig::default(),
            prompt: true,
            trusted: Vec::new(),
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub enum ImplicitTrustLevelConfig {
    /// Don't trust anything implicitly — prompt for every new workspace.
    None,
    /// Trust Helix-launched server processes (LSP and DAP) implicitly. Workspace-local config and
    /// git full-trust still require explicit `:workspace-trust`. This is the default — language
    /// servers are configured globally, so auto-starting them in fresh workspaces matches user
    /// expectations while the workspace-controlled `.helix/` config still requires opt-in.
    #[default]
    Servers,
    /// Trust everything implicitly. Explicit excludes still win.
    Insecure,
}

impl From<ImplicitTrustLevelConfig> for ImplicitTrustLevel {
    fn from(v: ImplicitTrustLevelConfig) -> Self {
        match v {
            ImplicitTrustLevelConfig::None => ImplicitTrustLevel::None,
            ImplicitTrustLevelConfig::Servers => ImplicitTrustLevel::Servers,
            ImplicitTrustLevelConfig::Insecure => ImplicitTrustLevel::Insecure,
        }
    }
}

impl From<&WorkspaceTrustConfig> for helix_loader::workspace_trust::Config {
    fn from(v: &WorkspaceTrustConfig) -> Self {
        Self {
            level: v.level.into(),
            prompt: v.prompt,
            trusted_globs: helix_loader::workspace_trust::build_trusted_globs(&v.trusted),
        }
    }
}

impl Config {
    pub fn code_action_hint(&self) -> bool {
        self.gutters.layout.contains(&GutterType::CodeActionHint)
            || self
                .statusline
                .left
                .contains(&StatusLineElement::CodeActionHint)
            || self
                .statusline
                .center
                .contains(&StatusLineElement::CodeActionHint)
            || self
                .statusline
                .right
                .contains(&StatusLineElement::CodeActionHint)
    }
}

#[derive(Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub struct BufferPickerConfig {
    pub start_position: PickerStartPosition,
}

#[derive(Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub enum PickerStartPosition {
    #[default]
    Current,
    Previous,
}

impl PickerStartPosition {
    #[must_use]
    pub fn is_previous(self) -> bool {
        matches!(self, Self::Previous)
    }

    #[must_use]
    pub fn is_current(self) -> bool {
        matches!(self, Self::Current)
    }
}

#[derive(Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
pub enum KittyKeyboardProtocolConfig {
    #[default]
    Auto,
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, Eq, PartialOrd, Ord)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct SmartTabConfig {
    pub enable: bool,
    pub supersede_menu: bool,
}

impl Default for SmartTabConfig {
    fn default() -> Self {
        SmartTabConfig {
            enable: true,
            supersede_menu: false,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct TerminalConfig {
    pub command: String,
    #[serde(default)]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
}

#[cfg(windows)]
pub fn get_terminal_provider() -> Option<TerminalConfig> {
    use helix_stdx::env::binary_exists;

    if binary_exists("wt") {
        return Some(TerminalConfig {
            command: "wt".to_string(),
            args: vec![
                "new-tab".to_string(),
                "--title".to_string(),
                "DEBUG".to_string(),
                "cmd".to_string(),
                "/C".to_string(),
            ],
        });
    }

    Some(TerminalConfig {
        command: "conhost".to_string(),
        args: vec!["cmd".to_string(), "/C".to_string()],
    })
}

#[cfg(not(any(windows, target_arch = "wasm32")))]
pub fn get_terminal_provider() -> Option<TerminalConfig> {
    use helix_stdx::env::{binary_exists, env_var_is_set};

    if env_var_is_set("TMUX") && binary_exists("tmux") {
        return Some(TerminalConfig {
            command: "tmux".to_string(),
            args: vec!["split-window".to_string()],
        });
    }

    if env_var_is_set("WEZTERM_UNIX_SOCKET") && binary_exists("wezterm") {
        return Some(TerminalConfig {
            command: "wezterm".to_string(),
            args: vec!["cli".to_string(), "split-pane".to_string()],
        });
    }

    // `runInTerminal` 的兜底：tmux/wezterm 都不在时，用用户显式声明的终端。
    // `HELIX_TERMINAL` 原样当"命令 + 参数"（例如 `alacritty -e`）；
    // `TERMINAL` 只有单个二进制名时补 `-e`（xterm/alacritty/foot 的通用写法）。
    for (var, add_e) in [("HELIX_TERMINAL", false), ("TERMINAL", true)] {
        let Ok(value) = std::env::var(var) else {
            continue;
        };
        let mut parts = value.split_whitespace();
        let Some(command) = parts.next() else {
            continue;
        };
        let exists = std::path::Path::new(command).is_absolute() || binary_exists(command);
        if !exists {
            continue;
        }
        let mut args: Vec<String> = parts.map(str::to_string).collect();
        if add_e && args.is_empty() {
            args.push("-e".to_string());
        }
        return Some(TerminalConfig {
            command: command.to_string(),
            args,
        });
    }

    if binary_exists("xdg-terminal-exec") {
        return Some(TerminalConfig {
            command: "xdg-terminal-exec".to_string(),
            args: Vec::new(),
        });
    }

    None
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct LspConfig {
    /// Enables LSP
    pub enable: bool,
    /// Display LSP messagess from $/progress below statusline
    pub display_progress_messages: bool,
    /// Display LSP messages from window/showMessage below statusline
    pub display_messages: bool,
    /// Enable automatic pop up of signature help (parameter hints)
    pub auto_signature_help: bool,
    /// Display docs under signature help popup
    pub display_signature_help_docs: bool,
    /// Close the signature help popup after this many milliseconds without a refresh.
    /// `0` disables the timeout (the popup stays until mode change / empty response).
    pub signature_help_timeout: u64,
    /// Display inlay hints
    pub display_inlay_hints: bool,
    /// Automatically highlight symbol references at the cursor.
    pub auto_document_highlight: bool,
    /// Maximum displayed length of inlay hints (excluding the added trailing `…`).
    /// If it's `None`, there's no limit
    pub inlay_hints_length_limit: Option<NonZeroU8>,
    /// Display document color swatches
    pub display_color_swatches: bool,
    /// Whether to enable snippet support
    pub snippets: bool,
    /// Whether to include declaration in the goto reference query
    pub goto_reference_include_declaration: bool,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            enable: true,
            display_progress_messages: false,
            display_messages: true,
            auto_signature_help: true,
            display_signature_help_docs: true,
            signature_help_timeout: 0,
            display_inlay_hints: false,
            auto_document_highlight: false,
            inlay_hints_length_limit: None,
            snippets: true,
            goto_reference_include_declaration: true,
            display_color_swatches: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct SearchConfig {
    /// Smart case: Case insensitive searching unless pattern contains upper case characters. Defaults to true.
    pub smart_case: bool,
    /// Whether the search should wrap after depleting the matches. Default to true.
    pub wrap_around: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct StatusLineConfig {
    pub left: Vec<StatusLineElement>,
    pub center: Vec<StatusLineElement>,
    pub right: Vec<StatusLineElement>,
    pub separator: String,
    pub mode: ModeConfig,
    pub diagnostics: Vec<Severity>,
    pub workspace_diagnostics: Vec<Severity>,
}

impl Default for StatusLineConfig {
    fn default() -> Self {
        use StatusLineElement as E;

        Self {
            left: vec![
                E::Mode,
                E::Spinner,
                E::FileName,
                E::ReadOnlyIndicator,
                E::FileModificationIndicator,
                E::Debug,
            ],
            center: vec![],
            right: vec![
                E::Diagnostics,
                E::Selections,
                E::Register,
                E::Position,
                E::FileEncoding,
            ],
            separator: String::from("│"),
            mode: ModeConfig::default(),
            diagnostics: vec![Severity::Warning, Severity::Error],
            workspace_diagnostics: vec![Severity::Warning, Severity::Error],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct ModeConfig {
    pub normal: String,
    pub insert: String,
    pub select: String,
}

impl Default for ModeConfig {
    fn default() -> Self {
        Self {
            normal: String::from("NOR"),
            insert: String::from("INS"),
            select: String::from("SEL"),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatusLineElement {
    /// The editor mode (Normal, Insert, Visual/Selection)
    Mode,

    /// The LSP activity spinner
    Spinner,

    /// The file basename (the leaf of the open file's path)
    FileBaseName,

    /// The relative file path
    FileName,

    /// The file absolute path
    FileAbsolutePath,

    // The file modification indicator
    FileModificationIndicator,

    /// An indicator that shows `"[readonly]"` when a file cannot be written
    ReadOnlyIndicator,

    /// The file encoding
    FileEncoding,

    /// The file line endings (CRLF or LF)
    FileLineEnding,

    /// The file indentation style
    FileIndentStyle,

    /// The file type (language ID or "text")
    FileType,

    /// A summary of the number of errors and warnings
    Diagnostics,

    /// A summary of the number of errors and warnings on file and workspace
    WorkspaceDiagnostics,

    /// The number of selections (cursors)
    Selections,

    /// The number of characters currently in primary selection
    PrimarySelectionLength,

    /// The cursor position
    Position,

    /// The separator string
    Separator,

    /// The cursor position as a percent of the total file
    PositionPercentage,

    /// The total line numbers of the current file
    TotalLineNumbers,

    /// A single space
    Spacer,

    /// Current version control information
    VersionControl,

    /// Indicator for selected register
    Register,

    /// The base of current working directory
    CurrentWorkingDirectory,

    /// Indicator for when code actions are available
    CodeActionHint,

    /// Active debug session status (`DBG ...`).
    Debug,
}

// Cursor shape is read and used on every rendered frame and so needs
// to be fast. Therefore we avoid a hashmap and use an enum indexed array.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorShapeConfig([CursorKind; 3]);

impl CursorShapeConfig {
    pub fn from_mode(&self, mode: Mode) -> CursorKind {
        self.get(mode as usize).copied().unwrap_or_default()
    }
}

impl<'de> Deserialize<'de> for CursorShapeConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let m = HashMap::<Mode, CursorKind>::deserialize(deserializer)?;
        let into_cursor = |mode: Mode| m.get(&mode).copied().unwrap_or_default();
        Ok(CursorShapeConfig([
            into_cursor(Mode::Normal),
            into_cursor(Mode::Select),
            into_cursor(Mode::Insert),
        ]))
    }
}

impl Serialize for CursorShapeConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        let modes = [Mode::Normal, Mode::Select, Mode::Insert];
        for mode in modes {
            map.serialize_entry(&mode, &self.from_mode(mode))?;
        }
        map.end()
    }
}

impl std::ops::Deref for CursorShapeConfig {
    type Target = [CursorKind; 3];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Default for CursorShapeConfig {
    fn default() -> Self {
        Self([CursorKind::Block; 3])
    }
}

/// bufferline render modes
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BufferLine {
    /// Don't render bufferline
    #[default]
    Never,
    /// Always render
    Always,
    /// Only if multiple buffers are open
    Multiple,
}

/// 焦点移动的作用域（`[editor] focus-scope`）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FocusScope {
    /// 纯几何：按屏幕位置找最近的方向邻居，可以跨组（旧行为）
    #[default]
    Geometry,
    /// **组是导航的最小单位**：方向移动只在最近的组内部生效，走到组边界就停住；
    /// 跨组用 `p` / `P` / `Tab`（Pane 模式的环切），或临时切回 `geometry`。
    Group,
}

/// 折叠候选来源（`[editor] fold-method`）。
///
/// `indent` = 缩进启发式（默认，零语言工作量）；`manual` = 只认手动折；
/// `tree-sitter` / `lsp` 已能解析，P0 行为暂按 `indent` 兜底。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FoldMethod {
    /// 缩进启发式（默认）
    #[default]
    Indent,
    /// 只用手动折叠（`zf`/`za`），不自动推导
    Manual,
    /// tree-sitter `folds.scm`（P1，未实现 ⇒ 回退 indent）
    TreeSitter,
    /// LSP `textDocument/foldingRange`（P2，未实现 ⇒ 回退 indent）
    Lsp,
}

/// gutter 里的折叠标记列（`[editor] fold-column`）。
///
/// - `auto`（默认）：**文档已有折叠时**才占一列；`▶` = 折叠头行，`▼` = 可折但没折。
///   没有折叠的文件不多占屏幕一列。
/// - `always`：永远占一列，`▼` 一开始就能看到（vim 的 `foldcolumn` 手感）。
/// - `hide`：不占列、不画标记。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FoldColumn {
    /// 有折叠时才显示（默认）
    #[default]
    Auto,
    /// 永远显示
    Always,
    /// 不显示
    Hide,
}

/// 光标/搜索闯进折叠区时怎么办（`[editor] fold-jump`）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FoldJump {
    /// 自动展开（默认，vim `foldopen` 手感：任何时候都看得见光标）
    #[default]
    Open,
    /// 跳过折叠区：把光标钳到折叠头行尾，折叠保持关着
    Skip,
}

/// 聚焦提示方式（`[editor] focus-indicator`）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FocusIndicator {
    /// 共享 1 格边框槽：叶子几何固定，只有聚焦叶子画边框（终端尺寸稳定）
    #[default]
    Frame,
    /// Zellij 紧凑样式：外边缘无框，只在相邻 pane 分割处画共享分隔线，聚焦相邻高亮
    Compact,
    /// 不画边框：叶子始终占满区域，靠光标定位焦点
    None,
}

impl std::str::FromStr for FocusScope {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "geometry" | "geometric" | "geo" => Ok(Self::Geometry),
            "group" | "groups" => Ok(Self::Group),
            _ => anyhow::bail!("focus-scope can only be `geometry` or `group` (got '{s}')"),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineNumber {
    /// Show absolute line number
    Absolute,

    /// If focused and in normal/select mode, show relative line number to the primary cursor.
    /// If unfocused or in insert mode, show absolute line number.
    Relative,
}

impl std::str::FromStr for LineNumber {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "absolute" | "abs" => Ok(Self::Absolute),
            "relative" | "rel" => Ok(Self::Relative),
            _ => anyhow::bail!("Line number can only be `absolute` or `relative`."),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GutterType {
    /// Show diagnostics and other features like breakpoints
    Diagnostics,
    /// Show line numbers
    LineNumbers,
    /// Show one blank space
    Spacer,
    /// Highlight local changes
    Diff,
    /// Indicator for when code actions are available
    CodeActionHint,
}

impl std::str::FromStr for GutterType {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "diagnostics" => Ok(Self::Diagnostics),
            "spacer" => Ok(Self::Spacer),
            "line-numbers" => Ok(Self::LineNumbers),
            "diff" => Ok(Self::Diff),
            "code-action-hint" => Ok(Self::CodeActionHint),
            _ => anyhow::bail!(
                "Gutter type can only be `diagnostics`, `spacer`, `line-numbers` or `diff`."
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WhitespaceConfig {
    pub render: WhitespaceRender,
    pub characters: WhitespaceCharacters,
}

impl Default for WhitespaceConfig {
    fn default() -> Self {
        Self {
            render: WhitespaceRender::Basic(WhitespaceRenderValue::None),
            characters: WhitespaceCharacters::default(),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, rename_all = "kebab-case")]
pub enum WhitespaceRender {
    Basic(WhitespaceRenderValue),
    Specific {
        default: Option<WhitespaceRenderValue>,
        space: Option<WhitespaceRenderValue>,
        nbsp: Option<WhitespaceRenderValue>,
        nnbsp: Option<WhitespaceRenderValue>,
        tab: Option<WhitespaceRenderValue>,
        newline: Option<WhitespaceRenderValue>,
    },
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WhitespaceRenderValue {
    None,
    // TODO
    // Selection,
    All,
}

impl WhitespaceRender {
    pub fn space(&self) -> WhitespaceRenderValue {
        match *self {
            Self::Basic(val) => val,
            Self::Specific { default, space, .. } => {
                space.or(default).unwrap_or(WhitespaceRenderValue::None)
            }
        }
    }
    pub fn nbsp(&self) -> WhitespaceRenderValue {
        match *self {
            Self::Basic(val) => val,
            Self::Specific { default, nbsp, .. } => {
                nbsp.or(default).unwrap_or(WhitespaceRenderValue::None)
            }
        }
    }
    pub fn nnbsp(&self) -> WhitespaceRenderValue {
        match *self {
            Self::Basic(val) => val,
            Self::Specific { default, nnbsp, .. } => {
                nnbsp.or(default).unwrap_or(WhitespaceRenderValue::None)
            }
        }
    }
    pub fn tab(&self) -> WhitespaceRenderValue {
        match *self {
            Self::Basic(val) => val,
            Self::Specific { default, tab, .. } => {
                tab.or(default).unwrap_or(WhitespaceRenderValue::None)
            }
        }
    }
    pub fn newline(&self) -> WhitespaceRenderValue {
        match *self {
            Self::Basic(val) => val,
            Self::Specific {
                default, newline, ..
            } => newline.or(default).unwrap_or(WhitespaceRenderValue::None),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct AutoSave {
    /// Auto save after a delay in milliseconds. Defaults to disabled.
    #[serde(default)]
    pub after_delay: AutoSaveAfterDelay,
    /// Auto save on focus lost. Defaults to false.
    #[serde(default)]
    pub focus_lost: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AutoSaveAfterDelay {
    #[serde(default)]
    /// Enable auto save after delay. Defaults to false.
    pub enable: bool,
    #[serde(default = "default_auto_save_delay")]
    /// Time delay in milliseconds. Defaults to [DEFAULT_AUTO_SAVE_DELAY].
    pub timeout: u64,
}

impl Default for AutoSaveAfterDelay {
    fn default() -> Self {
        Self {
            enable: false,
            timeout: DEFAULT_AUTO_SAVE_DELAY,
        }
    }
}

fn default_auto_save_delay() -> u64 {
    DEFAULT_AUTO_SAVE_DELAY
}

fn deserialize_auto_save<'de, D>(deserializer: D) -> Result<AutoSave, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize, Serialize)]
    #[serde(untagged, deny_unknown_fields, rename_all = "kebab-case")]
    enum AutoSaveToml {
        EnableFocusLost(bool),
        AutoSave(AutoSave),
    }

    match AutoSaveToml::deserialize(deserializer)? {
        AutoSaveToml::EnableFocusLost(focus_lost) => Ok(AutoSave {
            focus_lost,
            ..Default::default()
        }),
        AutoSaveToml::AutoSave(auto_save) => Ok(auto_save),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WhitespaceCharacters {
    pub space: char,
    pub nbsp: char,
    pub nnbsp: char,
    pub tab: char,
    pub tabpad: char,
    pub newline: char,
}

impl Default for WhitespaceCharacters {
    fn default() -> Self {
        Self {
            space: '·',   // U+00B7
            nbsp: '⍽',    // U+237D
            nnbsp: '␣',   // U+2423
            tab: '→',     // U+2192
            newline: '⏎', // U+23CE
            tabpad: ' ',
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct IndentGuidesConfig {
    pub render: bool,
    pub character: char,
    pub skip_levels: u8,
}

impl Default for IndentGuidesConfig {
    fn default() -> Self {
        Self {
            skip_levels: 0,
            render: false,
            character: '│',
        }
    }
}

/// Line ending configuration.
#[derive(Default, Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineEndingConfig {
    /// The platform's native line ending.
    ///
    /// `crlf` on Windows, otherwise `lf`.
    #[default]
    Native,
    /// Line feed.
    LF,
    /// Carriage return followed by line feed.
    Crlf,
    /// Form feed.
    #[cfg(feature = "unicode-lines")]
    FF,
    /// Carriage return.
    #[cfg(feature = "unicode-lines")]
    CR,
    /// Next line.
    #[cfg(feature = "unicode-lines")]
    Nel,
}

impl From<LineEndingConfig> for LineEnding {
    fn from(line_ending: LineEndingConfig) -> Self {
        match line_ending {
            LineEndingConfig::Native => NATIVE_LINE_ENDING,
            LineEndingConfig::LF => LineEnding::LF,
            LineEndingConfig::Crlf => LineEnding::Crlf,
            #[cfg(feature = "unicode-lines")]
            LineEndingConfig::FF => LineEnding::FF,
            #[cfg(feature = "unicode-lines")]
            LineEndingConfig::CR => LineEnding::CR,
            #[cfg(feature = "unicode-lines")]
            LineEndingConfig::Nel => LineEnding::Nel,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PopupBorderConfig {
    None,
    All,
    Popup,
    Menu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct WordCompletion {
    pub enable: bool,
    pub trigger_length: NonZeroU8,
}

impl Default for WordCompletion {
    fn default() -> Self {
        Self {
            enable: true,
            trigger_length: NonZeroU8::new(7).unwrap(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        // Clipboard detection probes PATH; serde's `#[serde(default)]` on this struct
        // calls Default again for every parse, so cache the constructed value instead
        // of rescanning PATH each time.
        static DEFAULT: std::sync::LazyLock<Config> =
            std::sync::LazyLock::new(Config::default_uncached);
        DEFAULT.clone()
    }
}

impl Config {
    fn default_uncached() -> Self {
        Self {
            scrolloff: 5,
            scroll_lines: 3,
            mouse: true,
            mouse_yank_register: '*',
            shell: if cfg!(windows) {
                vec!["cmd".to_owned(), "/C".to_owned()]
            } else {
                vec!["sh".to_owned(), "-c".to_owned()]
            },
            line_number: LineNumber::Absolute,
            cursorline: false,
            cursorcolumn: false,
            gutters: GutterConfig::default(),
            middle_click_paste: true,
            auto_pairs: AutoPairConfig::default(),
            auto_completion: true,
            path_completion: true,
            word_completion: WordCompletion::default(),
            auto_format: true,
            default_yank_register: '"',
            auto_save: AutoSave::default(),
            idle_timeout: Duration::from_millis(250),
            completion_timeout: Duration::from_millis(250),
            preview_completion_insert: true,
            completion_trigger_len: 2,
            auto_info: true,
            js_layout_change_batch: false,
            focus_scope: FocusScope::default(),
            focus_indicator: FocusIndicator::default(),
            fold_method: FoldMethod::default(),
            fold_jump: FoldJump::default(),
            fold_min_lines: 2,
            fold_persist: true,
            fold_column: FoldColumn::default(),
            file_picker: FilePickerConfig::default(),
            file_explorer: FileExplorerConfig::default(),
            statusline: StatusLineConfig::default(),
            cursor_shape: CursorShapeConfig::default(),
            true_color: false,
            undercurl: false,
            search: SearchConfig::default(),
            lsp: LspConfig::default(),
            // 外部终端探测要扫 PATH（WSL 下 /mnt/c 目录很慢），只在 DAP
            // externalTerminal 真正需要时由使用方调用 `get_terminal_provider()`。
            terminal: None,
            rulers: Vec::new(),
            whitespace: WhitespaceConfig::default(),
            bufferline: BufferLine::default(),
            indent_guides: IndentGuidesConfig::default(),
            color_modes: false,
            soft_wrap: SoftWrap {
                enable: Some(false),
                ..SoftWrap::default()
            },
            text_width: 80,
            completion_replace: false,
            continue_comments: true,
            workspace_lsp_roots: Vec::new(),
            default_line_ending: LineEndingConfig::default(),
            insert_final_newline: true,
            atomic_save: true,
            trim_final_newlines: false,
            trim_trailing_whitespace: false,
            smart_tab: Some(SmartTabConfig::default()),
            popup_border: PopupBorderConfig::None,
            indent_heuristic: IndentationHeuristic::default(),
            jump_label_alphabet: ('a'..='z').collect(),
            inline_diagnostics: InlineDiagnosticsConfig::default(),
            end_of_line_diagnostics: DiagnosticFilter::Enable(Severity::Hint),
            clipboard_provider: ClipboardProvider::default(),
            editor_config: true,
            rainbow_brackets: false,
            kitty_keyboard_protocol: Default::default(),
            buffer_picker: BufferPickerConfig::default(),
            workspace_trust: WorkspaceTrustConfig::default(),
        }
    }
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            wrap_around: true,
            smart_case: true,
        }
    }
}

/// 断点类型**只有一份**：`helix_dap::breakpoints::Breakpoint`。
///
/// 这里只做 re-export（而不是本地再定义一遍）—— 之前 `Editor.breakpoints` 与本 crate 的
/// `Breakpoint` 两张表搞出了"谁推 setBreakpoints / 谁回填 verified"的两处真相。
pub use helix_dap::breakpoints::Breakpoint;

/// 核心持有的调试输出行（事件与构建输出都写入这里，供只读 Output buffer 渲染）。
#[derive(Debug, Clone)]
pub struct DebugOutputLine {
    /// 对外会话 id（构建输出为 0）。
    pub session: u64,
    pub category: String,
    pub text: String,
}

pub const DEBUG_OUTPUT_CAP: usize = 4096;

/// 待 UI 处理的 DAP `runInTerminal` 反向请求。
///
/// `Editor` 不依赖 helix-js / compositor，不能自己起 pty；这里只排队，由
/// `application.rs::pump_term_events` 交给外部终端兜底。
#[derive(Debug, Clone)]
pub struct DapTerminalRequest {
    /// 对插件可见的会话 id（`debug_adapters.public_id`）。
    pub id: u64,
    /// slotmap 内部 id，回复 adapter 时用。
    pub adapter_id: DebugAdapterId,
    pub request_seq: u64,
    pub command: String,
    pub arguments: dap::requests::RunInTerminalArguments,
    /// launch 配置里的 `console`。
    pub console: Option<String>,
}

/// 内置调试面板布局预设（`:debug-layout`）。
///
/// 状态只驻留内存；不写项目/用户配置文件。`None` 表示关闭调试管理的
/// `inspect` 与 DAP `terminal` 槽位（`default` 是它的别名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DebugLayoutPreset {
    #[default]
    Full,
    Variables,
    Output,
    Assembly,
    Memory,
    Exceptions,
    None,
}

impl DebugLayoutPreset {
    pub const ALL: &'static [Self] = &[
        Self::Full,
        Self::Variables,
        Self::Output,
        Self::Assembly,
        Self::Memory,
        Self::Exceptions,
        Self::None,
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "variables" => Some(Self::Variables),
            "output" => Some(Self::Output),
            "assembly" => Some(Self::Assembly),
            "memory" => Some(Self::Memory),
            "exceptions" => Some(Self::Exceptions),
            "none" | "default" => Some(Self::None),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Variables => "variables",
            Self::Output => "output",
            Self::Assembly => "assembly",
            Self::Memory => "memory",
            Self::Exceptions => "exceptions",
            Self::None => "none",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Full => "source + variables inspect + bottom terminal slot",
            Self::Variables => "source + variables inspect slot",
            Self::Output => "source + output inspect slot",
            Self::Assembly => "source + disassembly inspect slot",
            Self::Memory => "source + memory inspect slot",
            Self::Exceptions => "source + exceptions inspect slot",
            Self::None => "close debug inspect/terminal slots (alias: default)",
        }
    }
}

/// 需要异步请求的 DAP 动作（见 [`Editor::dap_intents`]）。
///
/// 只放"命令/Picker 期间产生、必须等 adapter 回包"的动作；能用
/// `jobs.callback(async { … })` 直接派发的不进这里。
#[derive(Debug, Clone)]
pub enum DapIntent {
    /// 把某个文件的断点推给 adapter 并回填 `verified/id/message`
    SyncBreakpoints(std::path::PathBuf),
    /// 一条"标准请求"：`kind` 用 `helix.dap.*` 的成员名（`continue`/`next`/`step_in`/
    /// `terminate`/`restart`/`pause`…），`params` 同 API 参数形状。
    ///
    /// 这样命令层（键位命令 + `:` 命令）都不必碰 `Jobs`，派发侧直接复用 `helix.dap.*`
    /// 那条路径 —— 一套实现，两条入口。
    Request {
        kind: String,
        params: serde_json::Value,
    },
    /// 切换当前线程：拉栈帧 + 跳第一个帧
    SwitchThread(helix_dap::ThreadId),
    /// 变量视图：拉 scopes + variables 后渲染只读 scratch buffer。
    /// `focus = true` 打开/聚焦；`false` 只刷新已打开的 buffer。
    Variables { frame_id: usize, focus: bool },
    /// 发 `launch`/`attach`（在客户端插入注册表**之后**；debugpy 要等 configurationDone）
    StartRequest {
        /// Public session id this launch/attach belongs to.
        session: u64,
        request: String,
        args: serde_json::Value,
    },
    /// 延迟应用调试布局（在 `helix-term` 握有 compositor/layout tree 时消费）。
    ///
    /// `preset = None` 表示自动应用最近一次的预设（默认 `full`）；`session` 是对外会话 id，
    /// 用来按调试会话重置 `auto_applied` / `:debug-layout none` 的抑制状态。
    /// 每个调试会话首次 start/stop 排队一次；是否真正应用由 `auto_applied` 与抑制状态决定。
    ApplyLayout {
        preset: Option<DebugLayoutPreset>,
        session: u64,
    },
}

use futures_util::stream::{Flatten, Once};

type Diagnostics = BTreeMap<Uri, Vec<(lsp::Diagnostic, DiagnosticProvider)>>;

pub struct Editor {
    /// Current editing mode.
    pub mode: Mode,
    /// "跑到光标"用的**临时断点**（path, row）。命中后由 `Event::Stopped` 摘掉，
    /// 所以它不会残留在用户的断点表里。
    pub debug_temp_breakpoint: Option<(std::path::PathBuf, usize)>,
    /// 调试会话**自己打开**的文档（停下时跳进去的源文件、`:debug-log` 的临时 buffer）。
    /// 会话结束就关掉它们 —— 否则单步进几层 libc 之后左边会堆一列 buffer。
    pub debug_opened_docs: std::collections::HashSet<DocumentId>,
    /// 会话**开始时**已经开着的文档。这些永远不自动关（用户自己的文件）。
    pub debug_docs_before: std::collections::HashSet<DocumentId>,
    /// 调试输出日志（核心状态；`:debug-output` 渲染它）。有界队列，超上限丢最旧。
    pub debug_output: VecDeque<DebugOutputLine>,
    /// watch 表达式（核心状态；`:debug-variables` 的 Watches 区渲染它）。
    pub debug_watches: Vec<String>,
    /// 调试只读 scratch buffer 文档 id（键：output/variables/disassembly/memory/exceptions）。
    pub debug_views: HashMap<String, DocumentId>,
    /// 当前变量/监视 buffer 文档 id（停止事件据此决定是否刷新）。
    pub debug_variables_doc: Option<DocumentId>,
    /// `:debug-log` 用的那个临时 buffer（**复用**，不然每敲一次就多一个无名 buffer）。
    pub debug_log_doc: Option<DocumentId>,
    /// `:debug-source` 用的临时 buffer（复用：adapter 源码每次覆盖同一个窗口）。
    pub debug_source_doc: Option<DocumentId>,
    /// `?`（调试键位速查）用的临时 buffer，同样复用。
    pub debug_help_doc: Option<DocumentId>,
    /// `:keys`（当前层完整键位表）的临时 buffer，同样复用。
    pub keys_help_doc: Option<DocumentId>,
    /// `:server doctor` 的自检报告 buffer，同样复用。
    pub server_doctor_doc: Option<DocumentId>,
    /// `:server log` 的日志尾 buffer，同样复用。
    pub server_log_doc: Option<DocumentId>,
    /// `:server status`（含"上次失败"）的 buffer，同样复用。
    pub server_status_doc: Option<DocumentId>,
    /// `:server sync` 的对齐报告 buffer，同样复用。
    pub server_sync_doc: Option<DocumentId>,
    /// 会话级 server service（由 Application 注入；没有则命令回退到无状态路径）。
    pub server_service: Option<std::sync::Arc<helix_servers::service::ServerService>>,
    pub views: SessionViews,
    pub next_document_id: DocumentId,
    /// 打开着的文档。容器序退化为注册/全局快照顺序（新文档追加到末尾）；
    /// 屏幕上的 bufferline 顺序由各 view 的 `pane_buffers` 独立维护，
    /// 插件 `buffer.list()` 仍读这里。
    pub documents: IndexMap<DocumentId, Document>,

    // We Flatten<> to resolve the inner DocumentSavedEventFuture. For that we need a stream of streams, hence the Once<>.
    // https://stackoverflow.com/a/66875668
    pub saves: HashMap<DocumentId, UnboundedSender<Once<DocumentSavedEventFuture>>>,
    pub save_queue: SelectAll<Flatten<UnboundedReceiverStream<Once<DocumentSavedEventFuture>>>>,
    pub write_count: usize,

    pub count: Option<std::num::NonZeroUsize>,
    pub selected_register: Option<char>,
    pub registers: Registers,
    pub macro_recording: Option<(char, Vec<KeyEvent>)>,
    pub macro_replaying: Vec<char>,
    pub language_servers: helix_lsp::Registry,
    pub diagnostics: Diagnostics,
    pub diff_providers: DiffProviderRegistry,
    /// 诊断标记图标覆盖集（severity 名 → 图标字符；由 helix-term 从 JS 同步）。
    pub diagnostic_icons: HashMap<String, String>,
    /// 诊断变更后待发 JS 事件的文档 id（去重；由应用层 render drain）。
    pending_diagnostics: Vec<u64>,
    /// advice 抑制计数（raw 原生命令执行期间跳过 advice；原 helix-term thread_local）。
    pub advice_suppress: u32,

    pub debug_adapters: dap::registry::Registry,
    /// `status_msg` 的**设置时刻**：用来区分"刚设置的用户/插件消息"和"早就该被进度收尾清掉的旧消息"。
    pub status_set_at: Option<std::time::Instant>,
    /// 待派发的 DAP 动作（命令层与 Picker 回调只"排队"，由事件循环统一变成异步任务）。
    ///
    /// 为什么需要队列：命令与 Picker 回调都是**同步**的，手上只有 `&mut Editor`；
    /// DAP 请求必须异步（不能 `block_on` 卡 UI）。唯一同时握有 `&mut Editor` 与 `&mut Jobs`
    /// 的地方是事件循环的 `pump_term_events`，所以"排队 → 那边派发"是唯一不引入新债的接法。
    pub dap_intents: Vec<DapIntent>,
    /// 待发给 JS 的 DAP 事件（`(事件名, JSON payload)`）。`Editor` 不依赖 `helix-js`，
    /// 所以这里只排队，由 `application.rs::pump_term_events` 交给 `helix_js::dap::emit_event`。
    pub pending_dap_events: Vec<(String, String)>,
    /// 待 UI 处理的 `runInTerminal`（见 [`DapTerminalRequest`]）。
    pub dap_terminal_requests: Vec<DapTerminalRequest>,
    pub breakpoints: helix_dap::breakpoints::BreakpointStore,

    pub syn_loader: Arc<ArcSwap<syntax::Loader>>,
    pub theme_loader: Arc<theme::Loader>,
    /// last_theme is used for theme previews. We store the current theme here,
    /// and if previewing is cancelled, we can return to it.
    pub last_theme: Option<Theme>,
    /// The currently applied editor theme. While previewing a theme, the previewed theme
    /// is set here.
    pub theme: Theme,

    /// The primary Selection prior to starting a goto_line_number preview. This is
    /// restored when the preview is aborted, or added to the jumplist when it is
    /// confirmed.
    pub last_selection: Option<Selection>,

    pub status_msg: Option<(Cow<'static, str>, Severity)>,
    /// The most recent error set via [`Editor::set_error`], for `:yank-error` to copy.
    /// Only errors are recorded (not warnings); each new error overwrites the previous one.
    pub last_error: Option<Cow<'static, str>>,
    pub autoinfo: Option<Info>,

    pub config: Arc<dyn DynAccess<Config>>,
    pub auto_pairs: Option<AutoPairs>,

    pub idle_timer: Pin<Box<Sleep>>,
    redraw_timer: Pin<Box<Sleep>>,
    /// `lsp.signature-help-timeout` 的到期计时；0/未显示时保持远期。
    signature_help_timer: Pin<Box<Sleep>>,
    last_motion: Option<Motion>,
    pub last_completion: Option<CompleteAction>,
    pub last_cwd: Option<PathBuf>,
    pub dir_stack: VecDeque<PathBuf>,

    pub exit_code: i32,

    pub config_events: (UnboundedSender<ConfigEvent>, UnboundedReceiver<ConfigEvent>),
    pub needs_redraw: bool,
    /// Cached position of the cursor calculated during rendering.
    /// The content of `cursor_cache` is returned by `Editor::cursor` if
    /// set to `Some(_)`. The value will be cleared after it's used.
    /// If `cursor_cache` is `None` then the `Editor::cursor` function will
    /// calculate the cursor position.
    ///
    /// `Some(None)` represents a cursor position outside of the visible area.
    /// This will just cause `Editor::cursor` to return `None`.
    ///
    /// This cache is only a performance optimization to
    /// avoid calculating the cursor position multiple
    /// times during rendering and should not be set by other functions.
    pub handlers: Handlers,

    pub mouse_down_range: Option<Range>,
    pub cursor_cache: CursorCache,
    pub workspace_trust: WorkspaceTrust,
    /// 上层 crate（helix-term）的会话级扩展对象，按类型存一份。
    extensions: RefCell<HashMap<std::any::TypeId, Box<dyn std::any::Any>>>,
}

pub type Motion = Box<dyn Fn(&mut Editor)>;

#[derive(Debug)]
pub enum EditorEvent {
    DocumentSaved(DocumentSavedEventResult),
    ConfigEvent(ConfigEvent),
    LanguageServerMessage((LanguageServerId, Call)),
    DebuggerEvent((DebugAdapterId, dap::Payload)),
    IdleTimer,
    SignatureHelpTimeout,
    Redraw,
}

#[derive(Debug, Clone)]
pub enum ConfigEvent {
    Refresh,
    /// `:config-reload all`：先重读 setup/配置，再重跑 init.js + 全部插件脚本。
    RefreshAndReloadPlugins,
    Update(Box<Config>),
    ThemeChanged,
}

enum ThemeAction {
    Set,
    Preview,
}

#[derive(Debug, Clone)]
pub enum CompleteAction {
    Triggered,
    /// A savepoint of the currently selected completion. The savepoint
    /// MUST be restored before sending any event to the LSP
    Selected {
        savepoint: Arc<SavePoint>,
    },
    Applied {
        trigger_offset: usize,
        changes: Vec<Change>,
        placeholder: bool,
    },
}

#[derive(Debug, Copy, Clone)]
pub enum Action {
    Load,
    Replace,
    HorizontalSplit,
    VerticalSplit,
}

impl Action {
    /// Whether to align the view to the cursor after executing this action
    pub fn align_view(&self, view: &View, new_doc: DocumentId) -> bool {
        !matches!((self, view.doc == new_doc), (Action::Load, false))
    }
}

/// Error thrown on failed document closed
#[derive(Debug)]
pub enum CloseError {
    /// Document doesn't exist
    DoesNotExist,
    /// Buffer is modified
    BufferModified(String),
    /// Document failed to save
    SaveError(anyhow::Error),
}

/// 关闭一个 view 时失去最后引用、需要一并处理的文档。
#[derive(Debug, Default, Clone)]
pub struct ViewRemovalOrphans {
    pub unmodified: Vec<DocumentId>,
    pub modified: Vec<(DocumentId, String)>,
}

impl Editor {
    pub fn new(
        theme_loader: Arc<theme::Loader>,
        syn_loader: Arc<ArcSwap<syntax::Loader>>,
        config: Arc<dyn DynAccess<Config>>,
        handlers: Handlers,
        workspace_trust: WorkspaceTrust,
    ) -> Self {
        let language_servers = helix_lsp::Registry::new(syn_loader.clone());
        let conf = config.load();
        let auto_pairs = (&conf.auto_pairs).into();

        Self {
            mode: Mode::Normal,
            status_set_at: None,
            debug_temp_breakpoint: None,
            debug_opened_docs: Default::default(),
            debug_docs_before: Default::default(),
            debug_output: VecDeque::new(),
            debug_watches: Vec::new(),
            debug_views: HashMap::new(),
            debug_variables_doc: None,
            debug_log_doc: None,
            debug_source_doc: None,
            debug_help_doc: None,
            keys_help_doc: None,
            server_doctor_doc: None,
            server_service: None,
            server_log_doc: None,
            server_status_doc: None,
            server_sync_doc: None,
            views: SessionViews::new(),
            next_document_id: DocumentId::default(),
            documents: IndexMap::new(),
            saves: HashMap::new(),
            save_queue: SelectAll::new(),
            write_count: 0,
            count: None,
            selected_register: None,
            macro_recording: None,
            macro_replaying: Vec::new(),
            theme: theme_loader.default(),
            language_servers,
            diagnostics: Diagnostics::new(),
            diff_providers: DiffProviderRegistry::default(),
            debug_adapters: dap::registry::Registry::new(),
            breakpoints: helix_dap::breakpoints::BreakpointStore::new(),
            dap_intents: Vec::new(),
            pending_dap_events: Vec::new(),
            dap_terminal_requests: Vec::new(),
            syn_loader,
            theme_loader,
            last_theme: None,
            last_selection: None,
            registers: Registers::new(Box::new(arc_swap::access::Map::new(
                Arc::clone(&config),
                |config: &Config| &config.clipboard_provider,
            ))),
            status_msg: None,
            last_error: None,
            autoinfo: None,
            diagnostic_icons: HashMap::new(),
            pending_diagnostics: Vec::new(),
            advice_suppress: 0,
            idle_timer: Box::pin(sleep(conf.idle_timeout)),
            redraw_timer: Box::pin(sleep(Duration::MAX)),
            signature_help_timer: Box::pin(sleep(Duration::MAX)),
            last_motion: None,
            last_completion: None,
            last_cwd: None,
            config,
            auto_pairs,
            exit_code: 0,
            config_events: unbounded_channel(),
            needs_redraw: false,
            handlers,
            mouse_down_range: None,
            cursor_cache: CursorCache::default(),
            dir_stack: VecDeque::with_capacity(DIR_STACK_CAP),
            workspace_trust,
            extensions: RefCell::new(HashMap::new()),
        }
    }

    /// 排队一个待发 `lsp-diagnostics` JS 事件的文档 id（去重）。
    pub fn queue_diagnostics(&mut self, doc_id: u64) {
        if !self.pending_diagnostics.contains(&doc_id) {
            self.pending_diagnostics.push(doc_id);
        }
    }

    /// 取走待发诊断事件文档 id。
    pub fn take_pending_diagnostics(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.pending_diagnostics)
    }

    /// 取本编辑器的按类型扩展对象（不存在则 `Default::default()`）。
    pub fn with_extension<T: 'static + Default, R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut ext = self.extensions.borrow_mut();
        let slot = ext
            .entry(std::any::TypeId::of::<T>())
            .or_insert_with(|| Box::new(T::default()));
        f(slot
            .downcast_mut::<T>()
            .expect("editor extension type mismatch"))
    }

    pub fn popup_border(&self) -> bool {
        self.config().popup_border == PopupBorderConfig::All
            || self.config().popup_border == PopupBorderConfig::Popup
    }

    pub fn menu_border(&self) -> bool {
        self.config().popup_border == PopupBorderConfig::All
            || self.config().popup_border == PopupBorderConfig::Menu
    }

    pub fn apply_motion<F: Fn(&mut Self) + 'static>(&mut self, motion: F) {
        motion(self);
        self.last_motion = Some(Box::new(motion));
    }

    pub fn repeat_last_motion(&mut self, count: usize) {
        if let Some(motion) = self.last_motion.take() {
            for _ in 0..count {
                motion(self);
            }
            self.last_motion = Some(motion);
        }
    }
    /// Current editing mode for the [`Editor`].
    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn config(&self) -> DynGuard<Config> {
        self.config.load()
    }

    /// Call if the config has changed to let the editor update all
    /// relevant members.
    pub fn refresh_config(&mut self, old_config: &Config) {
        let config = self.config();
        self.auto_pairs = (&config.auto_pairs).into();
        self.reset_idle_timer();
        self.reset_signature_help_timer();
        self._refresh();
        helix_event::dispatch(crate::events::ConfigDidChange {
            editor: self,
            old: old_config,
            new: &config,
        })
    }

    pub fn clear_idle_timer(&mut self) {
        // equivalent to internal Instant::far_future() (30 years)
        self.idle_timer
            .as_mut()
            .reset(Instant::now() + Duration::from_secs(86400 * 365 * 30));
    }

    pub fn reset_idle_timer(&mut self) {
        let config = self.config();
        self.idle_timer
            .as_mut()
            .reset(Instant::now() + config.idle_timeout);
    }

    /// signature help 弹层刷新后重新计时；`timeout == 0` ⇒ 保持远期（不自动关闭）。
    pub fn reset_signature_help_timer(&mut self) {
        let timeout = self.config().lsp.signature_help_timeout;
        let deadline = if timeout == 0 {
            Instant::now() + Duration::from_secs(86400 * 365 * 30)
        } else {
            Instant::now() + Duration::from_millis(timeout)
        };
        self.signature_help_timer.as_mut().reset(deadline);
    }

    pub fn clear_signature_help_timer(&mut self) {
        self.signature_help_timer
            .as_mut()
            .reset(Instant::now() + Duration::from_secs(86400 * 365 * 30));
    }

    /// 清状态消息 —— 但**不打断刚设置的那条**。
    ///
    /// 为什么：`application.rs` 在 **LSP 进度结束**时无条件调这个。clangd 这类服务器
    /// 每秒都在结束/开始进度 ⇒ 用户或插件（arsenal 等）刚 echo 的提示会在 ~1s 内被
    /// 抹掉，看起来就是"按了没反应/什么都不提示"（实测 `:echo` 也活不过 1.5s）。
    /// 这里给一个**最短展示时长**：新消息在 2s 内免疫清理；更老的照旧清掉
    /// （进度收尾那条语义不变）。
    pub fn clear_status(&mut self) {
        const MIN_SHOW: std::time::Duration = std::time::Duration::from_secs(2);
        let too_young = self.status_set_at.is_some_and(|t| t.elapsed() < MIN_SHOW);
        if too_young {
            return;
        }
        self.status_msg = None;
        self.status_set_at = None;
    }

    #[inline]
    pub fn set_status<T: Into<Cow<'static, str>>>(&mut self, status: T) {
        let status = status.into();
        log::debug!("editor status: {}", status);
        self.status_set_at = Some(std::time::Instant::now());
        self.status_msg = Some((status, Severity::Info));
    }

    #[inline]
    pub fn set_error<T: Into<Cow<'static, str>>>(&mut self, error: T) {
        let error = error.into();
        log::debug!("editor error: {}", error);
        self.last_error = Some(error.clone());
        self.status_set_at = Some(std::time::Instant::now());
        self.status_msg = Some((error, Severity::Error));
    }

    #[inline]
    pub fn set_warning<T: Into<Cow<'static, str>>>(&mut self, warning: T) {
        let warning = warning.into();
        log::warn!("editor warning: {}", warning);
        self.status_set_at = Some(std::time::Instant::now());
        self.status_msg = Some((warning, Severity::Warning));
    }

    #[inline]
    pub fn get_status(&self) -> Option<(&Cow<'static, str>, &Severity)> {
        self.status_msg.as_ref().map(|(status, sev)| (status, sev))
    }

    /// Returns true if the current status is an error
    #[inline]
    pub fn is_err(&self) -> bool {
        self.status_msg
            .as_ref()
            .map(|(_, sev)| *sev == Severity::Error)
            .unwrap_or(false)
    }

    pub fn unset_theme_preview(&mut self) -> anyhow::Result<()> {
        if let Some(last_theme) = self.last_theme.take() {
            self.set_theme(last_theme)?;
        }
        // None likely occurs when the user types ":theme" and then exits before previewing
        Ok(())
    }

    pub fn set_theme_preview(&mut self, theme: Theme) -> anyhow::Result<()> {
        self.set_theme_impl(theme, ThemeAction::Preview)
    }

    pub fn set_theme(&mut self, theme: Theme) -> anyhow::Result<()> {
        self.set_theme_impl(theme, ThemeAction::Set)
    }

    fn set_theme_impl(&mut self, theme: Theme, preview: ThemeAction) -> anyhow::Result<()> {
        // `ui.selection` is the only scope required to be able to render a theme.
        if theme.find_highlight_exact("ui.selection").is_none() {
            bail!("Invalid theme: `ui.selection` required");
        }

        let scopes = theme.scopes();
        (*self.syn_loader).load().set_scopes(scopes.to_vec());

        match preview {
            ThemeAction::Preview => {
                let last_theme = std::mem::replace(&mut self.theme, theme);
                // only insert on first preview: this will be the last theme the user has saved
                self.last_theme.get_or_insert(last_theme);
            }
            ThemeAction::Set => {
                self.last_theme = None;
                self.theme = theme;
            }
        }

        self._refresh();
        self.config_events.0.send(ConfigEvent::ThemeChanged)?;

        Ok(())
    }

    #[inline]
    pub fn language_server_by_id(
        &self,
        language_server_id: LanguageServerId,
    ) -> Option<&helix_lsp::Client> {
        self.language_servers
            .get_by_id(language_server_id)
            .map(|client| &**client)
    }

    /// Refreshes the language server for a given document
    pub fn refresh_language_servers(&mut self, doc_id: DocumentId) {
        self.launch_language_servers(doc_id)
    }

    /// moves/renames a path, invoking any event handlers (currently only lsp)
    /// and calling `set_doc_path` if the file is open in the editor
    pub fn move_path(&mut self, old_path: &Path, new_path: &Path) -> io::Result<()> {
        let new_path = canonicalize(new_path);
        // sanity check
        if old_path == new_path {
            return Ok(());
        }
        let is_dir = old_path.is_dir();
        let language_servers: Vec<_> = self
            .language_servers
            .iter_clients()
            .filter(|client| client.is_initialized())
            .cloned()
            .collect();
        for language_server in language_servers {
            let Some(request) = language_server.will_rename(old_path, &new_path, is_dir) else {
                continue;
            };
            let edit = match helix_lsp::block_on(request) {
                Ok(edit) => edit.unwrap_or_default(),
                Err(err) => {
                    log::error!("invalid willRename response: {err:?}");
                    continue;
                }
            };
            if let Err(err) = self.apply_workspace_edit(language_server.offset_encoding(), &edit) {
                log::error!("failed to apply workspace edit: {err:?}")
            }
        }

        if old_path.exists() {
            fs::rename(old_path, &new_path)?;
        }

        if let Some(doc) = self.document_by_path(old_path) {
            self.set_doc_path(doc.id(), &new_path);
        }
        let is_dir = new_path.is_dir();
        for ls in self.language_servers.iter_clients() {
            // A new language server might have been started in `set_doc_path` and won't
            // be initialized yet. Skip the `did_rename` notification for this server.
            if !ls.is_initialized() {
                continue;
            }
            ls.did_rename(old_path, &new_path, is_dir);
        }
        self.language_servers
            .file_event_handler
            .file_changed(old_path.to_owned());
        self.language_servers
            .file_event_handler
            .file_changed(new_path);
        Ok(())
    }

    pub fn create_path(&mut self, path: &Path, is_dir: bool) -> io::Result<()> {
        let path = canonicalize(path);
        let language_servers: Vec<_> = self
            .language_servers
            .iter_clients()
            .filter(|client| client.is_initialized())
            .cloned()
            .collect();
        for language_server in language_servers {
            let Some(request) = language_server.will_create(&path, is_dir) else {
                continue;
            };
            let edit = match helix_lsp::block_on(request) {
                Ok(edit) => edit.unwrap_or_default(),
                Err(err) => {
                    log::error!("invalid willCreate response: {err:?}");
                    continue;
                }
            };
            if let Err(err) = self.apply_workspace_edit(language_server.offset_encoding(), &edit) {
                log::error!("failed to apply workspace edit: {err:?}")
            }
        }

        if let Some(dir) = path.parent() {
            if !dir.is_dir() {
                fs::create_dir_all(dir)?;
            }
        }
        if is_dir {
            fs::create_dir(&path)?;
        } else {
            fs::write(&path, [])?;
        }

        for ls in self.language_servers.iter_clients() {
            if !ls.is_initialized() {
                continue;
            }
            ls.did_create(&path, is_dir);
        }
        self.language_servers.file_event_handler.file_changed(path);
        Ok(())
    }

    pub fn delete_path(&mut self, path: &Path, recursive: bool) -> io::Result<()> {
        let path = canonicalize(path);
        let is_dir = path.is_dir();
        let language_servers: Vec<_> = self
            .language_servers
            .iter_clients()
            .filter(|client| client.is_initialized())
            .cloned()
            .collect();
        for language_server in language_servers {
            let Some(request) = language_server.will_delete(&path, is_dir) else {
                continue;
            };
            let edit = match helix_lsp::block_on(request) {
                Ok(edit) => edit.unwrap_or_default(),
                Err(err) => {
                    log::error!("invalid willDelete response: {err:?}");
                    continue;
                }
            };
            if let Err(err) = self.apply_workspace_edit(language_server.offset_encoding(), &edit) {
                log::error!("failed to apply workspace edit: {err:?}")
            }
        }

        if is_dir {
            if recursive {
                fs::remove_dir_all(&path)?;
            } else {
                fs::remove_dir(&path)?;
            }
        } else {
            fs::remove_file(&path)?;
        }

        for ls in self.language_servers.iter_clients() {
            if !ls.is_initialized() {
                continue;
            }
            ls.did_delete(&path, is_dir);
        }
        self.language_servers.file_event_handler.file_changed(path);
        Ok(())
    }

    pub fn set_doc_path(&mut self, doc_id: DocumentId, path: &Path) {
        let doc = doc_mut!(self, &doc_id);
        let old_path = doc.path();

        if let Some(old_path) = old_path {
            // sanity check, should not occur but some callers (like an LSP) may
            // create bogus calls
            if old_path == path {
                return;
            }
            // if we are open in LSPs send did_close notification
            for language_server in doc.language_servers() {
                language_server.text_document_did_close(doc.identifier());
            }
        }
        // we need to clear the list of language servers here so that
        // refresh_doc_language/refresh_language_servers doesn't resend
        // text_document_did_close. Since we called `text_document_did_close`
        // we have fully unregistered this document from its LS
        doc.language_servers.clear();
        doc.set_path(Some(path));
        doc.detect_editor_config();
        self.refresh_doc_language(doc_id)
    }

    pub fn refresh_doc_language(&mut self, doc_id: DocumentId) {
        let loader = self.syn_loader.load();
        let doc = doc_mut!(self, &doc_id);
        doc.detect_language(&loader);
        doc.detect_editor_config();
        doc.detect_indent_and_line_ending();
        self.refresh_language_servers(doc_id);
        let doc = doc_mut!(self, &doc_id);
        let diagnostics = Editor::doc_diagnostics(&self.language_servers, &self.diagnostics, doc);
        doc.replace_diagnostics(diagnostics, &[], None);
        doc.reset_all_inlay_hints();
    }

    /// Launch a language server for a given document
    pub fn launch_language_servers(&mut self, doc_id: DocumentId) {
        if !self.config().lsp.enable {
            return;
        }
        // if doc doesn't have a URL it's a scratch buffer, ignore it
        let Some(doc) = self.documents.get_mut(&doc_id) else {
            return;
        };
        let Some(doc_url) = doc.url() else {
            return;
        };
        let (lang, path) = (doc.language.clone(), doc.path());
        let config = doc.config.load();
        let root_dirs = &config.workspace_lsp_roots;

        let workspace = doc.workspace_root();
        let trust = self.workspace_trust.query(workspace, TrustQuery::Lsp);
        if !trust.is_trusted() {
            return;
        }

        // store only successfully started language servers
        let language_servers = lang.as_ref().map_or_else(HashMap::default, |language| {
            self.language_servers
                .get(language, path, root_dirs, config.lsp.snippets)
                .filter_map(|(lang, client)| match client {
                    Ok(client) => Some((lang, client)),
                    Err(err) => {
                        if let helix_lsp::Error::ExecutableNotFound(err) = err {
                            // Silence by default since some language servers might just not be installed
                            log::debug!(
                                "Language server not found for `{}` {} {}", language.scope, lang, err,
                            );
                        } else {
                            log::error!(
                                "Failed to initialize the language servers for `{}` - `{}` {{ {} }}",
                                language.scope,
                                lang,
                                err
                            );
                        }
                        None
                    }
                })
                .collect::<HashMap<_, _>>()
        });

        if language_servers.is_empty() && doc.language_servers.is_empty() {
            return;
        }

        let language_id = doc.language_id().map(ToOwned::to_owned).unwrap_or_default();

        // only spawn new language servers if the servers aren't the same
        let doc_language_servers_not_in_registry =
            doc.language_servers.iter().filter(|(name, doc_ls)| {
                language_servers
                    .get(*name)
                    .is_none_or(|ls| ls.id() != doc_ls.id())
            });

        for (_, language_server) in doc_language_servers_not_in_registry {
            language_server.text_document_did_close(doc.identifier());
        }

        let language_servers_not_in_doc = language_servers.iter().filter(|(name, ls)| {
            doc.language_servers
                .get(*name)
                .is_none_or(|doc_ls| ls.id() != doc_ls.id())
        });

        for (_, language_server) in language_servers_not_in_doc {
            // TODO: this now races with on_init code if the init happens too quickly
            language_server.text_document_did_open(
                doc_url.clone(),
                doc.version(),
                doc.text(),
                language_id.clone(),
            );
        }

        doc.language_servers = language_servers;
    }

    fn _refresh(&mut self) {
        let config = self.config();

        // Reset the inlay hints annotations *before* updating the views, that way we ensure they
        // will disappear during the `.sync_change(doc)` call below.
        //
        // We can't simply check this config when rendering because inlay hints are only parts of
        // the possible annotations, and others could still be active, so we need to selectively
        // drop the inlay hints.
        if !config.lsp.display_inlay_hints {
            for doc in self.documents_mut() {
                doc.reset_all_inlay_hints();
            }
        }

        for (view, _) in self.views.views_mut() {
            let doc = doc_mut!(self, &view.doc);
            view.sync_changes(doc);
            view.gutters = config.gutters.clone();
            view.fold_column = config.fold_column;
            // 首帧渲染前 view.area 尚未由 LayoutTree 叶子赋值；零视口上的 ensure
            // 会算出错误滚动偏移，首帧赋值后由渲染路径重新 ensure。
            if view.area.width > 0 && view.area.height > 0 {
                view.ensure_cursor_in_view(doc, config.scrolloff)
            }
        }
    }

    fn replace_document_in_view(&mut self, current_view: ViewId, doc_id: DocumentId) {
        let scrolloff = self.config().scrolloff;
        let view = self.views.get_mut(current_view);

        view.doc = doc_id;
        view.pane_add(doc_id);
        let doc = doc_mut!(self, &doc_id);

        doc.ensure_view_init(view.id);
        view.sync_changes(doc);
        doc.mark_as_focused();

        view.ensure_cursor_in_view(doc, scrolloff);
        self.debug_assert_pane_buffers();
    }

    /// D1/D10 不变量检查（debug 构建）：列表无重复、条目存在、非空列表包含 active。
    /// 空列表允许短暂存在，等待叶子层协调（leaf 0 补 scratch / BufferLeaf 销毁）。
    #[cfg(debug_assertions)]
    fn debug_assert_pane_buffers(&self) {
        for (view, _) in self.views.views() {
            let mut seen = Vec::with_capacity(view.pane_buffers.len());
            for &doc_id in &view.pane_buffers {
                debug_assert!(
                    self.documents.contains_key(&doc_id),
                    "pane_buffers references missing document {doc_id} in view {:?}",
                    view.id
                );
                debug_assert!(
                    !seen.contains(&doc_id),
                    "pane_buffers has duplicate document {doc_id} in view {:?}",
                    view.id
                );
                seen.push(doc_id);
            }
            if !view.pane_buffers.is_empty() {
                debug_assert!(
                    view.pane_buffers.contains(&view.doc),
                    "active doc {} missing from pane_buffers in view {:?}",
                    view.doc,
                    view.id
                );
            }
        }
    }

    #[cfg(not(debug_assertions))]
    fn debug_assert_pane_buffers(&self) {}

    /// 把某个已存在 view 指向另一个文档（保持 view/叶子 id 不变；不抢焦点）。
    ///
    /// 用于固定调试 `inspect` 槽位替换 buffer。与 `switch(Replace)` 不同，它不依赖
    /// 当前焦点 view，也不改变 `views.focus`。
    pub fn set_view_document(&mut self, view_id: ViewId, doc_id: DocumentId) {
        if !self.documents.contains_key(&doc_id) || self.views.try_get(view_id).is_none() {
            return;
        }
        if self.views.get(view_id).doc == doc_id {
            return;
        }
        let old = self.views.get(view_id).doc;
        if let Some(doc) = self.documents.get_mut(&old) {
            doc.remove_view(view_id);
        }
        self.replace_document_in_view(view_id, doc_id);
    }

    pub fn switch(&mut self, id: DocumentId, action: Action) {
        let view_id = self.views.focus;
        self.switch_in_view(view_id, id, action);
    }

    /// 把指定 view 切到 `id`（点击、命令、picker、bufferline 共用）；
    /// `switch` 是它在聚焦 view 上的便捷包装。
    pub fn switch_in_view(&mut self, view_id: ViewId, id: DocumentId, action: Action) {
        use crate::tree::Layout;

        if !self.documents.contains_key(&id) {
            log::error!("cannot switch to document that does not exist (anymore)");
            return;
        }
        if !self.views.contains(view_id) {
            log::error!("cannot switch view that does not exist (anymore)");
            return;
        }

        if !matches!(action, Action::Load) {
            self.enter_normal_mode();
        }

        let focust_lost = match action {
            Action::Replace => {
                let Some(old_doc_id) = self.views.try_get(view_id).map(|view| view.doc) else {
                    return;
                };
                let Some(old_doc) = self.documents.get(&old_doc_id) else {
                    log::error!("cannot switch away from missing document");
                    return;
                };
                // If the current view is an empty scratch buffer and is not listed in
                // any other view (neither active nor as a pane-list entry), delete it.
                let remove_empty_scratch = !old_doc.is_modified()
                    && old_doc.path().is_none()
                    && id != old_doc_id
                    && !self.views.views().any(|(view, _)| {
                        view.id != view_id
                            && (view.doc == old_doc_id || view.pane_buffers.contains(&old_doc_id))
                    });

                let view = self.views.get_mut(view_id);
                let doc = self
                    .documents
                    .get_mut(&old_doc_id)
                    .expect("old document checked above");

                // Append any outstanding changes to history in the old document.
                doc.append_changes_to_history(view);

                if remove_empty_scratch {
                    self.documents.shift_remove(&old_doc_id);
                    // Remove the scratch buffer from any jumplists and pane lists.
                    for (view, _) in self.views.views_mut() {
                        view.remove_document(&old_doc_id);
                    }
                } else {
                    let jump = (view.doc, doc.selection(view.id).clone());
                    view.push_jump(doc, jump);
                    if doc.id() != id {
                        view.add_to_history(view.doc);
                        if std::mem::take(&mut doc.modified_since_accessed)
                            && view.last_modified_docs[0] != Some(view.doc)
                        {
                            view.last_modified_docs = [Some(view.doc), view.last_modified_docs[0]];
                        }
                    }
                }

                self.replace_document_in_view(view_id, id);

                dispatch(DocumentFocusLost {
                    editor: self,
                    doc: id,
                });
                self.debug_assert_pane_buffers();
                return;
            }
            Action::Load => {
                let doc = doc_mut!(self, &id);
                doc.ensure_view_init(view_id);
                doc.mark_as_focused();
                self.debug_assert_pane_buffers();
                return;
            }
            Action::HorizontalSplit | Action::VerticalSplit => {
                let focus_lost = self.views.try_get(view_id).map(|view| view.doc);
                // copy the source view, unless it shows a different document
                let mut view = self
                    .views
                    .try_get(view_id)
                    .filter(|v| id == v.doc)
                    .cloned()
                    .unwrap_or_else(|| View::new(id, self.config().gutters.clone()));
                view.reset_pane_buffers(id);
                let view_id = self.views.split(
                    view,
                    match action {
                        Action::HorizontalSplit => Layout::Horizontal,
                        Action::VerticalSplit => Layout::Vertical,
                        _ => unreachable!(),
                    },
                );
                // initialize selection for view
                let doc = doc_mut!(self, &id);
                doc.ensure_view_init(view_id);
                doc.mark_as_focused();
                focus_lost
            }
        };

        self._refresh();
        if let Some(focus_lost) = focust_lost {
            dispatch(DocumentFocusLost {
                editor: self,
                doc: focus_lost,
            });
        }
        self.debug_assert_pane_buffers();
    }

    /// 某 doc 是否仍被任意 view 的 pane 列表引用。
    pub fn doc_referenced_by_any_pane(&self, doc_id: DocumentId) -> bool {
        self.views
            .views()
            .any(|(view, _)| view.pane_buffers.contains(&doc_id))
    }

    /// 本 pane 列表内移动；只改该 view 的 `pane_buffers`，不影响其他 pane 或文档内容。
    pub fn move_in_view_list(&mut self, view_id: ViewId, doc_id: DocumentId, to: usize) -> bool {
        if self.views.try_get(view_id).is_none() {
            return false;
        }
        let view = self.views.get_mut(view_id);
        let changed = view.pane_move(doc_id, to);
        self.debug_assert_pane_buffers();
        changed
    }

    /// 从指定 view 的 pane 列表移除 `doc_id`：
    /// - 非 active 项：只从列表移除；
    /// - active 项：移除后切到列表中的相邻项（前一优先），列表空则保持原 doc 并返回
    ///   `true` 表示该 pane 列表已空，由叶子层按 D4 销毁/兜底；
    ///
    /// 返回是否移除了列表项。
    pub fn remove_doc_from_view_pane(&mut self, view_id: ViewId, doc_id: DocumentId) -> bool {
        let Some(view) = self.views.try_get(view_id) else {
            return false;
        };
        if !view.pane_contains(doc_id) {
            return false;
        }
        let neighbor = view.pane_neighbor(doc_id);
        let was_active = view.doc == doc_id;
        let _ = self.views.get_mut(view_id).pane_remove(doc_id);
        if was_active {
            if let Some(next_doc) =
                neighbor.filter(|next| *next != doc_id && self.documents.contains_key(next))
            {
                self.set_view_document(view_id, next_doc);
            }
        }
        self.debug_assert_pane_buffers();
        true
    }

    /// 关闭指定 view 时会失去最后引用的文档分类（供 pane 关闭入口做回收/脏检查）。
    pub fn orphan_docs_for_view(&self, view_id: ViewId) -> ViewRemovalOrphans {
        let Some(view) = self.views.try_get(view_id) else {
            return ViewRemovalOrphans::default();
        };
        let mut orphans = ViewRemovalOrphans::default();
        let mut seen = Vec::new();
        for &doc_id in &view.pane_buffers {
            if seen.contains(&doc_id) {
                continue;
            }
            seen.push(doc_id);
            if self
                .views
                .views()
                .any(|(other, _)| other.id != view_id && other.pane_buffers.contains(&doc_id))
            {
                continue;
            }
            let Some(doc) = self.documents.get(&doc_id) else {
                continue;
            };
            if doc.is_modified() {
                orphans
                    .modified
                    .push((doc_id, doc.display_name().into_owned()));
            } else {
                orphans.unmodified.push(doc_id);
            }
        }
        orphans
    }

    /// 统一的 view 移除回收入口：无 force 时若有孤儿脏文档则不关闭并返回它们；
    /// 否则先移除 view，再销毁孤儿文档（已修改的按 force 决定）。
    pub fn remove_view_and_reclaim(
        &mut self,
        view_id: ViewId,
        force: bool,
    ) -> Result<(), ViewRemovalOrphans> {
        self.remove_view_and_reclaim_impl(view_id, force, true)
    }

    /// 退出路径专用的 view 移除回收：关闭最后一个 view 后不重建空编辑器 view，
    /// 让 `should_close` 能真正结束应用。
    pub fn remove_view_and_reclaim_for_quit(
        &mut self,
        view_id: ViewId,
        force: bool,
    ) -> Result<(), ViewRemovalOrphans> {
        self.remove_view_and_reclaim_impl(view_id, force, false)
    }

    fn remove_view_and_reclaim_impl(
        &mut self,
        view_id: ViewId,
        force: bool,
        recreate_view: bool,
    ) -> Result<(), ViewRemovalOrphans> {
        let orphans = self.orphan_docs_for_view(view_id);
        if !force && !orphans.modified.is_empty() {
            return Err(orphans);
        }
        self.close(view_id);
        for doc in orphans.unmodified {
            let _ = self.close_document_impl(doc, false, recreate_view);
        }
        for (doc, _) in orphans.modified {
            let _ = self.close_document_impl(doc, true, recreate_view);
        }
        self.debug_assert_pane_buffers();
        Ok(())
    }

    /// Generate an id for a new document and register it.
    fn new_document(&mut self, mut doc: Document) -> DocumentId {
        let id = self.next_document_id;
        // Safety: adding 1 from 1 is fine, practically impossible to reach usize max
        self.next_document_id =
            DocumentId(unsafe { NonZeroUsize::new_unchecked(self.next_document_id.0.get() + 1) });
        doc.id = id;
        self.documents.insert(id, doc);

        let (save_sender, save_receiver) = tokio::sync::mpsc::unbounded_channel();
        self.saves.insert(id, save_sender);

        let stream = UnboundedReceiverStream::new(save_receiver).flatten();
        self.save_queue.push(stream);

        id
    }

    fn new_file_from_document(&mut self, action: Action, doc: Document) -> DocumentId {
        let id = self.new_document(doc);
        self.switch(id, action);
        id
    }

    /// 调试是否处于暂停（有活动栈帧）。gdb 式调试键只在暂停时接管编辑器按键——
    /// 运行中按 `n` 应该是编辑器的"下一个匹配"，不是"单步"。
    pub fn is_debug_paused(&self) -> bool {
        self.debug_adapters
            .get_active_client()
            .map(|c| c.is_paused())
            .unwrap_or(false)
    }

    /// 把一条输出追加进核心日志（超上限丢最旧）。
    pub fn push_debug_output(&mut self, session: u64, category: &str, text: &str) {
        if self.debug_output.len() >= DEBUG_OUTPUT_CAP {
            self.debug_output.pop_front();
        }
        self.debug_output.push_back(DebugOutputLine {
            session,
            category: category.to_string(),
            text: text.to_string(),
        });
    }

    pub fn new_file(&mut self, action: Action) -> DocumentId {
        self.new_file_from_document(
            action,
            Document::default(self.config.clone(), self.syn_loader.clone()),
        )
    }

    /// 创建空 scratch 文档但不切换任何 view(叶=窗口模型:由调用方挂到新叶)。
    pub fn create_scratch_document(&mut self) -> DocumentId {
        self.new_document(Document::default(
            self.config.clone(),
            self.syn_loader.clone(),
        ))
    }

    pub fn new_file_from_stdin(&mut self, action: Action) -> Result<DocumentId, Error> {
        let (stdin, encoding, has_bom) = crate::document::read_to_string(&mut stdin(), None)?;
        let doc = Document::from(
            helix_core::Rope::default(),
            Some((encoding, has_bom)),
            self.config.clone(),
            self.syn_loader.clone(),
        );
        let doc_id = self.new_file_from_document(action, doc);
        let doc = doc_mut!(self, &doc_id);
        let view = view_mut!(self);
        doc.ensure_view_init(view.id);
        let transaction =
            helix_core::Transaction::insert(doc.text(), doc.selection(view.id), stdin.into())
                .with_selection(Selection::point(0));
        doc.apply(&transaction, view.id);
        doc.append_changes_to_history(view);
        Ok(doc_id)
    }

    pub fn document_id_by_path(&self, path: &Path) -> Option<DocumentId> {
        self.document_by_path(path).map(|doc| doc.id)
    }

    // ??? possible use for integration tests
    pub fn open(&mut self, path: &Path, action: Action) -> Result<DocumentId, DocumentOpenError> {
        let path = helix_stdx::path::canonicalize(path);
        let id = self.document_id_by_path(&path);

        let id = if let Some(id) = id {
            id
        } else {
            let mut doc = Document::open(
                &path,
                None,
                true,
                self.config.clone(),
                self.syn_loader.clone(),
            )?;

            let diagnostics =
                Editor::doc_diagnostics(&self.language_servers, &self.diagnostics, &doc);
            doc.replace_diagnostics(diagnostics, &[], None);

            let trust_full = self
                .workspace_trust
                .query(doc.workspace_root(), TrustQuery::Git)
                .is_trusted();
            if let Some(diff_base) = self.diff_providers.get_diff_base(&path, trust_full) {
                doc.set_diff_base(diff_base);
            }
            doc.set_version_control_head(
                self.diff_providers.get_current_head_name(&path, trust_full),
            );

            let id = self.new_document(doc);
            self.launch_language_servers(id);

            helix_event::dispatch(DocumentDidOpen {
                editor: self,
                doc: id,
            });

            id
        };

        self.switch(id, action);

        Ok(id)
    }

    pub fn close(&mut self, id: ViewId) {
        // Remove selections for the closed view on all documents.
        for doc in self.documents_mut() {
            doc.remove_view(id);
        }
        self.views.remove(id);
        self._refresh();
    }

    /// 关掉**调试会话自己打开**的文档（停下时跳进去的源文件、`:debug-log` 的临时 buffer）。
    ///
    /// 规则：
    /// - 只关"会话开始后才出现"的（`debug_docs_before` 里没有的）；
    /// - **改过的**不关（用户可能正在看/正在改）；
    /// - 至少留一个文档（不能把编辑器关成空的）。
    pub fn close_debug_opened_docs(&mut self) {
        let before = std::mem::take(&mut self.debug_docs_before);
        let opened = std::mem::take(&mut self.debug_opened_docs);
        for id in opened {
            if before.contains(&id) {
                continue;
            }
            if self.documents.len() <= 1 {
                break;
            }
            let unmodified = self
                .documents
                .get(&id)
                .map(|d| !d.is_modified())
                .unwrap_or(false);
            if !unmodified {
                continue;
            }
            // `force=false`：万一还有别的错误（比如文件被外部删了），不 panic，跳过即可
            let _ = self.close_document(id, false);
        }
    }

    pub fn close_document(&mut self, doc_id: DocumentId, force: bool) -> Result<(), CloseError> {
        self.close_document_impl(doc_id, force, true)
    }

    fn close_document_impl(
        &mut self,
        doc_id: DocumentId,
        force: bool,
        recreate_view: bool,
    ) -> Result<(), CloseError> {
        let doc = match self.documents.get(&doc_id) {
            Some(doc) => doc,
            None => return Err(CloseError::DoesNotExist),
        };
        if !force && doc.is_modified() {
            return Err(CloseError::BufferModified(doc.display_name().into_owned()));
        }

        // This will also disallow any follow-up writes
        self.saves.remove(&doc_id);

        enum Action {
            Close(ViewId),
            ReplaceDoc(ViewId, DocumentId),
        }

        let actions: Vec<Action> = self
            .views
            .views_mut()
            .filter_map(|(view, _focus)| {
                // 先确定本 pane 列表在被关文档移除后的接替项，再从列表/历史中移除。
                let neighbor = if view.doc == doc_id {
                    view.pane_neighbor(doc_id).filter(|next| *next != doc_id)
                } else {
                    None
                };
                view.remove_document(&doc_id);

                if view.doc == doc_id {
                    if let Some(next_doc) = neighbor {
                        Some(Action::ReplaceDoc(view.id, next_doc))
                    } else {
                        // only the document that is being closed was left in the view, close it
                        Some(Action::Close(view.id))
                    }
                } else {
                    None
                }
            })
            .collect();

        for action in actions {
            match action {
                Action::Close(view_id) => {
                    self.close(view_id);
                }
                Action::ReplaceDoc(view_id, doc_id) => {
                    self.replace_document_in_view(view_id, doc_id);
                }
            }
        }

        let doc = self.documents.shift_remove(&doc_id).unwrap();

        // If the document we removed was visible in all views, we will have no more views. We don't
        // want to close the editor just for a simple buffer close, so we need to create a new view
        // containing either an existing document, or a brand new document.
        if recreate_view && self.views.views().next().is_none() {
            let doc_id = self
                .documents
                .iter()
                .map(|(&doc_id, _)| doc_id)
                .next()
                .unwrap_or_else(|| {
                    self.new_document(Document::default(
                        self.config.clone(),
                        self.syn_loader.clone(),
                    ))
                });
            let view = View::new(doc_id, self.config().gutters.clone());
            let view_id = self.views.insert(view);
            let doc = doc_mut!(self, &doc_id);
            doc.ensure_view_init(view_id);
            doc.mark_as_focused();
        }

        self._refresh();

        helix_event::dispatch(DocumentDidClose { editor: self, doc });
        self.debug_assert_pane_buffers();

        Ok(())
    }

    pub fn save<P: Into<PathBuf>>(
        &mut self,
        doc_id: DocumentId,
        path: Option<P>,
        force: bool,
    ) -> anyhow::Result<()> {
        // convert a channel of futures to pipe into main queue one by one
        // via stream.then() ? then push into main future

        let path = path.map(|path| path.into());
        let doc = doc_mut!(self, &doc_id);
        let doc_save_future = doc.save(path, force)?;

        // When a file is written to, notify the file event handler.
        // Note: This can be removed once proper file watching is implemented.
        let handler = self.language_servers.file_event_handler.clone();
        let future = async move {
            let res = doc_save_future.await;
            if let Ok(event) = &res {
                handler.file_changed(event.path.clone());
            }
            res
        };

        use futures_util::stream;

        self.saves
            .get(&doc_id)
            .ok_or_else(|| anyhow::format_err!("saves are closed for this document!"))?
            .send(stream::once(Box::pin(future)))
            .map_err(|err| anyhow!("failed to send save event: {}", err))?;

        self.write_count += 1;

        Ok(())
    }

    pub fn focus(&mut self, view_id: ViewId) {
        if self.views.focus == view_id {
            return;
        }

        // Reset mode to normal and ensure any pending changes are committed in the old document.
        self.enter_normal_mode();
        let (view, doc) = current!(self);
        doc.append_changes_to_history(view);
        self.ensure_cursor_in_view(view_id);
        // Update jumplist selections with new document changes.
        for (view, _focused) in self.views.views_mut() {
            let doc = doc_mut!(self, &view.doc);
            view.sync_changes(doc);
        }

        let prev_id = std::mem::replace(&mut self.views.focus, view_id);
        doc_mut!(self).mark_as_focused();

        let focus_lost = self.views.get(prev_id).doc;
        dispatch(DocumentFocusLost {
            editor: self,
            doc: focus_lost,
        });
    }

    pub fn focus_next(&mut self) {
        self.focus(self.views.next());
    }

    pub fn focus_prev(&mut self) {
        self.focus(self.views.prev());
    }

    pub fn should_close(&self) -> bool {
        self.views.is_empty()
    }

    pub fn ensure_cursor_in_view(&mut self, id: ViewId) {
        let config = self.config();
        let view = self.views.get(id);
        let doc = doc_mut!(self, &view.doc);
        view.ensure_cursor_in_view(doc, config.scrolloff)
    }

    /// 折叠对光标的两种策略（`[editor] fold-jump`，见计划 §0 D2）。
    ///
    /// 只在光标**看不见**时动手（落在折叠块正文里，而不是折叠头行上）：
    /// - `Open`（默认）：展开这个折叠 —— 与 vim `foldopen` 同手感，任何时候都看得见光标；
    /// - `Skip`：把光标**越过整个块**送到块后第一行（`fold.end`），折叠保持关着。
    ///   反向（`k` 从块下往上进块）也会落到块后那行 —— 是"跳过"而不是"卡住"，
    ///   要看被折的内容就 `zo`/`za` 或临时切 `fold-jump = "open"`。
    ///
    /// 返回是否改动过（调用方多为渲染前的一次对账，幂等）。
    pub fn apply_fold_jump(&mut self, view_id: ViewId) -> bool {
        let jump = self.config().fold_jump;
        let view = self.views.get(view_id);
        let doc_id = view.doc;
        let Some(doc) = self.documents.get_mut(&doc_id) else {
            return false;
        };
        if doc.folds.is_empty() {
            return false;
        }
        let text = doc.text().slice(..);
        let mut selection = doc.selection(view_id).clone();
        let mut changed = false;

        match jump {
            FoldJump::Open => {
                let hidden: Vec<usize> = selection
                    .iter()
                    .map(|range| range.cursor(text))
                    .filter(|cursor| doc.folds.is_hidden(text, *cursor))
                    .collect();
                for cursor in hidden {
                    if doc.remove_fold_at(cursor) {
                        changed = true;
                    }
                }
            }
            FoldJump::Skip => {
                let ranges: Vec<helix_core::Range> = selection
                    .iter()
                    .map(|range| {
                        let cursor = range.cursor(text);
                        match doc.folds.at(cursor) {
                            Some(fold) if doc.folds.is_hidden(text, cursor) => {
                                changed = true;
                                range.put_cursor(text, fold.end.min(text.len_chars()), false)
                            }
                            _ => *range,
                        }
                    })
                    .collect();
                if changed {
                    selection = Selection::new(ranges.into(), selection.primary_index());
                    doc.set_selection(view_id, selection);
                }
            }
        }

        changed
    }

    #[inline]
    pub fn document(&self, id: DocumentId) -> Option<&Document> {
        self.documents.get(&id)
    }

    #[inline]
    pub fn document_mut(&mut self, id: DocumentId) -> Option<&mut Document> {
        self.documents.get_mut(&id)
    }

    #[inline]
    pub fn documents(&self) -> impl Iterator<Item = &Document> {
        self.documents.values()
    }

    #[inline]
    pub fn documents_mut(&mut self) -> impl Iterator<Item = &mut Document> {
        self.documents.values_mut()
    }

    pub fn document_by_path<P: AsRef<Path>>(&self, path: P) -> Option<&Document> {
        self.documents()
            .find(|doc| doc.path().is_some_and(|p| p == path.as_ref()))
    }

    pub fn document_by_path_mut<P: AsRef<Path>>(&mut self, path: P) -> Option<&mut Document> {
        self.documents_mut()
            .find(|doc| doc.path().is_some_and(|p| p == path.as_ref()))
    }

    /// Returns all supported diagnostics for the document
    pub fn doc_diagnostics<'a>(
        language_servers: &'a helix_lsp::Registry,
        diagnostics: &'a Diagnostics,
        document: &Document,
    ) -> impl Iterator<Item = helix_core::Diagnostic> + 'a {
        Editor::doc_diagnostics_with_filter(language_servers, diagnostics, document, |_, _| true)
    }

    /// Returns all supported diagnostics for the document
    /// filtered by `filter` which is invocated with the raw `lsp::Diagnostic` and the language server id it came from
    pub fn doc_diagnostics_with_filter<'a>(
        language_servers: &'a helix_lsp::Registry,
        diagnostics: &'a Diagnostics,
        document: &Document,
        filter: impl Fn(&lsp::Diagnostic, &DiagnosticProvider) -> bool + 'a,
    ) -> impl Iterator<Item = helix_core::Diagnostic> + 'a {
        let text = document.text().clone();
        let language_config = document.language.clone();
        document
            .uri()
            .and_then(|uri| diagnostics.get(&uri))
            .map(|diags| {
                diags.iter().filter_map(move |(diagnostic, provider)| {
                    let server_id = provider.language_server_id()?;
                    let ls = language_servers.get_by_id(server_id)?;
                    language_config
                        .as_ref()
                        .and_then(|c| {
                            c.language_servers.iter().find(|features| {
                                features.name == ls.name()
                                    && features.has_feature(LanguageServerFeature::Diagnostics)
                            })
                        })
                        .and_then(|_| {
                            if filter(diagnostic, provider) {
                                Document::lsp_diagnostic_to_diagnostic(
                                    &text,
                                    language_config.as_deref(),
                                    diagnostic,
                                    provider.clone(),
                                    ls.offset_encoding(),
                                )
                            } else {
                                None
                            }
                        })
                })
            })
            .into_iter()
            .flatten()
    }

    /// Gets the primary cursor position in screen coordinates,
    /// or `None` if the primary cursor is not visible on screen.
    pub fn cursor(&self) -> (Option<Position>, CursorKind) {
        let config = self.config();
        let (view, doc) = current_ref!(self);
        if let Some(mut pos) = self.cursor_cache.get(view, doc) {
            let inner = view.inner_area(doc);
            pos.col += inner.x as usize;
            pos.row += inner.y as usize;
            let cursorkind = config.cursor_shape.from_mode(self.mode);
            (Some(pos), cursorkind)
        } else {
            (None, CursorKind::default())
        }
    }

    /// Closes language servers with timeout. The default timeout is 10000 ms, use
    /// `timeout` parameter to override this.
    pub async fn close_language_servers(&self, timeout: Option<u64>) {
        // Remove all language servers from the file event handler.
        // Note: this is non-blocking.
        for client in self.language_servers.iter_clients() {
            self.language_servers
                .file_event_handler
                .remove_client(client.id());
        }

        // Enqueue shutdown+exit for every server (non-blocking fire-and-forget).
        for client in self.language_servers.iter_clients() {
            client.force_shutdown();
        }

        // Wait until shutdown+exit have actually been written to each server's stdin
        // before the runtime (and the pipes) are torn down, so well-behaved servers
        // can act on `exit` before kill_on_drop reaps them. This waits only on our
        // own outbound write -- not on any server response -- so a slow server (e.g.
        // gopls flushing logs) doesn't delay it. Capped so a wedged write can't hang
        // the quit.
        let cap = Duration::from_millis(timeout.unwrap_or(1000));
        let _ = tokio::time::timeout(cap, async {
            for client in self.language_servers.iter_clients() {
                client.wait_shutdown_flushed().await;
            }
        })
        .await;
    }

    pub async fn wait_event(&mut self) -> EditorEvent {
        // the loop only runs once or twice and would be better implemented with a recursion + const generic
        // however due to limitations with async functions that can not be implemented right now
        loop {
            tokio::select! {
                biased;

                Some(event) = self.save_queue.next() => {
                    self.write_count -= 1;
                    return EditorEvent::DocumentSaved(event)
                }
                Some(config_event) = self.config_events.1.recv() => {
                    return EditorEvent::ConfigEvent(config_event)
                }
                Some(message) = self.language_servers.incoming.next() => {
                    return EditorEvent::LanguageServerMessage(message)
                }
                Some(event) = self.debug_adapters.incoming.next() => {
                    return EditorEvent::DebuggerEvent(event)
                }

                _ = helix_event::redraw_requested() => {
                    if  !self.needs_redraw{
                        self.needs_redraw = true;
                        let timeout = Instant::now() + Duration::from_millis(33);
                        if timeout < self.idle_timer.deadline() && timeout < self.redraw_timer.deadline(){
                            self.redraw_timer.as_mut().reset(timeout)
                        }
                    }
                }

                _ = &mut self.redraw_timer  => {
                    self.redraw_timer.as_mut().reset(Instant::now() + Duration::from_secs(86400 * 365 * 30));
                    return EditorEvent::Redraw
                }
                _ = &mut self.idle_timer  => {
                    return EditorEvent::IdleTimer
                }
                _ = &mut self.signature_help_timer  => {
                    return EditorEvent::SignatureHelpTimeout
                }
            }
        }
    }

    pub async fn flush_writes(&mut self) -> anyhow::Result<()> {
        while self.write_count > 0 {
            if let Some(save_event) = self.save_queue.next().await {
                self.write_count -= 1;

                let save_event = match save_event {
                    Ok(event) => event,
                    Err(err) => {
                        self.set_error(err.to_string());
                        bail!(err);
                    }
                };

                let doc = doc_mut!(self, &save_event.doc_id);
                doc.set_last_saved_revision(save_event.revision, save_event.save_time);
            }
        }

        Ok(())
    }

    /// Switches the editor into normal mode.
    pub fn enter_normal_mode(&mut self) {
        use helix_core::graphemes;

        if self.mode == Mode::Normal {
            return;
        }

        self.mode = Mode::Normal;
        let (view, doc) = current!(self);

        try_restore_indent(doc, view);

        // if leaving append mode, move cursor back by 1
        if doc.restore_cursor {
            let text = doc.text().slice(..);
            let selection = doc.selection(view.id).clone().transform(|range| {
                let mut head = range.to();
                if range.head > range.anchor {
                    head = graphemes::prev_grapheme_boundary(text, head);
                }

                Range::new(range.from(), head)
            });

            doc.set_selection(view.id, selection);
            doc.restore_cursor = false;
        }
    }

    /// 记一个待发给插件的事件（`dap-*`）。由 `application.rs` 每帧冲刷。
    pub fn emit_dap_event(&mut self, name: &str, payload: serde_json::Value) {
        self.pending_dap_events
            .push((name.to_string(), payload.to_string()));
    }

    pub fn current_stack_frame(&self) -> Option<&dap::StackFrame> {
        self.debug_adapters.current_stack_frame()
    }

    /// Returns the id of a view that this doc contains a selection for,
    /// making sure it is synced with the current changes
    /// if possible or there are no selections returns current_view
    /// otherwise uses an arbitrary view
    pub fn get_synced_view_id(&mut self, id: DocumentId) -> ViewId {
        let current_view = view_mut!(self);
        let doc = self.documents.get_mut(&id).unwrap();
        if doc.selections().contains_key(&current_view.id) {
            // only need to sync current view if this is not the current doc
            if current_view.doc != id {
                current_view.sync_changes(doc);
            }
            current_view.id
        } else if let Some(view_id) = doc.selections().keys().next() {
            let view_id = *view_id;
            let view = self.views.get_mut(view_id);
            view.sync_changes(doc);
            view_id
        } else {
            doc.ensure_view_init(current_view.id);
            current_view.id
        }
    }

    pub fn set_cwd(&mut self, path: &Path) -> std::io::Result<()> {
        self.last_cwd = helix_stdx::env::set_current_working_dir(path)?;
        self.clear_doc_relative_paths();
        Ok(())
    }

    pub fn get_last_cwd(&mut self) -> Option<&Path> {
        self.last_cwd.as_deref()
    }

    pub fn jump_forward(&mut self, view_id: ViewId, count: usize) {
        if let Some((doc_id, selection)) = view_mut!(self, view_id).jumps.forward(count).cloned() {
            self.jump_to(view_id, doc_id, selection);
        }
    }

    pub fn jump_backward(&mut self, view_id: ViewId, count: usize) {
        let view = view_mut!(self, view_id);
        let doc = doc_mut!(self, &view.doc);
        // `backward` may push the current selection (valid at the document's
        // current revision) onto the jumplist. Sync first so the view's
        // `doc_revisions` matches, otherwise that entry would be left ahead of
        // it and a later sync would map it out of bounds.
        view.sync_changes(doc);
        if let Some((doc_id, selection)) = view.jumps.backward(view_id, doc, count).cloned() {
            self.jump_to(view_id, doc_id, selection);
        }
    }

    fn jump_to(&mut self, view_id: ViewId, dest_doc_id: DocumentId, mut selection: Selection) {
        let view = view_mut!(self, view_id);
        let old_doc_id = view.doc;
        if old_doc_id != dest_doc_id {
            let new_doc = doc_mut!(self, &dest_doc_id);
            if let Some(transaction) = view.changes_to_sync(new_doc) {
                let text = new_doc.text().slice(..);
                selection = selection.map(transaction.changes()).ensure_invariants(text);
            }
            self.replace_document_in_view(view_id, dest_doc_id);
            dispatch(DocumentFocusLost {
                editor: self,
                doc: old_doc_id,
            });
        }
        let (view, doc) = current!(self);
        doc.set_selection(view_id, selection);
        view.ensure_cursor_in_view_center(doc, self.config.load().scrolloff);
    }
}

fn try_restore_indent(doc: &mut Document, view: &mut View) {
    use helix_core::{
        chars::char_is_whitespace,
        line_ending::{line_end_char_index, str_is_line_ending},
        unicode::segmentation::UnicodeSegmentation,
        Operation, Transaction,
    };

    fn inserted_a_new_blank_line(changes: &[Operation], pos: usize, line_end_pos: usize) -> bool {
        if let [Operation::Retain(move_pos), Operation::Insert(ref inserted_str), Operation::Retain(_)] =
            changes
        {
            let mut graphemes = inserted_str.graphemes(true);
            move_pos + inserted_str.len() == pos
                && graphemes.next().is_some_and(str_is_line_ending)
                && graphemes.all(|g| g.chars().all(char_is_whitespace))
                && pos == line_end_pos // ensure no characters exists after current position
        } else {
            false
        }
    }

    let doc_changes = doc.changes().changes();
    let text = doc.text().slice(..);
    let range = doc.selection(view.id).primary();
    let pos = range.cursor(text);
    let line_end_pos = line_end_char_index(&text, range.cursor_line(text));

    if inserted_a_new_blank_line(doc_changes, pos, line_end_pos) {
        // Removes tailing whitespaces for the primary selection only, preserving existing behavior
        let line_start_pos = text.line_to_char(range.cursor_line(text));
        let transaction =
            Transaction::change(doc.text(), [(line_start_pos, pos, None)].into_iter());
        doc.apply(&transaction, view.id);
    }
}

#[derive(Default)]
pub struct CursorCache(Cell<Option<Option<Position>>>);

impl CursorCache {
    pub fn get(&self, view: &View, doc: &Document) -> Option<Position> {
        if let Some(pos) = self.0.get() {
            return pos;
        }

        let text = doc.text().slice(..);
        let cursor = doc.selection(view.id).primary().cursor(text);
        let res = view.screen_coords_at_pos(doc, text, cursor);
        self.set(res);
        res
    }

    pub fn set(&self, cursor_pos: Option<Position>) {
        self.0.set(Some(cursor_pos))
    }

    pub fn reset(&self) {
        self.0.set(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handlers::{completion::CompletionHandler, word_index};
    use arc_swap::{access::Map, ArcSwap};
    use tokio::sync::mpsc;

    fn test_editor() -> Editor {
        let theme_loader = Arc::new(theme::Loader::new(&[]));
        let syn_loader = Arc::new(ArcSwap::from_pointee(
            helix_core::config::default_lang_loader(),
        ));
        let config = Arc::new(ArcSwap::from_pointee(Config::default()));
        let (completions_tx, _) = mpsc::channel(32);
        let (signature_hints, _) = mpsc::channel(32);
        let (auto_save, _) = mpsc::channel(32);
        let (document_colors, _) = mpsc::channel(32);
        let (document_links, _) = mpsc::channel(32);
        let (pull_diagnostics, _) = mpsc::channel(32);
        let (pull_all_diagnostics, _) = mpsc::channel(32);
        let (code_action_hint, _) = mpsc::channel(32);
        let handlers = Handlers {
            completions: CompletionHandler::new(completions_tx),
            signature_hints,
            auto_save,
            document_colors,
            document_links,
            word_index: word_index::Handler::spawn(),
            pull_diagnostics,
            pull_all_documents_diagnostics: pull_all_diagnostics,
            code_action_hint,
        };
        Editor::new(
            theme_loader,
            syn_loader,
            Arc::new(Map::new(config, |c: &Config| c)),
            handlers,
            helix_loader::workspace_trust::WorkspaceTrust::fully_trusted(),
        )
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn debug_output_ring_buffer_drops_oldest_at_cap() {
        let mut editor = test_editor();
        for i in 0..DEBUG_OUTPUT_CAP + 3 {
            editor.push_debug_output(0, "build", &format!("line-{i}"));
        }
        assert_eq!(editor.debug_output.len(), DEBUG_OUTPUT_CAP);
        assert_eq!(editor.debug_output.front().unwrap().text, "line-3");
        assert_eq!(
            editor.debug_output.back().unwrap().text,
            format!("line-{}", DEBUG_OUTPUT_CAP + 2)
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn set_error_records_last_error() {
        let mut editor = test_editor();
        assert!(editor.last_error.is_none());
        editor.set_error("boom");
        assert_eq!(editor.last_error.as_deref(), Some("boom"));
        editor.set_error("boom2");
        assert_eq!(editor.last_error.as_deref(), Some("boom2"));
    }

    /// `[editor] focus-scope = "..."` 必须真的解析成枚举（kebab-case + 两种值）
    #[test]
    fn focus_scope_deserializes_from_kebab_case_toml() {
        let cfg: Config = toml::from_str("focus-scope = \"group\"").unwrap();
        assert_eq!(cfg.focus_scope, FocusScope::Group);
        let cfg: Config = toml::from_str("focus-scope = \"geometry\"").unwrap();
        assert_eq!(cfg.focus_scope, FocusScope::Geometry);
        // 缺省 = geometry（老手感）
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.focus_scope, FocusScope::Geometry);
        // 拼错直接报错（deny_unknown_fields + 枚举白名单）
        assert!(toml::from_str::<Config>("focus-scope = \"nope\"").is_err());
    }

    /// `[editor] focus-indicator = "..."` 解析成枚举（kebab-case + 三种值）。
    #[test]
    fn focus_indicator_deserializes_from_kebab_case_toml() {
        let cfg: Config = toml::from_str("focus-indicator = \"frame\"").unwrap();
        assert_eq!(cfg.focus_indicator, FocusIndicator::Frame);
        let cfg: Config = toml::from_str("focus-indicator = \"compact\"").unwrap();
        assert_eq!(cfg.focus_indicator, FocusIndicator::Compact);
        let cfg: Config = toml::from_str("focus-indicator = \"none\"").unwrap();
        assert_eq!(cfg.focus_indicator, FocusIndicator::None);
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.focus_indicator, FocusIndicator::Frame);
        assert!(toml::from_str::<Config>("focus-indicator = \"statusline\"").is_err());
        assert!(toml::from_str::<Config>("focus-indicator = \"nope\"").is_err());
    }

    #[test]
    fn signature_help_timeout_defaults_to_zero_and_roundtrips() {
        let mut cfg = Config::default();
        assert_eq!(cfg.lsp.signature_help_timeout, 0);
        cfg.lsp.signature_help_timeout = 2500;
        let json = serde_json::to_value(&cfg).unwrap();
        assert_eq!(json["lsp"]["signature-help-timeout"], 2500);
        let back: Config = serde_json::from_value(json).unwrap();
        assert_eq!(back.lsp.signature_help_timeout, 2500);
    }

    fn named_doc(editor: &mut Editor, path: &str) -> DocumentId {
        let mut doc = Document::default(editor.config.clone(), editor.syn_loader.clone());
        doc.set_path(Some(std::path::Path::new(path)));
        editor.new_document(doc)
    }

    fn register_view(editor: &mut Editor, doc: DocumentId) -> ViewId {
        let view = View::new(doc, GutterConfig::default());
        let vid = editor.views.register_flat(view);
        if let Some(document) = editor.documents.get_mut(&doc) {
            document.ensure_view_init(vid);
        }
        vid
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn switch_in_view_and_local_removal_preserve_pane_lists() {
        let mut editor = test_editor();
        let a = named_doc(&mut editor, "a");
        let b = named_doc(&mut editor, "b");
        let c = named_doc(&mut editor, "c");
        let v1 = register_view(&mut editor, a);
        let v2 = register_view(&mut editor, c);
        editor.views.focus = v1;

        editor.switch_in_view(v1, b, Action::Replace);
        assert_eq!(editor.views.get(v1).doc, b);
        assert_eq!(editor.views.get(v1).pane_buffers, vec![a, b]);
        assert_eq!(editor.views.get(v2).doc, c);
        assert_eq!(editor.views.get(v2).pane_buffers, vec![c]);

        editor.views.get_mut(v1).pane_add(c);
        editor.views.get_mut(v1).doc = b;
        assert!(editor.remove_doc_from_view_pane(v1, c));
        assert_eq!(editor.views.get(v1).pane_buffers, vec![a, b]);
        assert_eq!(
            editor.views.get(v1).doc,
            b,
            "non-active removal keeps active"
        );

        assert!(editor.remove_doc_from_view_pane(v1, b));
        assert_eq!(editor.views.get(v1).pane_buffers, vec![a]);
        assert_eq!(editor.views.get(v1).doc, a, "active removal picks neighbor");

        assert!(editor.remove_doc_from_view_pane(v1, a));
        assert!(editor.views.get(v1).pane_buffers.is_empty());
        assert!(
            editor.documents.contains_key(&a),
            "local removal alone doesn't destroy doc"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn set_view_document_adds_target_to_pane_list() {
        let mut editor = test_editor();
        let a = named_doc(&mut editor, "a");
        let b = named_doc(&mut editor, "b");
        let v1 = register_view(&mut editor, a);
        editor.set_view_document(v1, b);
        assert_eq!(editor.views.get(v1).doc, b);
        assert_eq!(editor.views.get(v1).pane_buffers, vec![a, b]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn close_document_uses_pane_neighbor_and_cleans_all_lists() {
        let mut editor = test_editor();
        let a = named_doc(&mut editor, "a");
        let b = named_doc(&mut editor, "b");
        let c = named_doc(&mut editor, "c");
        let v1 = register_view(&mut editor, a);
        let v2 = register_view(&mut editor, c);
        {
            let view1 = editor.views.get_mut(v1);
            view1.pane_buffers = vec![a, b, c];
            view1.doc = b;
        }
        {
            let view2 = editor.views.get_mut(v2);
            view2.pane_buffers = vec![a, c];
            view2.doc = c;
        }
        editor.views.focus = v1;

        editor.close_document(b, false).unwrap();
        assert!(!editor.documents.contains_key(&b));
        let view1 = editor.views.get(v1);
        assert_eq!(view1.pane_buffers, vec![a, c]);
        assert_eq!(
            view1.doc, a,
            "closed active doc falls back to pane neighbor"
        );
        let view2 = editor.views.get(v2);
        assert_eq!(view2.pane_buffers, vec![a, c]);

        editor.close_document(c, false).unwrap();
        assert_eq!(editor.views.get(v1).pane_buffers, vec![a]);
        let view2 = editor.views.get(v2);
        assert_eq!(view2.pane_buffers, vec![a]);
        assert_eq!(view2.doc, a);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn orphan_reclaim_closes_only_unshared_docs_and_refuses_modified() {
        let mut editor = test_editor();
        let a = named_doc(&mut editor, "a");
        let b = named_doc(&mut editor, "b");
        let c = named_doc(&mut editor, "c");
        let v1 = register_view(&mut editor, a);
        let v2 = register_view(&mut editor, c);
        {
            let view1 = editor.views.get_mut(v1);
            view1.pane_buffers = vec![a, b];
            view1.doc = a;
        }
        {
            let view2 = editor.views.get_mut(v2);
            view2.pane_buffers = vec![b, c];
            view2.doc = c;
        }

        let orphans = editor.orphan_docs_for_view(v1);
        assert_eq!(orphans.unmodified, vec![a]);
        assert!(orphans.modified.is_empty());

        editor.remove_view_and_reclaim(v1, false).unwrap();
        assert!(!editor.views.contains(v1));
        assert!(!editor.documents.contains_key(&a), "orphan doc closed");
        assert!(editor.documents.contains_key(&b), "shared doc kept");
        assert!(editor.documents.contains_key(&c));

        // Modified orphan blocks removal unless forced.
        let d = named_doc(&mut editor, "d");
        let v3 = register_view(&mut editor, d);
        editor.views.get_mut(v3).pane_buffers = vec![d, b];
        {
            let doc = editor.documents.get_mut(&d).unwrap();
            let insert = helix_core::Transaction::insert(doc.text(), doc.selection(v3), "x".into());
            assert!(doc.apply(&insert, v3));
        }
        assert!(editor.documents.get(&d).unwrap().is_modified());
        let refused = editor.remove_view_and_reclaim(v3, false);
        assert!(refused.is_err(), "modified orphan must block");
        assert!(editor.views.contains(v3));
        assert!(editor.documents.contains_key(&d));

        editor.remove_view_and_reclaim(v3, true).unwrap();
        assert!(!editor.views.contains(v3));
        assert!(
            !editor.documents.contains_key(&d),
            "force closes modified orphan"
        );
        assert!(editor.documents.contains_key(&b));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn move_in_view_list_reorders_only_that_view() {
        let mut editor = test_editor();
        let a = named_doc(&mut editor, "a");
        let b = named_doc(&mut editor, "b");
        let c = named_doc(&mut editor, "c");
        let v1 = register_view(&mut editor, a);
        let v2 = register_view(&mut editor, c);
        editor.views.get_mut(v1).pane_buffers = vec![a, b, c];
        editor.views.get_mut(v2).pane_buffers = vec![a, b, c];

        assert!(editor.move_in_view_list(v1, a, 2));
        assert_eq!(editor.views.get(v1).pane_buffers, vec![b, c, a]);
        assert_eq!(editor.views.get(v2).pane_buffers, vec![a, b, c]);
    }
}
