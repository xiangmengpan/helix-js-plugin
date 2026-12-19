// helix.d.ts — Helix JS 插件 API 类型声明(ambient global)
//
// 用途:给 tsserver(typescript-language-server)补上 `helix.` 的补全/签名提示。
// 插件 .js 是全局脚本(无 import/export),本文件也不含 export → `helix` 声明为
// 全局符号,项目内所有 JS 文件可见。
//
// 接线方式(二选一):
//   1. 目录级:插件根目录放 jsconfig.json,include 覆盖 "**/*.js" 与本文件(见 plugins/jsconfig.json)
//   2. 文件级:每个插件文件头部加 `/// <reference path="helix.d.ts" />`(相对路径)
//
// 依据:helix-js/src/lib.rs 绑定注册表 + docs/plugin-api.md + docs/api/*.md。

/// <reference path="./helix.editor.d.ts" />

declare const helix: Helix;
declare const TABBAR_ID: number;

// ────────────────────────── 基础类型 ──────────────────────────

type PanelSide = "right" | "left" | "bottom";
type SplitDir = "right" | "left" | "top" | "bottom";
type TerminalMode = "dock" | "fullscreen" | "floating" | "minimized";
type Mode = "normal" | "insert" | "select";
type KeyResult = "close" | "handled" | "ignore";
/** `term-key` 钩子的返回值:`pass` 直通 pty / `consume` 消费 / `minimize` 最小化 / `close` 关闭终端 */
type TermKeyResult = "pass" | "consume" | "minimize" | "close" | void;

/** 0-based 行列坐标 */
interface Pos {
  row: number;
  col: number;
}

/** onKey 收到的按键对象 */
interface PluginKey {
  /** 键名。**没有 BackTab**：Shift-Tab 归一化成 `{name:"Tab", shift:true}` */
  name: string; // 字符 | Enter|Esc|Tab|Backspace|Delete|Insert|方向键|Home|End|PageUp|PageDown|F1..F12
  shift: boolean;
  ctrl: boolean;
  alt: boolean;
}

/** 可编辑文档快照:坐标为命令开始时原始快照,越界自动 clamp,一次命令 = 一次撤销 */
interface Doc {
  path: string | null;
  text: string;
  cursor: Pos;
  selection: { anchor: Pos; head: Pos };
  insert(row: number, col: number, text: string): void;
  replace(sr: number, sc: number, er: number, ec: number, text: string): void;
  delete(sr: number, sc: number, er: number, ec: number): void;
}

/** 命令 ctx = 只读快照 + 编辑队列 */
interface CommandContext {
  path: string | null;
  text: string;
  cursor: Pos;
  selection: { anchor: Pos; head: Pos };
  doc: Doc;
}

/** render 返回值:行数组(string 或 {text,style})或 el 组件树 */
interface StyledText {
  text: string;
  style?: string | null;
}
type RenderLine = string | StyledText;
type RenderContent = RenderLine[] | ElNode | DrawSentinel;
type RenderFn = (focus: string | null, ctx: { width: number; height: number }) => RenderContent;

type KeyHandler = (key: PluginKey, doc: Doc) => KeyResult;

// ────────────────────────── 绘制原语(helix.draw) ──────────────────────────

/** `helix.draw.done()` 的返回值：把本帧的 op 交给宿主 */
type DrawSentinel = { type: "draw" };

type DrawBorder = "plain" | "round" | "double" | "thick" | "none";

interface DrawTextOpts {
  style?: string | null;
  /** 最大显示宽度（列） */
  maxWidth?: number;
}

interface DrawRectOpts {
  /** 边框/整块的主题 scope 名 */
  style?: string | null;
  /** 边框字符集，缺省 plain */
  border?: DrawBorder;
  /** `true` = 用 `style` 填内部；字符串 = 用该 scope 填内部（铺底色） */
  fill?: boolean | string;
  /** 上边框上的标题（字符串或富文本段） */
  title?: string | StyledText[];
}

// ────────────────────────── el 组件树 ──────────────────────────

type ElNode =
  | {
      type: "text";
      text: string | StyledText[]; // 字符串或富文本段(一行多色)
      style?: string | null;
      width?: number; // 截断上限
      flex?: number;
      wrap?: boolean;
    }
  | {
      type: "row" | "col"; // 水平并排 / 垂直堆叠
      children: ElNode[];
      gap?: number;
    }
  | {
      /** 带边框的容器：框是绘制原语，子节点在**框内**按 col 布局（button/input 照旧可聚焦） */
      type: "box";
      children: ElNode[];
      /** 边框字符集（缺省 plain）；none = 只当分组，不占边框格 */
      border?: "plain" | "round" | "double" | "thick" | "none";
      /** 标题：画在上边框上（`╭ ti ─╮`） */
      title?: string | StyledText[];
      style?: string | null;
      /** **外框**尺寸（含边框） */
      width?: number;
      height?: number;
      flex?: number;
    }
  | {
      type: "scroll"; // 高度裁剪容器(保留最后 height 行)
      children: ElNode[];
      height?: number;
      offset?: number;
    }
  | {
      type: "button";
      label: string;
      id?: string; // 有 id → 可聚焦,Enter/Space 触发 onPress
      onPress?: () => void;
      style?: string | null;
    }
  | {
      type: "input";
      id: string; // 可聚焦;value 由引擎权威维护(JS 传值仅初始化)
      value?: string;
      width?: number;
      multiline?: boolean; // true → Enter 换行/Up-Down 行间移动
      onChange?: (v: string) => void;
      onKey?: (k: PluginKey) => void;
    };

// ────────────────────────── 弹窗 / 面板 ──────────────────────────

interface PopupOptions {
  render: RenderFn;
  onKey?: KeyHandler;
  onClose?: () => void;
  width?: number; // 尺寸上限(clamp)
  height?: number;
  position?: Pos | "center" | "bottom"; // 锚点 / 居中 / 贴底（bottom 预留 statusline；未消费按键直接透传，关闭由 onKey 负责）
  /** 打开该层时**不退出** `Pane` 平级模式（which-key 的非模态提示层用）。
   *  普通弹窗/菜单不要设：它们需要退出平级模式才能收到键。 */
  keep_pane_mode?: boolean;
  /** 未消费键直接透传：外层不做 Esc 自关 / Page 滚动兜底（which-key 居中分页用）。
   *  缺省按位置取默认：`"bottom"` 为 true，`"center"` / 锚点为 false。 */
  delegate_unhandled?: boolean;
  /** 绑定一个**键位作用域**（`helix.keymap.scope` 的名字）：该作用域的 `passthrough`
   *  键会绕过弹层交回编辑器，`swallow` 决定未命中键的去向。不写 = 现状（弹层全收）。 */
  scope?: string;
}
interface PanelOptions {
  side: PanelSide; // 白名单 right|left|bottom(无 top)
  size: number;
  render: RenderFn; // 面板 render 固定收到 focus = null
  onKey?: KeyHandler;
  /** 绑定键位作用域（同 `PopupOptions.scope`）。面板本来就是非模态，主要是给提示/诊断用。 */
  scope?: string;
  onClose?: () => void;
  focusable?: boolean; // 面板内 button/input 的 Tab 焦点路由（与"拿到键盘焦点"无关）
  /**
   * 切分目标（与 `open_terminal`/`split` 的 `at` 同语义）：
   * - 省略 = 在**当前叶子**上切（编辑器已经分过屏时，面板只会占其中一片）；
   * - `"root"`（或 `"active"`）= 在**根节点**上切一刀 ⇒ 面板拿整条边、**全高/全宽**，
   *   之后的切分都发生在剩下的区域里。想做"侧栏整列"就用这个（`rail: true` 时以 rail 为准）。
   * - 数字 = 在那个**组 id** 的区域上切。
   */
  at?: "root" | "active" | number;
  /**
   * 侧栏轨道（rail）：贴 root 边缘、**固定全高**、不参与窗口分割；注册即聚焦。
   *
   * - **全局只能有一条 rail**：注册新的会把旧的取掉（两个侧栏插件都用 rail 会互相驱逐）；
   * - 与 `focusable` 无关：面板打开后本身就是活动叶子 ⇒ 按键直达 `onKey`，
   *   所以"想让面板能按键"**不需要** rail；
   * - rail 上 `Esc` / 裸 `l` 回主区（`C-\` 同效）。
   */
  rail?: boolean;
}

// ────────────────────────── 进程 / fs ──────────────────────────

interface SpawnOptions {
  /** string = 过平台 shell；string[] = argv（跨平台，不经 shell） */
  cmd: string | string[];
  pty?: boolean;
  /** 必须提供（核心实现要求）；不需要内容也传空函数 */
  onChunk: (chunk: string) => void;
  onExit?: (code: number) => void;
}
interface DirEntry {
  name: string;
  is_dir: boolean;
  path: string;
}
interface Stat {
  is_dir: boolean;
  size: number;
  mtime: number;
}

// ────────────────────────── 终端 / 布局 ──────────────────────────

interface TerminalOptions {
  /** string = 过平台 shell；string[] = argv（不经 shell，跨平台）。 */
  cmd: string | string[];
  side?: PanelSide;
  size?: number;
  /** 嵌入已有 PluginPanel（open_panel 返回值），不 split 新叶子。 */
  embed?: number;
  /** 嵌入时顶部留给 JS 面板头部的行数（dapui tab 条通常为 2）。 */
  top?: number;
  /** 子进程工作目录。 */
  cwd?: string;
  /** 环境变量增删；`null` 表示从继承环境里删除。 */
  env?: Record<string, string | null>;
  /** pty 子进程起来后回调系统 pid（`runInTerminal` 回 processId 用）。 */
  onSpawn?: (pid: number) => void;
  onExit?: () => void;
}
interface TermInfo {
  view_id: number;
  cmd: string;
}
interface SplitLeafOptions {
  terminal?: { cmd: string; size?: number };
  panel?: { render: RenderFn; onKey?: KeyHandler; size?: number };
}
interface BufferInfo {
  id: number;
  name: string; // 无名 buffer 的占位名,如 "[scratch]"
  path: string | null; // 未绑定路径(scratch)为 null
  dirty: boolean;
  /** 有效只读态：`doc.readonly || doc.readonly_forced` */
  readonly: boolean;
  language: string | null; // 未识别语言为 null
}

/** `buffer.set_selection` / `buffer.text` 的 0-based 行列位置（列按字符计）。 */
interface BufferSelectionPosition {
  row: number;
  col: number;
}

/** which-key / set_keymap_hint 的前缀条目。 */
interface KeymapHintEntry {
  keys: string;
  doc: string;
  command: string | null;
  owner: string | null;
  kind: "command" | "macro" | "sequence" | "node";
}

interface KeymapHintCtx {
  title: string;
  mode: Mode | null;
  prefix: string | null;
  entries: KeymapHintEntry[];
}

/** `set_prompt_render` 回调收到的一条补全候选。 */
interface PromptCompletion {
  text: string;
  /** 主题 scope（如 `ui.text.directory`）；null = `ui.text`。 */
  style: string | null;
  /** 候选自身的首行说明。 */
  doc: string | null;
}

/** `set_prompt_render` 回调收到的命令行状态快照。 */
interface PromptRenderCtx {
  width: number;
  height: number;
  /** 提示前缀：`:` / `/` … */
  prefix: string;
  /** 当前输入行（不含前缀）。 */
  line: string;
  /** 光标前的显示列宽。 */
  cursor: number;
  /** 空行时的历史建议。 */
  suggestion: string | null;
  /** 当前输入的首行 doc。 */
  doc: string | null;
  completions: PromptCompletion[];
  selected: number | null;
}

/** `set_picker_render` 回调收到的 picker 状态快照。 */
interface PickerRenderCtx {
  width: number;
  height: number;
  title: string;
  query: string;
  /** 查询光标在 `> ` 之后的显示列宽。 */
  prompt_cursor: number;
  matched: number;
  total: number;
  cursor: number;
  offset: number;
  running: boolean;
  preview: boolean;
  rows: string[][];
}

/** `buffer.text` 的可选半开范围；缺省端点为文档开头/结尾。 */
interface BufferTextRange {
  start?: BufferSelectionPosition;
  end?: BufferSelectionPosition;
}

interface BufferSelection {
  anchor: BufferSelectionPosition;
  head: BufferSelectionPosition;
}

/** 窗口（View）快照。`pane_id` 仅 BufferLeaf 有；主 EditorView 渲染的窗口为 null。 */
interface WindowScroll {
  /** 视口首字符的 char 偏移 */
  anchor: number;
  horizontal: number;
  vertical: number;
}

interface WindowSelection extends BufferSelection {
  /** 全部选区（含主选区） */
  ranges: BufferSelection[];
  /** 主选区在 ranges 中的下标 */
  primary: number;
}

interface WindowInfo {
  id: number;
  buffer_id: number;
  /** 仅 BufferLeaf 有；未认领窗口 / EditorView / 面板 / 终端为 null */
  pane_id: number | null;
  focused: boolean;
  area: { x: number; y: number; w: number; h: number };
  selection: WindowSelection | null;
  scroll: WindowScroll | null;
}

/** 命令元数据。`source:"native"` 的命令只可列出/查询，Phase 3 里还不能通过
 *  `helix.command.run` 执行或 `override`；JS 命令为 `source:"plugin"`。 */
interface CommandInfo {
  name: string;
  kind: "static" | "typed" | "plugin";
  source: "native" | "plugin";
  doc: string | null;
  /** native 命令的别名；JS 命令当前为空数组 */
  aliases: string[];
  /** JS 命令的注册 owner；native 命令没有此字段 */
  owner?: string | null;
}

type KeymapEntryKind = "command" | "macro" | "sequence" | "node";

/** 插件作用域的一条结构化键位。 */
interface ScopeEntry {
  keys: string;
  doc: string;
  /** 英文说明（可选）；`which-key` 在 `language = "en"` 时优先用它。 */
  docEn?: string | null;
  command: string | null;
  owner: string | null;
}

/** 核心 keymap 的一条展开项。`node` 是前缀（如 `g`），不是可执行绑定。 */
interface KeymapEntry {
  mode: "normal" | "select" | "insert";
  /** 统一显示串，如 `"gg"` / `"<space>f"` */
  keys: string;
  kind: KeymapEntryKind;
  /** kind === "command" | "macro" 时的命令名 */
  command?: string;
  /** kind === "sequence" 时的命令序列 */
  commands?: string[];
  /** kind === "node" 时的节点标签 */
  label?: string;
  doc?: string;
  /** 插件绑定的属主；native 绑定没有此字段 */
  owner?: string;
  /** 该前缀节点是否为 sticky 节点；非 node 项恒为 false */
  sticky: boolean;
}

/** keymap 分层统计。`base` 是核心/用户配置，`plugin:<owner>` 是插件覆盖。 */
interface KeymapLayer {
  mode: "normal" | "select" | "insert";
  name: string;
  source: "native" | "plugin";
  owner: string | null;
  entries: number;
}

/** 变量作用域：global 或挂在某个 buffer/window/pane/content 上。 */
type VarScope =
  | "global"
  | `buffer:${number}`
  | `window:${number}`
  | `pane:${number}`
  | `content:${number}`;

/** `helix.var.list()` 的一项；值是 set 时传入的 JSON 值。 */
interface VarInfo {
  name: string;
  scope: VarScope;
  value: unknown;
  /** 设置该变量的插件 owner；核心/匿名调用为 null */
  owner: string | null;
}

type ContentProviderKind = "terminal" | "panel" | "custom";

/** 内容协议里的稳定类别；`kind` 是历史 Rust 类型名，`content_kind` 才是稳定枚举。 */
type ContentKind = "editor" | "buffer" | "terminal" | "panel" | "picker" | "custom";

/** 一个内容实例（Phase C）。`id` 单调递增、不复用。 */
interface ContentInfo {
  id: number;
  kind: ContentKind;
  title: string;
  /** ContentCaps 位集；Phase C 仍以数字暴露，和 `pane.list().caps` 同源。 */
  caps: number;
  owner: string | null;
  /** provider id（当前与 owner 同源；buffer/editor 为 null） */
  provider: string | null;
  generation: number;
  alive: boolean;
  /** 没有挂到任何 pane 时为 true */
  hidden: boolean;
  /** 可见时挂载的 pane id；隐藏时为 null */
  pane_id: number | null;
  /**
   * 文本内容绑定的 view id；terminal/panel 为 null。
   * `buffer` 是固定视图；`editor`（主编辑器叶子）是动态的——随焦点指向当前
   * 渲染的文本视图，可用于 `helix.content.buffer(...)` 解析回 buffer。
   */
  view_id: number | null;
}

/** `content.get/describe/close` 接受数字 id 或 `{ id }`。 */
type ContentRef = number | { id: number };

/** `helix.content.register_provider` 返回的 provider 描述。 */
interface ContentProviderInfo {
  id: string;
  title: string;
  kind: ContentProviderKind;
  /** 单字符；`C-p <key>` 直接触发。核心 Pane 键位不可占用 */
  default_key: string | null;
  /** 触发时运行的 JS 命令名 */
  command: string;
  /** 注册插件；核心/匿名调用为 null */
  owner: string | null;
}

type HelixObjectKind =
  | "buffer"
  | "window"
  | "pane"
  | "content"
  | "command"
  | "keymap"
  | "var";

/** 统一对象引用。`gen` 是宿主分配的代次；对象关闭/重建后旧引用会失效。 */
interface HelixObjectRef {
  kind: HelixObjectKind;
  id: number | string;
  gen: number;
}

interface HelixObjectRelations {
  buffer_ids: (number | string)[];
  window_ids: (number | string)[];
  pane_ids: (number | string)[];
}

/** `helix.server.rows(cb)` 回调收到的行(字段来自 Rust 侧 `ServerRow`) */
interface ServerRow {
  name: string;
  kind: string;
  languages: string[];
  installed: boolean;
  local: boolean;
  version: string | null;
  description: string;
  homepage: string | null;
  installable: boolean;
  upgradable: boolean;
  needs_version: boolean;
  /** 安装所需工具链（配方 requires） */
  requires: string[];
  /** 其中当前**不在 PATH** 的（UI 标 `需 go`） */
  missing_requires: string[];
  bin: string | null;
  source: string | null;
}

/** `helix.server.task(items, cb)` 的入参项 */
interface ServerTaskItem {
  op: string; // 批处理动作;具体取值由 server 管理器决定
  name: string;
  version?: string; // 配方 needs_version 时必填(给非字符串会抛错,不静默丢弃)
}

/** `helix.server.task(items, cb)` 回调收到的事件 */
interface ServerTaskEvent {
  task_id: number;
  seq: number; // 同批次内从 0 递增
  name: string;
  kind: "phase" | "progress" | "done" | "error";
  msg?: string | null;
  bytes?: number | null;
  total?: number | null;
}

// ────────────────────────── picker ──────────────────────────

interface PickerOptions {
  columns: string[];
  items: () => PickerRow[] | Promise<PickerRow[]>;
  preview?: (...payload: unknown[]) => unknown;
  action?: (...payload: unknown[]) => unknown;
  /** 可选键位钩子:核心**不认识**的键会先问它。
   *  仅返回字符串 "handled" 才算消费;抛错/返回其它 => 未处理。
   *  核心键(Esc/Enter/Tab/翻页…)由核心先处理 => 插件拿不到,无法重绑;
   *  纯字符输入永不交给插件。仅在按键时调用(不在每帧路径)。 */
  onKey?: (e: PickerKeyEvent) => "handled" | undefined;
}
/** onKey 收到的事实(只读) */
interface PickerKeyEvent {
  key: string;
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  query: string;
  selected: number;
}
type PickerRow = unknown[] | { cells: unknown[]; payload?: unknown[] };

// ────────────────────────── 主题 / 装饰 ──────────────────────────

type ThemeColor =
  | string
  | { fg?: string; bg?: string; modifiers?: string[] };
interface CompletionCtx {
  label: string;
  kind: string;
  kindNum: number;
  provider: string;
  detail: string;
  deprecated: boolean;
  matchIndices: number[];
}
// ────────────────────────── DAP（调试） ──────────────────────────

/** `dap.sessions()` 的一项。`id` 是**稳定的对外数字 id**（写进快照、可再传回 API）。 */
interface DapSessionInfo {
  id: number;
  /** 调试适配器名（`languages.toml` 的 `[language.debugger].name`，如 `lldb-dap`） */
  name: string;
  state: "starting" | "running" | "stopped" | "terminated";
  /** 是否是当前默认会话（命令与省略 `id` 的 API 都作用于它） */
  active: boolean;
  /** 当前线程 id（停止时才有） */
  thread?: number | null;
  /** 当前栈帧（`line`/`column` **0 起始**） */
  frame?: { id: number; name: string; line: number; column: number } | null;
  /** adapter 声明的异常断点过滤器（`default` 来自 capabilities，UI 用来画勾选表） */
  filters: { filter: string; label: string; default: boolean }[];
}

/** `dap.configs()` 的一项：可用调试配置。P1 只有 `source: "lang"`（`languages.toml` 模板）。 */
interface DapConfigInfo {
  name: string;
  request: "launch" | "attach";
  language?: string;
  source: "lang" | "toml" | "json";
  adapter: string;
}

/** `dap.list_breakpoints()` 的一项。`line` **0 起始**；`verified/message` 由 adapter 回填。 */
interface DapBreakpointInfo {
  path: string;
  line: number;
  /** DAP 列号（1 起始）；0/缺省 = 整行 */
  column?: number | null;
  condition?: string | null;
  hit?: string | null;
  log?: string | null;
  verified: boolean;
  message?: string | null;
  id?: number | null;
  enabled: boolean;
}

interface DapThread {
  id: number;
  name: string;
}

/** `dap.stack_frames()` 的一项（`line`/`column`/`end_line`/`end_column` 全 **0 起始**）。 */
interface DapStackFrame {
  id: number;
  name: string;
  source?: string | null;
  line: number;
  column: number;
  end_line?: number | null;
  end_column?: number | null;
}

interface DapScope {
  name: string;
  variablesReference: number;
  expensive: boolean;
}

interface DapVariable {
  name: string;
  value: string;
  type?: string | null;
  /** >0 ⇒ 可继续 `dap.variables(r)` 展开 */
  variablesReference: number;
  namedVariables?: number | null;
  indexedVariables?: number | null;
}

/**
 * `helix.dap.*` —— 调试（DAP）。
 *
 * 约定：
 * - `row`/`line` 一律 **0 起始**（与 `helix.lsp.*` / `set_virtual_text` 一致）；
 * - `id` 省略 = 当前活动会话；没有会话时**拒绝**（不是静默返回 null）；
 * - 查询/动作返回 Promise，失败时 reject（消息来自 adapter）；
 * - 状态走快照（`sessions()`，同步、零 IO）+ 事件（`helix.on("dap-*")`）。
 */
interface DapNamespace {
  sessions(): DapSessionInfo[];
  configs(): DapConfigInfo[];
  list_breakpoints(path?: string): DapBreakpointInfo[];
  launch(name?: string, args?: Record<string, unknown>, id?: number): Promise<DapSessionInfo>;
  attach(name?: string, args?: Record<string, unknown>, id?: number): Promise<DapSessionInfo>;
  terminate(id?: number): Promise<void>;
  /** 把某个**已存在**的会话设为 active（纯本地状态；省略 `id` 会报错） */
  switch_session(id: number): Promise<void>;
  /** 把活动线程的 active frame 切到指定栈帧（纯本地状态） */
  switch_frame(frame: number): Promise<void>;
  /**
   * 回复 adapter 的 `runInTerminal` 反向请求。
   * dapui 收到 `dap-run-in-terminal` 后，用内嵌 pty 启动完再调用。
   */
  reply_run_in_terminal(
    id: number,
    seq: number,
    result: { process_id?: number; shell_process_id?: number; error?: string },
  ): Promise<void>;
  restart(id?: number): Promise<void>;
  continue(id?: number): Promise<void>;
  pause(thread?: number, id?: number): Promise<void>;
  step_in(id?: number): Promise<void>;
  step_out(id?: number): Promise<void>;
  next(id?: number): Promise<void>;
  threads(id?: number): Promise<DapThread[]>;
  stack_frames(thread: number, id?: number): Promise<DapStackFrame[]>;
  scopes(frame: number, id?: number): Promise<DapScope[]>;
  /**
   * 取变量。`start`/`count` 用于**分页**（需要 adapter 声明 `supportsVariablePaging`；
   * lldb-dap 支持）。省略 = 一次全取。
   */
  variables(reference: number, id?: number, start?: number, count?: number): Promise<DapVariable[]>;
  eval(expr: string, frame?: number, id?: number): Promise<{ result: string; type?: string | null; variablesReference: number }>;
  /** 反汇编（`disassemble`）；instructionOffset 可为负（当前地址之前）。 */
  disassemble(
    memoryReference: string,
    count: number,
    offset?: number,
    instructionOffset?: number,
    id?: number,
  ): Promise<{ address: string; instruction: string; symbol?: string | null; location?: { path?: string | null } | null; line?: number | null; column?: number | null }[]>;
  /** 读内存（`readMemory`）；`data` 是 base64。 */
  read_memory(memoryReference: string, count: number, offset?: number, id?: number): Promise<{ address: string; data: string; unreadableBytes?: number | null }>;
  /** 写内存（`writeMemory`）；`data` 是 base64。 */
  write_memory(memoryReference: string, data: string, offset?: number, allowPartial?: boolean, id?: number): Promise<{ bytesWritten?: number | null; offset?: number | null }>;
  /** 数据断点信息（`dataBreakpointInfo`）；reference 可为 null。 */
  data_breakpoint_info(reference: number | null, name: string, frame?: number, id?: number): Promise<{ dataId?: string | null; description: string; accessTypes?: string[] | null; canPersist?: boolean | null }>;
  set_data_breakpoints(breakpoints: { dataId: string; accessType?: string; condition?: string; hitCondition?: string }[], id?: number): Promise<unknown>;
  set_function_breakpoints(breakpoints: { name: string; condition?: string; hitCondition?: string }[], id?: number): Promise<unknown>;
  set_instruction_breakpoints(breakpoints: { instructionReference: string; offset?: number; condition?: string; hitCondition?: string }[], id?: number): Promise<unknown>;
  /** 模块列表（`modules`）；路径已按 `pathMappings` 映射到本地。 */
  modules(
    start?: number,
    count?: number,
    id?: number,
  ): Promise<{ id: string; name: string; path?: string | null; version?: string | null; symbolStatus?: string | null; symbolFilePath?: string | null; isOptimized?: boolean | null; isUserCode?: boolean | null }[]>;
  /** 已加载源码（`loadedSources`）。 */
  loaded_sources(id?: number): Promise<{ name?: string | null; path?: string | null; sourceReference?: number | null }[]>;
  /** 设置变量值（`setVariable`）。 */
  set_variable(reference: number, name: string, value: string, id?: number): Promise<{ value: string; type?: string | null; variablesReference: number }>;
  /** REPL 补全（`completions`）。 */
  completions(text: string, column: number, frame?: number, id?: number): Promise<{ label: string; text?: string | null; sortText?: string | null; detail?: string | null }[]>;
  /** 异常详情（`exceptionInfo`）。 */
  exception_info(thread: number, id?: number): Promise<{ exceptionId: string; description?: string | null; breakMode?: string | null; details?: unknown }>;
  /** 给表达式赋值（`setExpression`）：监视表达式 / `obj.field` 等没有 variablesReference 的 lvalue。 */
  set_expression(expr: string, value: string, frame?: number, id?: number): Promise<{ value: string; type?: string | null; variablesReference: number }>;
  /** 查询某行所有断点位置（`breakpointLocations`，需要 adapter 支持）。`row` 0 起始，`column` 1 起始。 */
  breakpoint_locations(
    path: string,
    row: number,
    opts?: { column?: number; end_row?: number; end_column?: number },
  ): Promise<{ line: number; column?: number | null; end_line?: number | null; end_column?: number | null }[]>;
  /** 反向继续（`reverseContinue`，需要 `supportsStepBack`）。 */
  reverse_continue(id?: number): Promise<void>;
  /** 结束一个或多个线程（`terminateThreads`，需要 `supportsTerminateThreadsRequest`）。 */
  terminate_threads(ids: number | number[], id?: number): Promise<void>;
  set_breakpoint(
    path: string,
    row: number,
    opts?: { condition?: string; hit?: string; log?: string; enabled?: boolean; column?: number },
  ): Promise<void>;
  remove_breakpoint(path: string, row: number): Promise<void>;
  clear_breakpoints(path?: string): Promise<void>;
  set_exception_breakpoints(filters: string[]): Promise<void>;
  /** 逃生口：任意 DAP 请求，响应 body 原样返回（进阶用法，不做类型映射）。 */
  request(name: string, args?: Record<string, unknown>, id?: number): Promise<unknown>;
}

/** `set_statusline` 的入参（与 `helix-js/src/types.rs::StatuslineCtx` 一一对应） */
interface StatuslineCtx {
  path: string | null;
  mode: string;
  cursor: Pos;
  total_lines: number;
  diagnostics_error: number;
  diagnostics_warning: number;
  /** true = 平级窗口模式（`C-w` / pane mode），图标用 */
  window_mode: boolean;
  /** 活动窗口类型：`"editor"|"buffer"|"terminal"|"panel"` */
  active_leaf_type: string;
  active_leaf_path: string | null;
  modified: boolean;
  selections: number;
  /** 主选区序号（从 0 起） */
  selections_primary: number;
  read_only: boolean;
  encoding: string;
  line_ending: string;
  register: string | null;
  primary_selection_length: number;
  indent_style: string;
  file_type: string | null;
  /** 当前工作目录的**末段名**（不是全路径；要全路径用 `helix.cwd()`） */
  cwd: string;
  code_action_hint: boolean;
  workspace_diagnostics_error: number;
  workspace_diagnostics_warning: number;
  workspace_diagnostics_info: number;
  workspace_diagnostics_hint: number;
  /** LSP 进度帧；无进行中任务时为 null */
  spinner: string | null;
}

/** 状态栏的一段（`set_statusline` 返回数组 = 富文本，`replace: true` 时整体接管） */
interface StatuslinePart {
  text: string;
  /** 主题 scope 名（如 `"ui.statusline"` / `"error"`）；解析失败/省略 = 无样式 */
  style?: string | null;
  /** 缺省 `"left"`；`"center"` 居中、`"right"` 右对齐（受 `zones` 比例约束） */
  zone?: "left" | "center" | "right";
}

/** `set_statusline` 第二参：整体接管状态栏时的分区比例 */
interface StatuslineOptions {
  /** true = 整行由插件控制（默认组件不渲染）；false/省略 = 与内置状态栏共存 */
  replace?: boolean;
  /** `[左, 中, 右]` 比例，缺省 `[1,1,1]`；`replace: true` 时生效 */
  zones?: [number, number, number];
}

// ────────────────────────── LSP(原始协议 JSON) ──────────────────────────

interface LspPos {
  row: number;
  col: number;
}
interface LspRange {
  start: LspPos;
  end: LspPos;
}
interface LspHover {
  contents: unknown;
  range?: LspRange;
}
interface LspCompletionResult {
  isIncomplete: boolean;
  items: unknown[];
}
interface LspLocation {
  path?: string; // 便利字段
  range?: LspRange;
}

// ────────────────────────── 事件 ──────────────────────────

// 边界协议(B-1):事件 payload 具名化 + 版本化。
//
// 每个事件的 handler 在**位置参数之后**多收一个 payload 对象:它是 `api_version`
// 与具名字段的唯一真相,位置参数只是历史形状(向后兼容,不再扩展)。
// 也可用 `helix.api_version` 在运行时做版本分支。

interface EvPos {
  row: number;
  col: number;
}
interface EvRange {
  start: EvPos;
  end: EvPos;
}
/** 与 `doc.changes[i]` 同形(同一份计算)
 */
interface EvChange {
  oldRange: EvRange;
  newRange: EvRange;
}
/** 所有事件 payload 的公共头 */
interface EventHeader {
  /** 边界协议版本(== `helix.api_version`) */
  api_version: number;
  /** 事件名(= `helix.on` 的第一参) */
  type: EventName;
}
interface EventStartup extends EventHeader {
  /**
   * 启动时命令行让打开的东西数量:**文件/目录参数 + `--tutor` + 管道 stdin(非 tty)**。
   *
   * 为什么它不是"当前 buffer 有没有 path":`hx <目录>` 会先弹文件选择器再建无名 buffer、
   * `--tutor` 的 buffer 被 `set_path(None)`、管道 stdin 也没有路径 —— 这三种都是
   * "用户已经指定了要打开什么",只看 `doc.path` 会把它们判成空启动。
   * `0` 才是真正的"空启动"(该弹启动屏)。
   */
  open_paths: number;
}
/** `kind` 缺种类时是 **null**(不是 undefined) */
interface EventLayoutChange extends EventHeader {
  kind: string | null;
}
/** `save` / `buffer-open` / `buffer-close` / `theme-change` 的 payload */
interface EventDoc extends EventHeader {
  path: string | null;
  cursor: EvPos;
  selection: { anchor: EvPos; head: EvPos };
}
interface EventModeChange extends EventDoc {
  mode: string;
}
/** `cwd-change`:工作目录真的变了(`:cd` / `:lcd` / `:pop-directory`);`prev_cwd` 未知时是 null */
interface EventCwdChange extends EventHeader {
  cwd: string;
  prev_cwd: string | null;
}
interface EventDocChange extends EventDoc {
  /** 被改的文档 id。**逐文档派发**：同一轮 idle 可能发多条（每个有变更的文档一条），
   *  靠它分辨；`doc` 是该文档自己的快照（后台文档没有光标 ⇒ `cursor` 恒 `{row:0,col:0}`）。 */
  doc_id: number;
  changes: EvChange[];
}
interface EventPaneModeChange extends EventHeader {
  mode: string;
}
/** 内容协议事件（Phase C）。 */
interface EventContent extends EventHeader {
  content_id: number;
  kind: ContentKind;
  pane_id: number | null;
  title: string;
}
interface EventCursorMove extends EventHeader {
  doc_id: number;
  row: number;
  col: number;
  mode: string;
}
interface EventSelectionChange extends EventHeader {
  doc_id: number;
  count: number;
  primary: EvPos;
}
interface EventLspDiagnostics extends EventHeader {
  doc_id: number;
  diagnostics: unknown[];
}
interface EventTermOpen extends EventHeader {
  pty_id: number;
  cmd: string;
}
interface EventTermModeChange extends EventHeader {
  pty_id: number;
  mode: string;
}
interface EventTermExit extends EventHeader {
  pty_id: number;
  code: number;
}
interface EventTermResize extends EventHeader {
  pty_id: number;
  rows: number;
  cols: number;
}
interface EventTermTitle extends EventHeader {
  pty_id: number;
  title: string;
}
interface EventTermClose extends EventHeader {
  pty_id: number;
  reason: string;
}
interface EventTermKey extends EventHeader {
  pty_id: number;
  code: string;
  shift: boolean;
  ctrl: boolean;
  alt: boolean;
}
interface EventComponentEvent extends EventHeader {
  id: number;
  kind: string;
  x: number;
  y: number;
}
/** 全部事件 payload 的并集(按 `type` 区分) */
type EventPayload =
  | EventStartup
  | EventLayoutChange
  | EventDoc
  | EventModeChange
  | EventCwdChange
  | EventDocChange
  | EventPaneModeChange
  | EventCursorMove
  | EventSelectionChange
  | EventLspDiagnostics
  | EventTermOpen
  | EventTermModeChange
  | EventTermExit
  | EventTermResize
  | EventTermTitle
  | EventTermClose
  | EventTermKey
  | EventComponentEvent;

// <generated:helix-events>
// generated by `cargo xtask api-idl` from docs/protocol/helix-api.idl.json; do not edit by hand
type EventName =
  | "save"
  | "mode-change"
  | "cwd-change"
  | "buffer-open"
  | "buffer-close"
  | "doc-change"
  | "theme-change"
  | "term-open"
  | "term-activity"
  | "term-mode-change"
  | "term-exit"
  | "term-close"
  | "term-resize"
  | "term-title"
  | "term-key"
  | "component-event"
  | "lsp-diagnostics"
  | "cursor-move"
  | "selection-change"
  | "pane-mode-change"
  | "content-open"
  | "content-close"
  | "content-focus"
  | "content-blur"
  | "pane-content-change"
  | "layout-change"
  | "workspace-change"
  | "startup"
  | "dap-session"
  | "dap-stopped"
  | "dap-continued"
  | "dap-exited"
  | "dap-terminated"
  | "dap-output"
  | "dap-thread"
  | "dap-breakpoint"
  | "dap-breakpoints"
  | "dap-progress"
  | "dap-invalidated"
  | "dap-process"
  | "dap-module"
  | "dap-loaded-source"
  | "dap-run-in-terminal";
// </generated:helix-events>

// ────────────────────────── 主接口 ──────────────────────────

/** `plugin.json` 的 `activationEvents`：事件名取自 `EventName`。 */
type PluginActivationEvent =
  | "onStartup"
  | `onCommand:${string}`
  | `onEvent:${EventName}`;

/** 命令贡献：简写字符串或 `{ name, doc }`。 */
type PluginCommandContribution = string | { name: string; doc?: string };

interface PluginKeymapContribution {
  mode: Mode;
  /** 键序列（`space e` / `gd`），与 `helix.map` 同一语法。 */
  key: string;
  /** 必须是 `contributes.commands` 里的命令。 */
  command: string;
}

/** `plugin.json` 的 `contributes`（静态声明，当前只驱动命令/事件/键位）。 */
interface PluginContributions {
  commands?: PluginCommandContribution[];
  events?: EventName[];
  keymaps?: PluginKeymapContribution[];
}

/** `<plugin-root>/<name>/plugin.json` 的静态 manifest。 */
interface PluginStaticManifest {
  /** 必须等于插件目录名。 */
  name: string;
  version?: string;
  schema_version?: number;
  min_editor?: string;
  /** 入口（相对插件目录）；缺省 `plugin.js`。 */
  main?: string;
  deps?: string[];
  permissions?: {
    process?: boolean;
    fs_read?: boolean;
    fs_write?: boolean;
    /** 执行原生命令 / advice / override native 命令 */
    editor?: boolean;
  };
  activationEvents?: PluginActivationEvent[];
  contributes?: PluginContributions;
}

/** `helix.plugin.manifests()` 的一行：某个插件目录的静态 manifest 快照。 */
interface PluginStaticManifestInfo {
  /** 插件名（= 目录名）。 */
  name: string;
  /** 提供根（用户层 / 内置层的绝对路径）。 */
  root: string;
  /** 该目录有没有 `plugin.json`；旧插件为 `false`。 */
  has_manifest: boolean;
  /** 入口脚本是否已真正加载（lazy 插件首次执行命令后变 `true`）。 */
  loaded: boolean;
  /** manifest 只靠 `onCommand:` 激活且尚未加载。 */
  lazy: boolean;
  /** 解析出的入口 key（如 `demo/src/main.js`）；没有/非法 manifest → `null`。 */
  entry: string | null;
  /** `plugin.json` 声明的 `main`；未声明 → `null`（默认 `plugin.js`）。 */
  main: string | null;
  version: string | null;
  schema_version: number | null;
  min_editor: string | null;
  deps: string[];
  /** `plugin.json` 的能力清单；未声明 → `null`。 */
  permissions: {
    process: boolean;
    fs_read: boolean;
    fs_write: boolean;
    editor: boolean;
  } | null;
  /** `activationEvents` 原文（如 `onCommand:filetree`）。 */
  activation_events: string[];
  /** `contributes.commands` 的命令名（本阶段只读）。 */
  commands: string[];
  events: string[];
  keymaps: { mode: string; key: string; command: string }[];
  /** manifest 非法时的错误文本；合法/无 manifest → `null`（列表**不抛错**）。 */
  error: string | null;
}

interface HelixPlugin {
  /**
   * 安装插件(本地路径或 git URL):复制/clone → 写 manifest。
   * 结果经状态栏反馈;失败抛错。
   * 与 `:plugin install <path|git-url>` 同一实现。
   */
  install(arg: string): void;
  /**
   * 更新 git 源插件(`fetch` + `ff-only` 合并,记录新 HEAD)。
   * 省略 `name` = 更新全部;**`pinned` 的会被跳过**。
   * 与 `:plugin update [name]` 同一实现。
   */
  update(name?: string): void;
  /**
   * 移除插件:删 manifest 记录的文件与目录,并更新 manifest。
   * 与 `:plugin remove <name>` 同一实现。
   */
  remove(name: string): void;
  /**
   * 卸载**单个**插件:它注册的命令/事件/钩子/键位/主题覆盖/弹窗全部回收,
   * 其它插件不受影响;回收前会跑它的 `onUnload`。
   * 与 `:plugin-unload <name>` 同一实现。**入队**:在命令边界执行
   * (`onUnload` 要再进引擎,不能在当前回调里同步跑),所以返回值不代表已完成。
   * 清理边界见 `docs/api/plugin.md`:JS 全局变量回收不了,自己起的 pty 请在 `onUnload` 里关。
   */
  unload(name: string): void;
  /**
   * 所有插件目录的**静态 manifest**（`plugin.json`）快照，按插件名排序。
   *
   * - 用户层覆盖内置层（与加载解析同口径）；
   * - 没有 `plugin.json` 的旧插件也会列出（`has_manifest: false`）；
   * - 非法 manifest **不抛错**，该行带 `error`，便于 `:plugin list`/诊断展示；
   * - `lazy` = 只声明 `onCommand:` 且尚未加载；首次执行命令后 `loaded` 变 true。
   */
  manifests(): PluginStaticManifestInfo[];
  /**
   * 当前插件**现在**能做什么(能力清单的查询面)。
   *
   * 语义 = "不问就放行吗":没声明 `permissions` / 内置插件 ⇒ 全 `true`(legacy 放行);
   * 声明了则看声明或已记住的决定(未决定 ⇒ `false`,因为那次调用会被问一次)。
   * 用途:插件据此**降级**(例如没有 `process` 就不去调 git,而不是先失败一次)。
   */
  /** 声明加载依赖(拓扑加载)。`deps` 用**插件名**(如 `"icons"`)或文件 key;
   *  ⚠️ 依赖在**本脚本 eval 之后**才加载 ⇒ 顶层代码不能假定依赖已执行(要放到回调/命令里用)
   *
   *  `permissions`(C-1/C-2)是**能力清单**:
   *  * **不写**该字段 = legacy 语义(不拦截,存量插件零影响);
   *  * **写了**之后,未列出的能力首次使用时会被**询问**(本次拒绝 +
   *    记入待授权),用 `:js-permission allow <plugin> <cap>` 授权。
   *  * 随软件分发的内置插件(用户插件目录以外)永不询问。 */
  (
    name: string,
    opts: {
      deps: string[];
      version?: string;
      /** 声明面版本;高于编辑器支持的版本(`helix.api_version`)⇒ `helix.plugin` 抛错 */
      schema_version?: number;
      /**
       * 要求的最低编辑器版本(如 `"25.7"`)。
       * 声明后会与**真实编辑器版本**比较:高于当前版本 ⇒ **状态栏警告并继续加载**
       * (不拒载 —— 与 `schema_version` 的区别:版本不匹配只说明插件可能用到本编辑器
       * 没有的 API,代码本身仍可能正常;而 `schema_version` 更高 = 字段语义都可能变)。
       * 编辑器版本未知(库/单测场景)时跳过检查。
       */
      min_editor?: string;
      /**
       * 能力清单;不写 = legacy 放行(存量插件零影响)。
       * 写了之后,未列出的能力**首次使用时会被询问**(失败一次 + 记入待授权,
       * 用 `:js-permission allow <plugin> <cap>` 授权)。内置插件永不询问。
       */
      permissions?: {
        /** `helix.run` / `helix.run_async` / `helix.spawn` */
        process?: boolean;
        /** `helix.read_file` / `helix.read_file_async` / `helix.read_dir` /
         *  `helix.stat_async` / `helix.glob_async` / `helix.read_tree` / `helix.watch` /
         *  `helix.copy_plugin_file` */
        fs_read?: boolean;
        /** `helix.write_file` / `helix.write_file_async` / `helix.write_plugin_file` /
         *  `helix.copy_plugin_file` / `helix.remove_plugin_file` */
        fs_write?: boolean;
      };
      /** 贡献点(命令/事件/配置名;只记录,供 `:js-permission list` 展示) */
      contributes?: string[];
      /**
       * 卸载钩子:`:plugin-unload <name>` 与 `:plugin-reload` **回收前**跑一次。
       * 用来收自己起的 pty/watcher/定时器(内核不做猜测性清理)。
       * **不能阻止卸载**,抛错只记进状态栏;JS 全局变量在同 Realm 里回收不了。
       */
      onUnload?: () => void;
    },
  ): void;
}

/**
 * `helix.setup({...})` 的启动期声明式配置。
 *
 * 只接受 JSON 可序列化数据；bootstrap 只识别顶层字面量 `helix.setup(...)`。
 * 运行期插件加载/命令注册不放在这里，写 `init.js` 顶层。
 */
interface HelixSetup {
  /** 与 `[editor]` 相同的编辑器配置（kebab-case 键）。 */
  editor?: HelixEditorConfig;
  /** 静态键位表；`:command` 形式或内置命令名。 */
  keys?: Partial<
    Record<"normal" | "insert" | "select" | "debug", Record<string, string>>
  >;
  /** 主题名，或按终端明暗自动选择。 */
  theme?:
    | string
    | {
        light: string;
        dark: string;
        fallback?: string;
      };
  /** 图标主题与字体降级策略。 */
  icons?: {
    theme?: string;
    glyph_set?: "nerd" | "ascii" | "none";
  };
  /** 各插件的配置值；键由插件自己的 `define_config` 声明。 */
  plugins?: Record<string, Record<string, unknown>>;
  /** 日志文件上限；目前只有 `max_size`（字节）。 */
  logging?: {
    max_size?: number;
  };
  /** 语言定义（对应 `languages.toml` 的 `[[language]]`）。 */
  languages?: Record<string, Record<string, unknown>>;
  /** LSP server 定义（对应 `[language-server]`）。 */
  "language-servers"?: Record<string, Record<string, unknown>>;
  /** tree-sitter grammar 定义（对应 `[[grammar]]`）。 */
  grammars?: Record<string, Record<string, unknown>>;
  /** grammar 选择器：`only` 与 `except` 二选一。 */
  "use-grammars"?:
    | {
        only: string[];
      }
    | {
        except: string[];
      };
}

/** 一条统一设置记录（`editor.*` 或 `plugins.<scope>.<key>`）。 */
interface SettingInfo {
  /** 规范路径：`editor.scrolloff` 或 `plugins.statusline.zones`。 */
  path: string;
  /** 设置族：编辑器选项或插件配置。 */
  kind: "editor" | "plugin";
  /** `editor` 或插件名。 */
  scope: string;
  /** 设置在该 scope 内的键名（嵌套编辑器路径用点连接）。 */
  key: string;
  /** 当前生效值（含 setup 与运行期覆盖）。 */
  value: unknown;
  /** 来源：editor 为 `"defaults" | "config.toml" | "init.js setup" | "runtime"`；plugin 为 `"default" | "setup" | "runtime"`。 */
  source: string;
  /** schema 是否把该设置标为启动期需求（`startup`）。 */
  startup: boolean;
  /** 类型、默认值及插件声明的 options/items/doc/startup。 */
  schema: {
    type?: string;
    default?: unknown;
    options?: unknown[];
    items?: string;
    doc?: string;
    startup?: boolean;
    [key: string]: unknown;
  };
}

interface Helix {
  /**
   * 边界协议的线格式版本(B-1/B-2 同一份)。
   * 改字段/改语义 ⇒ 递增;插件可据此分支(`if (helix.api_version >= 2) …`)。
   */
  api_version: number;
  /**
   * 当前插件**现在**能做什么(能力清单的查询面)。
   *
   * 语义 = "不问就放行吗":没声明 `permissions` / 内置插件 ⇒ 全 `true`(legacy 放行);
   * 声明了则看声明或已记住的决定(未决定 ⇒ `false`,因为那次调用会被问一次)。
   * 用途:插件据此**降级**(例如没有 `process` 就不去调 git,而不是先失败一次)。
   */
  permissions(): {
    process: boolean;
    fs_read: boolean;
    fs_write: boolean;
    /** 执行原生命令 / advice / override native 命令 */
    editor: boolean;
  };
  /**
   * 启动期声明式配置（编辑器创建前应用）。
   *
   * 只能放在 `init.js` 顶层、且必须是字面量调用；运行期是兼容 no-op。
   * 首帧后需要执行的逻辑直接写 `init.js` 顶层，或放进 `helix.load(...)` 的插件。
   */
  setup(value: HelixSetup): void;
  // ── 命令 / 消息 / 键位 / 加载 ──
  /** 状态栏一行（**单槽**：下一条消息会把它盖掉 ⇒ 想事后能查就用 `log()`）。 */
  echo(text: string): void;
  /**
   * 插件日志（`~/.cache/helix/helix.log` + 内存环缓冲，`:js-log` 查看最近 500 条）。
   *
   * - `log(msg)` —— 级别默认 `info`
   * - `log(level, msg)` —— `level`: `"error" | "warn" | "info" | "debug"`（认不出按 `info`，
   *   **不静默丢**）
   * - 条目自动带上当前插件名（`[filetree] …`），无需自己拼前缀
   *
   * 为什么需要它：插件失败只走状态栏（单槽、下一条就盖），事后无从查起；这里写盘 + 环形缓冲。
   * 注意：运行期日志只写不读（没有 `read` 面），查看用 `:js-log`。
   */
  log(level: "error" | "warn" | "info" | "debug", msg: string): void;
  log(msg: string): void;
  register_command(name: string, fn: (ctx: CommandContext) => void, doc?: string): void;
  /** 优先执行 JS 注册命令；未命中时回退到 native 队列（static `dap_next` 或
   *  typed `keys` / `quit`，也接受 `"debug-eval 1+1"` 这样的参数串）。
   *  核心命令需要 Editor/Jobs，因此是**入队、命令边界执行**。 */
  run_command(name: string, ctx?: CommandContext): boolean;
  map(
    mode: Mode,
    key: string,
    commandOrFn: string | (() => void),
    options?: {
      doc?: string;
      unbind?: boolean;
      /** 只在该语言（`doc.language_name()`，如 "rust"）的 buffer 生效 */
      filetype?: string;
      /** 只在该 buffer 生效：绝对路径或数字 doc id */
      buffer?: string | number;
    },
  ): void;
  /** 加载插件/脚本，返回 `helix.export` 的值（缓存）。
   *  若目标 manifest 只声明 `onCommand:`（阶段 1 懒加载），本次只注册命令桩，
   *  不 eval，返回 `undefined`；首次执行对应命令时才真正加载。 */
  /** 缓存加载，返回 `helix.export` 的值。
   *  - 裸名：按插件名解析（`<name>/plugin.js`）
   *  - `./lib/x.js` / `../x.js`：按**当前脚本目录**解析（插件私有模块） */
  load(name: string): unknown;
  export(obj: Record<string, unknown>): void;
  lazy(name: string, ...commands: string[]): void;
  // ── 事件订阅(B-1:每个事件的手势与 payload 都**逐字声明**)──
  //
  // 形状来自实现(`helix-js/src/commands.rs` 的 emit 点),不是凭印象写的:
  // **位置参数**是历史形状(向后兼容、不再扩展),**最后一个参数**恒为具名 payload
  // (`{ api_version, type, … }`,见 `EventPayload`)。位置参数省略尾参在 TS 里合法
  // ⇒ 写 `() => {}` / `(doc) => {}` 的老插件依旧通过类型检查。
  /**
   * `startup`:初始文件处理之后(启动完成)。
   * `doc` 是**启动后的当前 buffer**:`doc.path` 为空 = 启动时没打开文件
   * (内建 dashboard 就靠这一条决定"要不要自动显示启动屏")。
   */
  on(event: "startup", fn: (doc: Doc, payload: EventStartup) => void): void;
  /** `layout-change` 的形状恒定:`kind` 缺省时是 **null**(不是"没有第一参"),`doc` 恒在第二参;第三参是具名 payload。 */
  on(event: "layout-change", fn: (kind: string | null, doc: Doc, payload: EventLayoutChange) => void): void;
  /** `workspace-change`: user/debug 工作区切换（dapui 据此应用/暂停调试布局）。 */
  on(event: "workspace-change", fn: (payload: { active: "user" | "debug"; debug_exists: boolean }) => void): void;
  /** `save`:文档已保存(`:w`) */
  on(event: "save", fn: (doc: Doc, payload: EventDoc) => void): void;
  /** `mode-change`:`mode` = normal | insert | select */
  on(event: "mode-change", fn: (mode: string, doc: Doc, payload: EventModeChange) => void): void;
  /**
   * `cwd-change`:工作目录真的变了(`:cd` / `:lcd` / `:pop-directory`)。
   * 发在**chdir 之后** ⇒ 处理器里 `helix.cwd()` 已经是新值。
   * 想跟随的用户态(文件树根、grep 基目录…)在这里重取,别在加载时缓存一次。
   */
  on(event: "cwd-change", fn: (doc: Doc, payload: EventCwdChange) => void): void;
  /** `buffer-open`:新 buffer 打开 */
  on(event: "buffer-open", fn: (doc: Doc, payload: EventDoc) => void): void;
  /** `buffer-close`:buffer 关闭 */
  on(event: "buffer-close", fn: (doc: Doc, payload: EventDoc) => void): void;
  /** `doc-change`:防抖窗口内合并的变更范围在 `doc.changes` / `payload.changes` */
  on(event: "doc-change", fn: (doc: Doc, payload: EventDocChange) => void): void;
  /** `theme-change`:主题切换 */
  on(event: "theme-change", fn: (doc: Doc, payload: EventDoc) => void): void;
  /** `lsp-diagnostics`:诊断更新;`diags` 是原样透传的 JSON 数组 */
  on(event: "lsp-diagnostics", fn: (docId: number, diags: unknown[], payload: EventLspDiagnostics) => void): void;
  /** DAP 会话事件：`kind` 为 `"created"` / `"removed"`。 */
  on(event: "dap-session", fn: (payload: { id: number; kind: "created" | "removed"; name?: string; state?: string }) => void): void;
  /** 命中停止（**栈帧已拉完**之后才发，收到即可 `stack_frames()`）。 */
  on(event: "dap-stopped", fn: (payload: { id: number; reason?: string; thread_id?: number | null; text?: string | null; all_threads_stopped?: boolean | null }) => void): void;
  on(event: "dap-continued", fn: (payload: { id: number; thread_id?: number | null }) => void): void;
  on(event: "dap-exited", fn: (payload: { id: number; exit_code?: number | null }) => void): void;
  on(event: "dap-terminated", fn: (payload: { id: number; restart?: unknown }) => void): void;
  on(event: "dap-output", fn: (payload: { id: number; category?: string | null; output: string }) => void): void;
  on(event: "dap-thread", fn: (payload: { id: number; reason: string; thread_id: number }) => void): void;
  on(event: "dap-breakpoint", fn: (payload: { id: number; path: string; line: number; verified: boolean; message?: string | null; removed?: boolean }) => void): void;
  on(event: "dap-breakpoints", fn: (payload: Record<string, never>) => void): void;
  on(event: "dap-progress", fn: (payload: { id: number; kind: "start" | "update" | "end"; text?: string | null; percentage?: number | null }) => void): void;
  on(event: "dap-invalidated", fn: (payload: { id: number; areas: string[]; thread_id?: number | null; stack_frame_id?: number | null }) => void): void;
  on(event: "dap-process", fn: (payload: { id: number; name: string; system_process_id?: number | null; is_local_process?: boolean | null; start_method?: string | null }) => void): void;
  on(event: "dap-module", fn: (payload: { id: number; reason: "new" | "changed" | "removed"; module: Record<string, unknown> }) => void): void;
  on(event: "dap-loaded-source", fn: (payload: { id: number; reason: "new" | "changed" | "removed"; source: { name?: string | null; path?: string | null; sourceReference?: number | null } }) => void): void;
  /** adapter 要求开终端跑 debuggee；dapui 据此打开 Terminal 页并回复。 */
  on(event: "dap-run-in-terminal", fn: (payload: { id: number; seq: number; cwd: string; args: string[]; env?: Record<string, string | null> | null; title?: string | null; kind?: string | null; args_can_be_interpreted_by_shell?: boolean | null }) => void): void;
  /** `cursor-move`:光标移动 */
  on(event: "cursor-move", fn: (docId: number, ev: { row: number; col: number; mode: string }, payload: EventCursorMove) => void): void;
  /** `selection-change`:选区数量/主选区 */
  on(event: "selection-change", fn: (docId: number, ev: { count: number; primary: EvPos }, payload: EventSelectionChange) => void): void;
  /** `term-open`:终端面板打开(`id` = pty id) */
  on(event: "term-open", fn: (id: number, cmd: string, payload: EventTermOpen) => void): void;
  /** `term-activity`:嵌入面板但当前隐藏的终端有输出（view_id）；dapui 据此切回。 */
  on(event: "term-activity", fn: (viewId: number) => void): void;
  /** `term-mode-change`:终端显示模式 */
  on(event: "term-mode-change", fn: (id: number, mode: string, payload: EventTermModeChange) => void): void;
  /** `term-exit`:终端进程退出 */
  on(event: "term-exit", fn: (id: number, code: number, payload: EventTermExit) => void): void;
  /** `term-close`:终端关闭请求;返回 **false** 阻止关闭 */
  on(event: "term-close", fn: (id: number, reason: string, payload: EventTermClose) => boolean | void): void;
  /** `term-resize`:终端尺寸变更 */
  on(event: "term-resize", fn: (id: number, rows: number, cols: number, payload: EventTermResize) => void): void;
  /** `term-title`:终端标题(OSC) */
  on(event: "term-title", fn: (id: number, title: string, payload: EventTermTitle) => void): void;
  /** `term-key`:终端按键;返回 `TermKeyResult` 决定这次按键怎么处理 */
  on(event: "term-key", fn: (id: number, key: PluginKey, payload: EventTermKey) => TermKeyResult): void;
  /** `pane-mode-change`:平级 pane 模式切换 */
  on(event: "pane-mode-change", fn: (mode: string, payload: EventPaneModeChange) => void): void;
  /** 内容打开/销毁/焦点变化；payload 带 content_id/kind/pane_id/title。 */
  on(event: "content-open", fn: (doc: Doc, payload: EventContent) => void): void;
  on(event: "content-close", fn: (doc: Doc, payload: EventContent) => void): void;
  on(event: "content-focus", fn: (doc: Doc, payload: EventContent) => void): void;
  on(event: "content-blur", fn: (doc: Doc, payload: EventContent) => void): void;
  on(event: "pane-content-change", fn: (doc: Doc, payload: EventContent) => void): void;
  /** `component-event`:组件节点上的鼠标/点击;返回 **true** 消费该事件 */
  on(event: "component-event", fn: (id: number, ev: { kind: string; x: number; y: number }, payload: EventComponentEvent) => boolean | void): void;
  /** 兜底:事件名 / 参数类型未知时(上面每个具体事件都有**更精确的**重载) */
  on(event: EventName, fn: (...args: any[]) => void): void;

  // ── 文档编辑与选区 ──
  begin_edit(): void;
  end_edit(): void;
  by_path(path: string): Doc | null; // 只查已打开 buffer
  set_cursor(row: number, col: number): void;
  set_selection(
    ar: number, ac: number, hr: number, hc: number,
  ): void;
  set_selection(
    ranges: { anchor: Pos; head: Pos }[],
  ): void;
  /** 行内装饰:只传 path 清除该 buffer 全部装饰 */
  set_virtual_text(path: string, row?: number, col?: number, text?: string, style?: string | null): void;
  /** 区域高亮:半开区间 [start, end);style 可省略 */
  set_highlight(path: string, sr: number, sc: number, er: number, ec: number, style?: string | null): void;

  // ── 进程与异步 fs ──
  /**
   * 同步执行，返回 stdout（阻塞主线程，只用于短命令）。
   *
   * - `string[]`：**argv，不经 shell** —— 参数不拆词、不转义，`argv[0]` 走 `PATH`。
   *   **跨平台插件只用这种。**
   * - `string`：过平台 shell（Unix `sh -c` / Windows `cmd /C`）。**语法随平台变**
   *   （`$VAR` vs `%VAR%`、引号/管道/重定向全不同）⇒ 只在确实需要 shell 语法且单平台时用。
   */
  run(cmd: string | string[]): string;
  /** 同 `run`（`string | string[]`），但在 worker 线程执行、不阻塞。失败 reject `Error`。 */
  run_async(cmd: string | string[]): Promise<string>;
  spawn(opts: SpawnOptions): number; // 返回 id
  /** 同步列目录（不递归、按名排序）。**传文件 → `[]`**（没有子项）；路径非法才 throw */
  read_dir(path: string): DirEntry[];
  /** 同步读整个文件(UTF-8);读不到 **throw**(不返回 null)。同族异步:`read_file_async` */
  read_file(path: string): string;
  /** 同步写文件(父目录按需创建);失败 **throw** */
  write_file(path: string, text: string): void;
  read_file_async(path: string): Promise<string>; // UTF-8 lossy
  write_file_async(path: string, content: string): Promise<void>;
  stat_async(path: string): Promise<Stat>;
  glob_async(pattern: string): Promise<string[]>;
  read_tree(path: string, opts?: { depth?: number }): Promise<DirEntry[]>; // 递归+排序
  /**
   * 递归建目录（等价 `mkdir -p`；已存在不算错）。失败 reject `Error`。
   *
   * 为什么要有它：建目录此前只能起 shell（`mkdir -p` 是 **POSIX** 写法，Windows 上没有）——
   * 碰文件系统的动作应当由核心给，与 `write_file_async` 同级。
   */
  mkdir_async(path: string): Promise<void>;

  // ── 路径工具 ──
  /*
   * 插件**不要**自己拼路径：`dir + "/" + name` 在 Windows 上得到 `C:\a/b`，
   * `split("/")` 这种路径数学更是直接错（`C:\Users\x` 在 Windows 上只有一个分量）。
   */
  /** 用**平台分隔符**拼接。语义同 `PathBuf::push`：后一段是绝对路径时**替换**前一段 */
  path_join(...parts: string[]): string;
  /** 上一级目录；到根返回 `null` */
  path_parent(path: string): string | null;
  /** 最后一段（带扩展名）；`/`、`C:\` 这类根返回 `null` */
  path_name(path: string): string | null;

  // ── 弹窗 / 组件 / 面板 ──
  open_popup(opts: PopupOptions): number; // 返回 id;重复打开替换前一个
  /**
   * 弹层是否仍在 JS 注册表里(`false` = 已被关闭/reload 清掉)。
   *
   * 用来给"自己记的 popup id"做自愈:层可能被 `onKey` 返回的 "close"、
   * `helix.close_popup(id)`、reload 或别的插件移除,本地句柄会失效。
   */
  popup_exists(id: number): boolean;

  /**
   * 主动关闭一个弹层:触发该层的 `onClose`,并从合成器移除(可能不在栈顶)。
   * 与 onKey 返回 `"close"` 完全等价。id 不存在时静默(幂等)。
   */
  close_popup(id: number): void;
  // 关面板用 `close_panel(id)` / `pane.close(id)`（弹窗与面板是两套层）。
  open_panel(opts: PanelOptions): number;
  close_panel(id: number): void;
  move_panel(id: number, side: PanelSide): void;
  open_file(path: string, opts?: { row?: number; col?: number }): void;
  el(type: string, arg: unknown, opts?: Record<string, unknown>): ElNode;
  set_input_value(popup_id: number, node_id: string, value: string): void;
  get_component_state(id: number): unknown;
  /**
   * 注册组件渲染回调。
   *
   * **脏渲染**:返回**显式 `null`** 表示"自上次以来无变化" —— 宿主复用上次内容、不再解析
   * (何时脏由你决定,故不会陈旧);首次调用必须真的给出内容。`undefined`(忘了 return)仍是错误。
   *
   * **`opts.pure: true`** 声明"渲染**只依赖宿主传入的输入**"(focus + ctx 尺寸 + 调用前宿主喂的
   * 快照),不含主题/缓冲区/配置/时间等外部状态 —— 只有这样声明过,宿主才允许按输入签名缓存并
   * **跳过整次 JS 调用**(每帧渲染的组件如 picker 受益最大)。声明错(实际读了外部状态)会导致
   * UI 不更新;不声明就永远是安全的逐帧真渲染。
   */
  set_component_render(
    id: number,
    fn: (ctx: unknown) => (string | StyledText)[] | null,
    opts?: { pure?: boolean },
  ): void;

  /**
   * 注册**整块内置 picker** 的渲染器（null = 清空并回退 Rust 原生渲染）。
   *
   * 核心仍负责匹配/分页/预览/模态键；插件只画外观。回调返回 `helix.draw.done()`
   * 或行数组；抛错/返回空时核心自动回退。
   */
  set_picker_render(
    fn: ((ctx: PickerRenderCtx) => (string | StyledText)[] | DrawSentinel) | null,
  ): void;

  /**
   * 注册**整块 `:` 命令行**渲染器（null = 清空并回退原生 Prompt）。
   *
   * 核心保留输入/补全/历史/doc/按键；插件只画外观。只对命令模式启用。
   */
  set_prompt_render(
    fn: ((ctx: PromptRenderCtx) => (string | StyledText)[] | DrawSentinel) | null,
  ): void;

  // ── 界面定制 ──
  /**
   * 状态栏钩子。返回 `null` = 隐藏；返回 `string` = 单行纯文本；
   * 返回 `StatuslinePart[]` = 富文本（每段各自带主题色/分区）。
   * 段间自动插 1 空格 gap（首段前不插）。
   */
  set_statusline(
    fn: ((ctx: StatuslineCtx) => string | StatuslinePart[] | null) | null,
    opts?: StatuslineOptions,
  ): void;
  /**
   * 注册一个**外部状态栏段**（给自己之外的渲染方用）：段名 → 渲染函数。
   *
   * 为什么需要：`statusline` 插件的段是**闭集**（它自己的 `SEGMENTS` 表），而 `set_statusline`
   * 的追加模式会被 `replace: true` 短路 ⇒ 别的插件无法往状态栏加段。注册后把段名写进
   * `[plugins.statusline] left/center/right` 列表即可显示。
   *
   * - `name` 必须匹配 `[A-Za-z0-9_.:-]{1,64}`（否则抛 TypeError）；
   * - 传 `null` = 注销；同名重复注册 = 后者覆盖；
   * - **内置段名优先**：与 statusline 内置段同名时，内置实现生效（核心不做命名空间隔离）；
   * - 段函数在**每帧**渲染路径上跑，属主按注册方绑定，`:plugin-unload` 时自动移除。
   */
  register_statusline_segment(
    name: string,
    fn: ((ctx: StatuslineCtx) => string | StatuslinePart[] | null) | null,
  ): void;
  /**
   * 由**渲染方**（`statusline` 插件）调用外部段；`ctx` 原样转交给段函数。
   *
   * 错语义刻意不同：**名字未注册 ⇒ 抛错**（渲染方据此显示 `!段名`，让拼错可见）；
   * **段函数抛错 ⇒ 返回 `null`**（状态栏每帧渲染，单个插件的 bug 不能把整条拖没）。
   */
  statusline_segment(name: string, ctx: StatuslineCtx): string | StatuslinePart[] | null;
  set_buffer_icon(fn: (path: string) => string | null): void;
  set_completion_icon(fn: (kindNum: number) => string): void;
  set_completion_render(fn: (ctx: CompletionCtx) => (string | StyledText)[] | ElNode): void;
  set_diagnostic_icons(icons: { error?: string; warning?: string; info?: string; hint?: string }): void;
  /**
   * 键位前缀提示（which-key）。
   *
   * 回调返回：
   * - `string` → 多行文本，默认位置；
   * - `{ text, position? }` → 指定位置（`bottom-right|bottom-left|top-right|top-left|center`）；
   * - **`{ hide: true }` → 一个格子都不画**（提示放在状态栏/面板页脚时用；核心不会拿内置
   *   Info 兜底）；
   * - `null` → 退回核心内置 Info（英文 doc）。
   */
  /**
   * 切换**强制只读**（编辑闸门：`Document::apply` / `:write` 都检查它；与文件权限位的
   * `readonly` 无关）。
   *
   * - `on = true` 后：`i/a/d/粘贴`、插件 `doc.insert/replace/delete`、LSP code action、
   *   `:w` **全部**被拒（命令层会给出 "Buffer is read-only" 提示）；
   * - `all = true` 时作用于所有打开的 buffer，否则只作用当前 buffer；
   * - 状态栏会显示 `[readonly]`；解除用 `set_readonly(false, …)` 或 `:read-only`。
   */
  set_readonly(on: boolean, all?: boolean): void;

  /**
   * 写寄存器（默认未命名寄存器 `"`，同时写系统剪贴板 `+`）。
   *
   * 插件拿不到剪贴板，所以"复制这个变量的值"这类操作必须走它；
   * 之后用户在编辑器里按 `p` 就能粘贴。
   */
  set_register(text: string, register?: string): void;

  /**
   * 当前**输入层**徽标串（栈序，如 `"DEBUG│PANE"`；空串 = 没有层）。
   *
   * 层由引擎的 `input_router` 统一算出（调试暂停 → 平级模式 → 编辑模式），
   * 插件拿它做状态栏/提示的"我现在在哪个层"显示，避免各自猜。
   */
  input_badges(): string;
  /**
   * 按键频率统计（`{"space g b": 12, "j": 30}`）：**成功命中的键序列 → 次数**。
   *
   * which-key 用它给候选排序（截断时先丢不常用的）。数据由引擎在按键命中时累加，
   * 每次增量 25 次落盘到 `~/.cache/helix/keys-frecency.json`；没有数据时返回 `{}`。
   */
  key_frecency(): Record<string, number>;
  set_keymap_hint(
    fn:
      | ((
          ctx: KeymapHintCtx,
        ) => string | { text: string; position?: string } | { hide: true } | null)
      | null,
  ): void;

  // ── 终端 ──
  open_terminal(opts: TerminalOptions): number; // 返回 view_id
  term_write(id: number, text: string): void;
  term_feed(id: number, text: string): void;
  /** 显示/隐藏终端；嵌入面板时只切换可见性，不杀 pty。 */
  term_show(id: number, visible: boolean): void;
  term_kill(id: number): void;
  term_list(): TermInfo[];
  term_close(view_id: number): void;
  term_resize(id: number, rows: number, cols: number): void; // Unix
  term_clear(id: number): void;
  term_save(id: number, path?: string): void;
  term_state(id: number, action: string, arg?: unknown): unknown;
  set_terminal_mode(view_id: number, mode: TerminalMode): void;
  resize_term(id: number, size: number): void;

  // ── 布局(扁平名只剩没有新对应物的这三个)──
  split(dir: SplitDir, leaf: SplitLeafOptions): number; // 返回 leaf_id
  buffer_open(path: string, opts?: unknown): number;
  layout_resize(dir: SplitDir, amount: number, id?: number): void;
  layout_swap(a: number, b: number): void;
  /** 视口尺寸 `[width, height]` ✓ —— 由核心在 `Compositor::new`/`resize` 推送 ✓
   *  **真机实测可用** ✓(`vw=120` ✓);测试夹具里为 `[0,0]`(无真实终端 ✓) */
  viewport(): [number, number];
  /** 只读会话修订号与各类快照已发布修订号（按需拉取判断用；不触发序列化）。 */
  revision(): {
    session: number;
    buffers: number;
    windows: number;
    folds: number;
    layout_folds: number;
    diagnostics: number;
    panes: number;
  };
  /** ⚠️ 实测:**不是** `helix.current_buffer` ✗(探针:`typeof helix.current_buffer === "undefined"` ✓) */
  buffer: {
    /** 已打开文档快照(核心每帧推来);**一帧都没渲染过时为 null** */
    list(): BufferInfo[] | null;
    /** 当前文档的 **id**(不是对象!);拿不到快照时为 null。要详情请用 `list()` 里同 id 那项 */
    current(): number | null;
    /** 把当前视图切到该文档 */
    focus(id: number): void;
    /** bufferline 重排:把文档 `id` 移到第 `to` 位(0-based,越界 clamp 到末尾)。
     *  与 `:buffer-move-left/right` 是**同一份顺序**(`Editor.documents` 的容器序) ——
     *  下一帧的 `buffer.list()`、bufferline 渲染、`:buffer-next` 自动一致。
     *  只动顺序,不动文档内容与焦点;未知 id ⇒ 状态栏报错。 */
    move(id: number, to: number): void;
    /** 按数字 id 取稳定引用；不存在/已关闭时 null。 */
    ref(id: number): HelixObjectRef | null;
    /** 当前 buffer 的稳定引用；没有当前文档时 null。 */
    current_ref(): HelixObjectRef | null;
    /** 等价于 `objects.describe`，但要求 kind 为 buffer；过期引用会 throw。 */
    describe(
      ref: HelixObjectRef,
    ): HelixObjectRef & Record<string, unknown> & { alive: true };
    /** 把选区写到第一个显示该 buffer 的 window；没有显示时 throw。
     *  行/列均 0-based，列按字符计；支持单对象或数组（多选区）。 */
    set_selection(ref: HelixObjectRef, selection: BufferSelection | BufferSelection[]): void;
    /** 异步保存当前文本（Editor::save 队列）。
     *  ⚠️ 不跑 `:w` 的 trim/auto-format/code-actions/save hook；需要完整 `:w` 语义请用命令。 */
    save(ref: HelixObjectRef): void;
    /** 切换强制只读（编辑闸门，不是文件权限位）。 */
    set_readonly(ref: HelixObjectRef, on: boolean): void;
    /** 异步读取文本快照；默认整篇。范围是 0-based 行列，列按字符计，
     *  行/列越界或 start > end 时 Promise reject。 */
    text(ref: HelixObjectRef, range?: BufferTextRange): Promise<string>;
  };

  /** 窗口（`View`）对象。窗口是编辑视口，pane 是布局槽，二者不是 1:1。 */
  window: {
    /** 全部窗口引用；未缓存过快照时为空数组 */
    list(): HelixObjectRef[];
    /** 当前焦点窗口；没有窗口时 null */
    current(): HelixObjectRef | null;
    /** 按 id 取引用；不存在/已关闭时 null（`ref` 的别名） */
    get(id: number): HelixObjectRef | null;
    /** 按数字 id 取引用；不存在/已关闭时 null */
    ref(id: number): HelixObjectRef | null;
    /** 等价于 `objects.describe`，但要求 kind 为 window；过期引用会 throw。 */
    describe(
      ref: HelixObjectRef,
    ): WindowInfo & HelixObjectRef & { alive: true };
    /** 聚焦该窗口（走 ObjectOp，主线程应用） */
    focus(ref: HelixObjectRef): void;
    /** 把该窗口切到指定 buffer（buffer 引用或数字 id） */
    set_buffer(ref: HelixObjectRef, buffer: HelixObjectRef | number): void;
    /** 该窗口当前主选区；没有文档时 null */
    selection(ref: HelixObjectRef): WindowSelection | null;
    /** 按 ViewId 精确写该窗口的选区；行/列均 0-based，列按字符计。 */
    set_selection(
      ref: HelixObjectRef,
      selection: BufferSelection | BufferSelection[],
    ): void;
  };

  /** 命令注册表。
   *
   *  native 命令（static/typed）由 Rust 在启动时注入；
   *  JS 命令通过 `define` 注册、`override` 替换。
   *  `run` 现在也接受 native 命令：**入队**，在命令边界执行（不等待完成）。
   */
  command: {
    /** native + JS 命令；隐藏的 `__mapped_*` 不列出 */
    list(): CommandInfo[];
    /** 按 canonical name 或 native alias 查找；不存在时 null */
    get(name: string): CommandInfo | null;
    /** 注册新的 JS 命令；name 与 native/已有 JS 命令冲突时 throw */
    define(name: string, fn: (ctx: CommandContext) => void, doc?: string): CommandInfo;
    /** 替换已有 JS 命令的实现；native 命令请用 `override_native` */
    override(name: string, fn: (ctx: CommandContext) => void, doc?: string): CommandInfo;
    /**
     * 执行命令（native 或 JS）。
     * - JS 命令：同步执行；
     * - native 命令：**入队**，返回 `{queued:true,...}`，在下一个命令边界执行。
     * - `options.args` / `options.kind` / `options.raw`（跳过 advice）。
     */
    run(
      name: string,
      ctxOrOptions?:
        | CommandContext
        | { args?: string | string[]; kind?: "auto" | "static" | "typed"; raw?: boolean },
    ): void | { queued: true; name: string; kind: string };
    /**
     * 给 native/JS 命令加 before/after（Emacs advice 的对应物）。
     * 返回 id，用于 `unadvise`；多个 before 按注册顺序，after 逆序。
     */
    advise(
      name: string,
      handlers: { before?: (ctx: CommandContext) => void; after?: (ctx: CommandContext, info: { ok: boolean }) => void },
    ): number;
    /** 删除一条 advice / override；返回是否真的删了。 */
    unadvise(name: string, id: number): boolean;
    /**
     * 覆盖 native 命令。`fn` 收到 `(ctx, runOriginal)`；调用 `runOriginal()` 会把
     * 原命令以 raw 入队（下一个命令边界执行，不再触发 advice）。
     * 每个命令只允许一个 override。
     */
    override_native(
      name: string,
      fn: (ctx: CommandContext, runOriginal: () => void) => void,
    ): number;
    /** 当前 advice / override 清单。 */
    advice_list(): { command: string; phase: "before" | "after" | "override"; owner: string | null }[];
  };
  /** 执行 native 命令的语法糖（等价于 `command.run(name, { args })`）。 */
  cmd(
    name: string,
    argsOrOptions?: string | string[] | { args?: string | string[]; kind?: "auto" | "static" | "typed"; raw?: boolean },
  ): { queued: true; name: string; kind: string };
  /** 执行 static（keymap）命令的语法糖：`helix.key("move_char_left")`。 */
  key(name: string): { queued: true; name: string; kind: string };
  /** 读 `editor.*` 运行时配置（未知路径 → null）。 */
  /** 读取 `editor.*` 选项；传 `{ withSource: true }` 时返回 `{ value, source }`（`defaults`/`config.toml`/`init.js setup`/`runtime`）。 */
  get_option(path: string, options?: { withSource?: boolean }): unknown;
  /** 写 `editor.*` 运行时配置（入队，下一帧生效；未知路径 throw）。 */
  set_option(path: string, value: unknown): void;

  /** 内容提供者（Phase B）。
   *
   *  核心不硬编码 terminal/filetree 键位：插件注册 provider 并声明可选
   *  `default_key`。provider 未加载 => 该键/菜单项不存在。 */
  content: {
    /** 注册 provider；id/default_key 冲突或占用核心 Pane 键会 throw */
    register_provider(options: {
      id: string;
      title: string;
      kind?: ContentProviderKind;
      default_key?: string;
      command: string;
    }): ContentProviderInfo;
    /** 注销自己注册的 provider；成功返回 true */
    unregister_provider(id: string): boolean;
    /** 当前已注册的 provider */
    providers(): ContentProviderInfo[];
    /** 内容实例；默认排除 buffer/editor（传 `{includeBuffers:true}` 可包含） */
    list(options?: { includeBuffers?: boolean }): ContentInfo[];
    /** 内容若绑定文本视图，返回对应 buffer 的统一引用；terminal/panel 为 null */
    buffer(ref: ContentRef): HelixObjectRef | null;
    /** 按 id 取内容；不存在时 null */
    get(ref: ContentRef): ContentInfo | null;
    /** 按 id 取内容；不存在/已销毁时 throw */
    describe(ref: ContentRef): ContentInfo & { alive: true };
    /** 销毁内容；buffer/editor 会 throw（关闭 buffer 请用 :bc） */
    close(ref: ContentRef): boolean;
  };

  /** JS 层变量（Phase 5）。
   *
   *  只存在宿主侧，不映射 Rust `Config`；值必须是 JSON 值。
   *  不传 ref 是 global；传 buffer/window/pane/content ref 则挂在该对象上。
   *  对象关闭后按需清理，插件卸载时按 owner 回收。 */
  var: {
    /** 读取变量；不存在时返回 undefined */
    get(name: string, ref?: HelixObjectRef): unknown;
    /** 写入并返回变量引用 `{kind:"var", id, gen}` */
    set(name: string, value: unknown, ref?: HelixObjectRef): HelixObjectRef;
    /** 删除；返回是否真的删掉了 */
    unset(name: string, ref?: HelixObjectRef): boolean;
    /** 列出作用域内的变量；不传 ref 只列 global */
    list(ref?: HelixObjectRef): VarInfo[];
    /** 取变量引用；不存在时 null */
    ref(name: string, ref?: HelixObjectRef): HelixObjectRef | null;
  };

  /** 统一对象模型（Phase 2：身份 + buffer/window 快照 + 受控写入）。
   *
   *  返回的是 `{kind,id,gen}` 引用，不是 Rust 的 Document/View/LayoutTree。
   *  buffer 的写入走 `helix.buffer.set_selection/save/set_readonly`；
   *  window 的写入走 `helix.window.focus/set_buffer/set_selection`；
   *  command 见 `helix.command`；keymap 见 `helix.keymap`；var 见 `helix.var`。 */
  objects: {
    /** 全部对象种类（即使该种类还没有实例） */
    kinds(): HelixObjectKind[];
    /** 某类对象的存活引用；未缓存过快照时为空数组 */
    list(kind: HelixObjectKind): HelixObjectRef[];
    /** 按 id 取引用；不存在/已关闭时 null */
    get(kind: HelixObjectKind, id: number | string): HelixObjectRef | null;
    /** 当前焦点对象；buffer 取当前文档，window/pane 取 focused=true 的那个，content 暂为 null */
    current(kind: HelixObjectKind): HelixObjectRef | null;
    /** 快照字段 + `kind/id/gen/alive`；过期引用会 throw */
    describe(
      ref: HelixObjectRef,
    ): HelixObjectRef & Record<string, unknown> & { alive: true };
    /** 引用是否仍有效；过期引用返回 false，不 throw */
    alive(ref: HelixObjectRef): boolean;
    /** 关系查询（buffer/window/pane/content 通过快照字段 join；command/keymap/var 暂为空） */
    relations(ref: HelixObjectRef): HelixObjectRelations;
  };

  /** 代码折叠（行号 0-based；`end_line` **不含**，与 `z M` 看到的一致）。
   *
   *  候选来源由 `[editor] fold-method` 决定（`indent` / `manual` / `tree-sitter` / `lsp`），
   *  与键位 `z f/o/a/M/R`、命令 `:fold-*` 是**同一份实现**（`Document.folds`）。 */
  fold: {
    /** 当前文档的折叠快照；一帧都没渲染过时为 null */
    list(): { start_line: number; end_line: number; hidden_lines: number }[] | null;
    /** 展开该行的折叠 */
    open(line: number): void;
    /** 把该行所在的块折上（按 `fold-method`） */
    close(line: number): void;
    /** 有就开、没有就折 */
    toggle(line: number): void;
    /** 全部展开 */
    open_all(): void;
    /** 按 `fold-method` 折全部（= `z M`） */
    close_all(): void;
  };
  // ── 已删除的旧扁平根名(@ 2026-10 对账核实:核心**未注册**这些名字)──
  // 照旧名调用 = 运行期 undefined。迁移对照(注意两条参数顺序相反):
  //   focus(id)          → helix.pane.focus(id)
  //   zoom(id)/unzoom()  → helix.pane.zoom(id)/helix.pane.unzoom()
  //   close_leaf(id)     → helix.pane.close(id)
  //   resize_leaf(id,r)  → helix.pane.resize(id,r)
  //   layout_minimize(id, side?)  → helix.pane.minimize(id, on?)   ← 语义变了:bool 不是方向
  //   layout_focus(dir, id?)      → helix.pane.focus_dir(id, dir)  ← **参数顺序相反**
  //   layout_swap_dir(dir, id?)   → helix.pane.move(id, dir)       ← **参数顺序相反**
  //   layout_equalize(id?)        → helix.pane.equalize(id)
  //   layout_fix(dir, id?)        → helix.pane.fix(id, fixed)
  //   get_layout()       → helix.layout.get()
  //   restore_layout(x)  → helix.layout.restore(x)
  //   buffers()          → helix.buffer.list()
  //   focus_buffer(id)   → helix.buffer.focus(id)
  //   close_popup(id)    → ✗ **无对应**:核心没注册这个名,内置插件自己也在探测它
  //                        (plugins/dashboard/plugin.js:210 先 `typeof helix.close_popup`
  //                         再退到 close_panel)。面板用 close_panel(id) / pane.close(id)。

  // ── 命名空间(③ 的最终命名;与旧扁平 API 是同一批原生函数) ──
  /** pane 操作 —— 词汇对齐 zellij 插件 API(`float` / `embed`) */
  pane: {
    /** 统一 pane 清单(含浮窗;字段取自 Rust 侧推来的快照) */
    list(): {
      id: number;
      kind: string; // 类型名末段:"EditorView" / "PluginTerminal" / "PluginPanel" / …
      place: "tiled" | "float" | "minimized";
      focused: boolean;
      fixed: boolean;
      pinned: boolean;
      /** 稳定内容类别（Phase C） */
      content_id?: number | null;
      content_kind?: ContentKind | null;
      title?: string;
      /** ContentCaps 位集 */
      caps?: number;
      /** provider/owner 名；buffer/editor 为 null */
      provider?: string | null;
      z?: number; // 浮窗层序
      rect?: { x: number; y: number; w: number; h: number }; // 浮窗比例几何(0..1,定位用)
      /**
       * **绝对单元格几何**(视口坐标,与鼠标 `component-event` 的 `(x,y)` 同一坐标系)。
       * 用它能把自己面板内的全局坐标换算成"第几行":`localY = ev.y - area.y`。
       * 只在该 pane 已经被渲染过之后才有真值(刚 split 出来、还没渲染 → 全 0)。
       */
      area?: { x: number; y: number; w: number; h: number };
    }[];
    /** 平铺 → 浮窗 */
    float(id: number): void;
    /** 浮窗 → 平铺 */
    embed(id: number): void;
    /** ⚠️ 实测:顶层 `helix.close` 是 **undefined** ✗(探针 ✓)。
   *  关 buffer 请用 `helix.open_file()` 切走 / 或命令 `:buffer-close`;
   *  关**面板**用 `helix.close_panel(id)` ✓ */
  close(id: number): void;
    focus(id: number): void;
    /**
     * 按**面板实例 id**（`open_panel` 的返回值）聚焦。
     *
     * 与 `focus(id)` 的区别：那个收的是**布局叶子 id**（`pane.list()` 里的 id），插件拿不到
     * 自己面板的叶子 id；auto_open 不抢焦点之后，"我开着的面板，把焦点给我"就靠这个。
     */
    focus_panel(id: number): void;
    /**
     * 面板级全局调试键开关（dapui 用）：Output/Memory/Terminal Normal 等页面
     * 设为 true；REPL、Terminal Insert 设为 false。
     */
    set_debug_keys(id: number, enabled: boolean): void;
    focus_dir(id: number, dir: SplitDir): void;
    /** 与方向邻居交换(浮窗则搬位置) */
    move(id: number, dir: SplitDir): void;
    /**
     * **事后修形**：把一个已有 pane（或**整组**）搬到目标位置的边缘。
     *
     * 典型用法：布局已经切成 `ed1 | (ed2 / term)`，把 term 提成整宽底部条（不用重开）。
     * `id` 收叶子 id `pane.list()` 里的 id，也收**组 id**（`place:"group"` 的条目 ⇒ 整组搬）。
     *
     * - `at`：`"root"`（缺省）/`"active"` = 整窗边缘；数字 = 那个**组 id**（搬过去与该组并排）。
     * - `dir`：落在目标哪条边，`"bottom"`（缺省）/ `"top"` / `"left"` / `"right"`。
     * - `size`：**绝对单元格数**（按目标在该方向的尺寸换算成比例，clamp 0.1..0.9），缺省 10。
     *
     * 拒绝（此时什么都不会发生，语义等于 no-op）：搬 `rail`/`dock`（必须贴边全高/全宽）、
     * 搬一个**包含** rail/dock 的组、搬根组、搬进自己的子树。
     */
    move_into(
      id: number,
      opts?: { at?: "root" | "active" | number; dir?: SplitDir; size?: number },
    ): void;
    resize(id: number, ratio: number): void;
    zoom(id: number): void;
    unzoom(): void;
    minimize(id: number, on?: boolean): void;
    equalize(id: number): void;
    fix(id: number, fixed: boolean): void;
    /** 新建 pane 并**直接带内容**（统一入口；核心实现） */
    open(opts: {
      /** 方向；缺省 "right"。也接受别名 below/above */
      place?: SplitDir | "below" | "above";
      /** 透传给底层 split 的内容：`{terminal: {cmd, size}}` 或 `{panel: {...}}` */
      content?: { terminal?: { cmd: string; size?: number }; panel?: PanelOptions };
    }): void;
    // 注:`pane.split` **不存在**(核心未注册;2026-10 对账核实)。按方向分裂用顶层
    //     `helix.split(dir, {terminal|panel})`;要统一创建入口用上面 `open({place, content})`。
    /** 该 pane 的详情（与 `list()` 的单项同构） */
    info(id: number): { id: number; kind: string; place: string; focused: boolean } | null;
    /** 按布局叶子/组 id 取稳定引用；不存在时 null。 */
    ref(id: number): HelixObjectRef | null;
    /** 等价于 `objects.describe`，但要求 kind 为 pane；过期引用会 throw。 */
    describe(
      ref: HelixObjectRef,
    ): HelixObjectRef & Record<string, unknown> & { alive: true };
    /** 该 pane 当前内容；省略 id 取当前聚焦 pane。无内容时 null。 */
    content(paneId?: number): {
      content_id: number;
      content_kind: ContentKind;
      title: string;
      caps: number;
      provider: string | null;
      owner: string | null;
      hidden: false;
    } | null;
    /** 把隐藏内容挂到 pane；pane 0 / buffer / editor / 已挂其他 pane 会失败 */
    set_content(paneId: number, ref: ContentRef): boolean;
    /**
     * 在目标 pane 里用**新 View** 显示指定 buffer 的同一 `Document`
     * （Emacs 式“同 buffer 多窗口”，不是共享 ContentId）。
     *
     * - `paneId` 不能是 0 / rail / fixed pane；目标 pane 的 Editor 内容不能替换。
     * - buffer 已在目标 pane 显示时只聚焦（no-op），不会重复建 View。
     * - 旧 buffer 内容只关 View；旧持久终端/面板隐藏，其余销毁。
     * - `bufferRef` 来自 `helix.buffer.ref/current_ref`，过期引用会 throw。
     */
    set_buffer(paneId: number, bufferRef: HelixObjectRef): boolean;
    /** 提到最前（浮窗层序 / 堆叠可见位） */
    raise(id: number): void;
    /** 固定：更新时跳过（堆叠成员用） */
    pin(id: number, on?: boolean): void;
  };
  /** 进程内模糊匹配（nucleo，与核心 picker 同一套）。
   *
   *  为什么用它:5000 行的手写 JS 打分是 7.1ms/按键,进程内约 0.3ms（2026-10-21 横评）。
   *  排序规则是 nucleo 的（与下面"手写子序列打分"不完全相同）⇒ 小列表维持原来的手感,
   *  大列表才切过来（旧 picker-ui 的 `core_match_min`,默认 1000）。 */
  fuzzy: {
    /** 建**会话**:把条目交一次（之后每次查询只传 query）。
     *
     *  为什么是会话而不是 `filter(query, items)`:一次性传 5000 个字符串,
     *  搬运成本比打分本身还贵（实测 boa 11.0ms vs 会话式 2.0ms）。
     *  `items` 必须全是字符串（非字符串项报错,不静默跳过）。返回 id。 */
    session(items: string[]): number;
    /** 在会话上查询。`query` 为空 ⇒ `[]`（"不过滤"是调用方的决定）。
     *  返回按 `score` 降序的 `{index, score}`（`index` 指回 `session(items)` 的下标）;
     *  同分按下标升序（稳定、可复现）。未知 id ⇒ 抛错。 */
    run(
      id: number,
      query: string,
      opts?: { limit?: number; case?: "smart" | "insensitive" | "sensitive" },
    ): { index: number; score: number }[];
    /** 释放会话（条目集变化 / 弹窗关闭时调）。未知 id 是 no-op。 */
    drop(id: number): void;
  };
  /** **核心弹窗**：文本输入 / 确认。
   *
   * 为什么要有：手写输入弹窗（`el("input")` + 自绘框）每个插件都得写一遍，行为必然漂移 ——
   * 早先 filetree 只能追加/退格、没有粘贴与 IME（它自己在文件头注明了这条天花板），
   * dapui 另画一套。这里把外壳收进核心：渲染（圆角框 + 标题）、输入
   * （值/光标/方向键/**粘贴/IME**）、`Esc`/`Enter` 全归核心，插件只给标题与回调。
   *
   * 行为契约：`Esc` = 取消（调 `on_cancel` 并关层）；`Enter` 或点确认 = 提交；
   * 输入框**自动聚焦**，不用先按 Tab；尺寸跟视口走。 */
  dialog: {
    /** 文本输入弹窗。`on_submit(value)` 收到引擎维护的最终值。 */
    prompt(opts: {
      title: string;
      /** 初值（之后的值归引擎维护） */
      value?: string;
      /** 期望宽度（px，会被视口夹紧） */
      width?: number;
      on_submit: (value: string) => void;
      on_cancel?: () => void;
    }): number;
    /** 列表弹窗：`j/k` 移动、多选时 `Space` 勾选、`Enter` 确认、`Esc` 取消。
     *  `on_pick` 收到**选中的 value 数组**（单选时长度为 1），渲染/窗口化/键位都在核心。 */
    select(opts: {
      title: string;
      /** 字符串数组，或 `{label, value}`（`value` 缺省 = `label`） */
      items: (string | { label: string; value?: string })[];
      /** `true` = 多选（Space 勾选，Enter 确认）；缺省单选（Enter 即选中） */
      multi?: boolean;
      /** 初始选中的 value 列表（多选）；单选取第一个 */
      initial?: string[];
      /** 弹层名（缺省 `helix-dialog`）。**同名层会互相替换**：把主窗与叠在它上面的菜单
       *  放在不同层，菜单关掉后主窗还在。 */
      layer?: string;
      /** 游标是否**回绕**：末项再 `j` 回到首项、首项再 `k` 到末项。
       *  缺省 `false` = 夹住（到底就停）。两三项的小菜单开回绕更顺手。 */
      wrap?: boolean;
      /** **富行渲染**：返回一整行的文本或 `[{text, style}]`。
       *  没有它就用默认外观（`▸  [x] label`）；有它则行内容完全由你决定
       *  （图标、多列、右侧状态…），游标行会自动补 `ui.selection` 底色。 */
      render?: (item: {
        label: string;
        value: string;
        /** 当前游标是否在这一行 */
        cursor: boolean;
        /** 多选时：这一行是否被勾选 */
        picked: boolean;
      }) => string | (string | { text: string; style?: string })[];
      /** **额外按键**：列表没消费的键交给它（如菜单里的 `i` 看信息、`q` 关闭）。
       *  返回 `"close"` ⇒ 关层（不提交）；返回其它/不返回 ⇒ 层保留。 */
      on_key?: (key: string) => "close" | void;
      width?: number;
      on_pick: (values: string[]) => void;
      on_cancel?: () => void;
    }): number;
    /** **面板式弹层**：列表 + 头部一行 + 脚注一行，可选 `/` 搜索。
     *
     *  与 `select` 的区别只有"多了两行"（行渲染/游标/窗口化完全共用）：
     *  `header` 画页签行，`footer` 画随模式变化的提示/进度，`search` 打开 `/` 搜索框。
     *  `items` 传**函数** `(query) => [{label, value}]` 时，核心每次渲染按当前查询重算列表 ——
     *  不需要重新开弹窗。 */
    panel(opts: {
      title: string;
      /** 静态数组，或 `(query) => [...]`（搜索时按当前查询重算） */
      items: (string | { label: string; value?: string })[] | ((query: string) => (string | { label: string; value?: string })[]);
      /** 行渲染，语义同 `select.render` */
      render?: (item: {
        label: string;
        value: string;
        cursor: boolean;
        picked: boolean;
        /** 内容区列宽（外框宽 - 2），按它排版多列/右对齐 */
        width: number;
      }) => string | (string | { text: string; style?: string })[];
      /** 头部右上角状态（`({width}) => string`）；有 `header` 时不显示 */
      status?: (ctx: { width: number }) => string;
      /** 自定义头部行（`({width}) => string | spans`），用来画页签等 */
      header?: (ctx: { width: number }) => string | (string | { text: string; style?: string })[];
      /** 脚注（`({width}) => string`）；搜索中会被查询串取代 */
      footer?: (ctx: { width: number }) => string;
      /** 启用 `/` 搜索框：字符进查询；Enter 执行当前行并保留主窗，Esc 清查询回全量。 */
      search?: boolean;
      wrap?: boolean;
      width?: number;
      /** 执行当前行动作；与 `select` 不同，panel 的 `on_pick` **不关闭主窗**。 */
      on_pick: (values: string[]) => void;
      /** 列表没消费的键（面板的动作键都在这层）；返回 `"close"` 关层。
       *  第二参给出"按在哪一行"以及当前查询 —— 插件据此决定对哪一行做动作。 */
      on_key?: (
        key: string,
        ctx: {
          /** 游标行号（在 `items` 返回的数组里） */
          index: number;
          label: string;
          value: string;
          query: string;
          searching: boolean;
          width: number;
          /** Shift 是否按下（Tab 反向、C 大写等） */
          shift: boolean;
          ctrl: boolean;
          alt: boolean;
        },
      ) => "close" | void;
      on_cancel?: () => void;
    }): number;
    /** 确认弹窗（只有一行提示，Enter = 确认）。 */
    confirm(opts: {
      title: string;
      width?: number;
      on_ok: () => void;
      on_cancel?: () => void;
    }): number;
  };

  /** 插件**作用域键位**（面板/弹窗的按键声明表）。
   *
   * 为什么要有：面板的键以前是插件里 `switch (key.name)` 硬编码的 ⇒ 改键要改插件源码、
   * `?` 帮助各写一份、`:keys`/which-key 看不到、跟原生键位像两个世界。现在只有**一张表**。
   *
   * 职责边界：这里只做「键 → 绑定」的**数据表**；**不做事**的（插件拿到动作名后自己调）分派，
   * 未命中键的"吞/穿透"仍由 `onKey` 返回值决定（核心输入层接管是后续阶段）。
   *
   * 注意：`list/lookup/layers` 查的是**核心 keymap**（`:keys` 那张表）；
   * `scope/resolve/hints/...` 是面板/弹窗的插件作用域键位，两套机制。 */
  keymap: {
    /** 核心 keymap 展开项；省略 mode 返回全部模式。 */
    list(mode?: "normal" | "select" | "insert"): KeymapEntry[];
    /** 按完整键序列查核心 keymap。`keys` 收 `"gg"` / `"g g"` / `["g","g"]`。
     *  不改变 pending 状态；只读，不触发命令。 */
    lookup(
      mode: "normal" | "select" | "insert",
      keys: string | string[],
    ): KeymapEntry | null;
    /** 按属主分层统计（base + plugin:<owner>），用于诊断“谁占了这个键”。 */
    layers(mode?: "normal" | "select" | "insert"): KeymapLayer[];
    /** 声明/替换一个作用域（同名整体替换 = "声明"语义）。
     *  - `extends: "panel"` 展开内置预设：`q` 关闭、`Esc` 回焦点（不关闭）、`?` 帮助、`/` 过滤、`j`/`k` 上下、`g` 前缀
     *  - `keys` 的值：`{ action, desc? }` 或简写字符串（`"close"`）
     *  - 键名写法：`"q"` / `"C-\\"` / `"<esc>"` / `"S-Tab"`（`<...>` 可省）
     *  - **拼错的键名直接抛错**（声明期不是热路径，写错就该立刻知道） */
    scope(scope: string, spec: {
      extends?: "panel";
      keys: Record<string, { action: string; desc?: string; desc_en?: string } | string>;
      /** **永远交回编辑器**的键（B 阶段）：`[":", "C-w", "C-p"]` 这类全局前缀。
       *  不声明 = 弹层照旧全收（**不要把 `:` 加给文本输入弹层** —— 那里 `:` 是要输入的字符） */
      passthrough?: string[];
      /** 未命中的键怎么处理（B 阶段）：`"all"`(默认，现状) 收下；`"unmapped"` 交回编辑器 */
      swallow?: "all" | "unmapped";
      /** 插件层**没消费 Esc** 时核心怎么兜底（B 阶段）：
       *  `"ignore"`（默认，现状）Esc 继续往编辑器落；
       *  `"blur"` 焦点回编辑器（**面板保留**）—— 只对**叶子式**插件层（`open_panel`）有意义，
       *  弹层是模态的（压在层栈顶），blur 对它等于空动作，Esc 关闭请照旧在 `onKey` 里返回 `"close"`。 */
      esc?: "blur" | "ignore";
    }): void;
    /** 查一个键：**用户 `[keys.<作用域>]` 的覆盖优先**，其次插件声明。
     *  - `key` 两种形状都收：`onKey` 原样的 `{name,ctrl,alt,shift}` 对象，或 `"C-\\"` 字符串
     *  - 返回 `{action}`（插件内动作）| `{command}`（用户覆盖成命令时）| `null`（未命中） */
    resolve(scope: string, key: { name: string; ctrl?: boolean; alt?: boolean; shift?: boolean } | string):
      | { action?: string; command?: string; desc: string }
      | null;
    /** 对齐好的提示文本（`?` 帮助 / `:keys` 同一份数据）；没有这个作用域 ⇒ `null` */
    hints(scope: string): string | null;
    /** 结构化作用域键位（覆盖项在前，声明表去重）；键/说明/命令/owner。 */
    scope_entries(scope: string): ScopeEntry[];
    /** 注销一个作用域（`:plugin-unload` / `:plugin-reload` 会按属主自动清） */
    unregister(scope: string): boolean;
    /** 当前**占着键盘**的插件作用域名（`null` = 不在插件层）。每帧由核心推。
     *  用途：which-key 之类的"想显示当前插件层键位"的消费方（徽标里是大写，反推不出名字） */
    active_scope(): string | null;
  };
  /** **本进程**的 CPU 时间与常驻内存（跨平台：Linux `/proc` · macOS `getrusage`+`task_info` ·
   *  Windows `GetProcessTimes`+`GetProcessMemoryInfo`）。不做节流（调用方自己控制频率）。
   *  两样都拿不到 ⇒ `null`；某项不可用 ⇒ 该字段为 `0`。
   *  **不消耗能力**：只读本进程自身（无路径参数，Linux 分支读的是 `/proc/self/*`）。 */
  proc_stats(): { cpu_ms: number; rss_kb: number } | null;
  /** 图标表 —— **核心单一来源**(helix-js/src/icons.rs + runtime/icons/*.toml)。
   *  所有插件**零依赖**可用,不需要再声明 `deps`。
   *  换主题/降级走 `helix.setup({ icons: { theme, glyph_set: "nerd"|"ascii"|"none" } })`；
   *  `enabled(false)` 等价 `glyph_set = "ascii"`。 */
  icons: {
    /** 文件类型图标。优先级:特殊文件名(readme/makefile/.gitignore…)→ 扩展名 → 默认 */
    file(path: string): string;
    /** 目录图标(展开/折叠);降级时为 ▾/▸ */
    dir(expanded: boolean): string;
    /** 模式图标(normal/insert/select) */
    mode(mode: string): string;
    /** 诊断标记的**默认**字形(与 set_diagnostic_icons 的覆盖集是两条通道) */
    diagnostic(severity: string): string;
    /** git 状态标记 */
    git(status: string): string;
    /** 系统/进程开销图标(`cpu` / `mem`)；字体不支持时返回**空串** ⇒ 调用方退回纯文字 */
    sys(kind: string): string;
    /** 补全类型图标(LSP kind;传数字会被转成字符串) */
    completion(kind: string | number): string;
    /** 总开关:无参时返回当前状态,便于插件自检 */
    enabled(on?: boolean): boolean;
  };
  /** 布局序列化 */
  layout: {
    /** 当前布局快照；额外带 `workspace: "user" | "debug"`。 */
    get(): unknown;
    restore(layout: unknown): void;
    /** 把当前布局存成命名会话(还没渲染过一帧 → 抛错) */
    save(name: string): boolean;
    /** 按名字重建布局(不存在 → 抛错) */
    load(name: string): boolean;
    /** 已存会话名列表 */
    list(): string[];
    /** `true`=删了,`false`=本来就不存在(幂等) */
    delete(name: string): boolean;
  };
  /** compositor 的平级模式 —— 键位表的**唯一来源**(插件不要自建第二份) */
  pane_mode: {
    /** 当前模式:"pane" / "locked";Normal 时 null */
    current(): string | null;
    /** 当前模式（含 resize/scroll 子前缀）的键位表(中文 `desc` + 英文 `desc_en` + enabled/reason)。
     *  `mode`/`title` 是实际要显示的标题：`C-p`、`C-p r`、`C-p y` 等。 */
    keymap(): {
      mode?: string;
      title?: string;
      keys: {
        key: string;
        desc: string;
        desc_en?: string;
        enabled: boolean;
        reason?: string;
        reason_en?: string;
      }[];
    } | null;
  };

  /** server 管理器(LSP/DAP/linter/formatter)—— 镜像 `:server` 命令族。
   *  **单向请求**:调用即入队,结果经**状态栏**显示,不回传 JS(要结构化数据请用 `rows`)。 */
  server: {
    list(filter?: string): void;
    search(keyword: string): void;
    install(name: string): void;
    update(name?: string): void; // 省略 = 全部(pinned 的会跳过)
    remove(name: string): void;
    status(filter?: string): void;
    /** 自检：能不能跑、被谁引用、为什么没生效（`:server doctor [name]`）。 */
    doctor(name: string): void;
    /** 打开该 server 相关日志尾部（`:server log [name]`，默认 300 行）。 */
    log(name: string): void;
    /** 请求当前行数据 → **回调一次**(随后接口失效);返回请求 id */
    rows(cb: (rows: ServerRow[]) => void): number;
    /** 批量安装/升级/卸载:`items` 必须非空,每项必须有 op/name;返回任务 id */
    task(items: ServerTaskItem[], cb: (event: ServerTaskEvent) => void): number;
  };
  /** 堆叠组(与 `C-p s` 同一机制;**每组恒为两个 pane**) */
  stack: {
    list(): { anchor: number; members: number[] }[];
    /** 与**兄弟** pane 组堆叠(非兄弟 = 不做事) */
    create(id: number): void;
    /** 把 `member` 设为可见的那个(参数不合法抛错) */
    activate(id: number, member: number): void;
    remove(id: number): void;
  };

  // ── 其他 ──
  /** 自带 runtime 目录内的文件路径(内容型插件打开随软件分发的资源,如 tutor);找不到 null */
  runtime_path(name: string): string | null;
  /** 本次命令的**键入参数**(`:foo a b` → `["a","b"]`);命令之外为空数组 */
  command_args(): string[];
  /** picker 状态摘要(核心渲染 picker 时推来:首行摘要 + 后续可见行,`\t` 分隔) */
  picker_state(): string;
  /** 退出编辑器(入队 Quit;关掉最后一个视图即退出) */
  quit(): void;
  /**
   * 热重载全部插件(与 `:plugin-reload` 同一实现)。
   *
   * **入队执行**：调用点只是在队列里放一条请求，真正重跑脚本发生在**命令边界**
   * ——因为重载要在 boa 上重跑所有脚本，同步跑会二次借用引擎而 panic。
   * 所以：调用后立刻读 `helix.loaded_plugins()` / 命令仍可能是旧状态。
   */
  reload_plugins(): void;
  watch(path: string, fn: (event: unknown) => void): void;
  unwatch(id: unknown): void;
  diagnostics(): unknown;
  define_config(name: string, schema: unknown): void;
  /** 读取插件配置；传 `{ withSource: true }` 时每个键返回 `{ value, source }`，source 为 `"default" | "setup" | "runtime"`。 */
  get_config(name: string, options?: { withSource?: boolean }): unknown;
  get_config_docs(name: string): unknown;
  /**
   * 统一设置注册表：`editor.*` 选项与插件配置的当前值、来源、schema 与 startup 标记。
   * 与 `get_option`/`get_config` 共用同一份来源缓存，`withSource` 结果一致。
   */
  settings(): SettingInfo[];

  // ── 主题 ──
  /**
   * 主题 scope 覆盖（**合并**语义：只改本次给出的 scope，不清掉别的插件/别次调用注册的）。
   * 传 `{}` 仍表示"清空所有覆盖"（历史用法）；要清空也可以 `reset_theme()`。
   * 颜色 = palette 名或 `#rrggbb`；modifiers: bold/dim/italic/underline/strikethrough/reversed。
   */
  set_theme(theme: Record<string, ThemeColor>): void;
  reset_theme(): void;
  get_style(scope: string): ThemeColor | null;
  theme_info(): unknown;
  set_theme_name(name: string): void;

  // ── DAP（调试）──
  dap: DapNamespace;

  // ── LSP ──
  lsp: {
    hover(pos: { row: number; col: number }[]): Promise<LspHover | null>;
    completion(pos: { row: number; col: number }[]): Promise<unknown[] | LspCompletionResult | null>;
    goto_definition(pos: { row: number; col: number }[]): Promise<LspLocation | LspLocation[] | null>;
    document_symbols(): Promise<unknown[] | null>;
    format(): Promise<{ applied: true } | null>; // 自动应用
    rename(newName: string): Promise<{ applied: true; files: number } | null>; // 自动应用
    code_actions(pos: { row: number; col: number }[]): Promise<unknown[] | null>;
    execute_code_action(action: unknown): Promise<{ applied: true } | null>; // 自动应用
    /** 任意 LSP 请求（逃生通道）：原始 JSON 参数 → 原始 JSON 响应（无 server → null）。 */
    request(method: string, params?: unknown): Promise<unknown | null>;
    /**
     * 给**已有语言**挂一个运行时 server（grammar 不能运行时新增）。
     * `language` 缺省时按 `filetypes` 的第一个扩展名反查；重复 name 覆盖。
     * 需要 `editor` 能力。
     */
    register_server(options: {
      name: string;
      command: string;
      args?: string[];
      language?: string;
      filetypes?: string[];
      root_markers?: string[];
      environment?: Record<string, string>;
      timeout?: number;
      config?: unknown;
    }): string;
    /** 注销运行时 server；返回是否删掉了。 */
    unregister_server(name: string): boolean;
  };

  // ── Picker ──
  picker: {
    define(name: string, opts: PickerOptions): void;
    run(name: string): void;
  };

  // ── 绘制原语（B 档：显示列表 / immediate mode）──
  /**
   * 立即模式绘制：**在 render 里按顺序调几条，最后 `return helix.draw.done()`**。
   *
   * 坐标系：`(0,0)` = 组件（弹窗/面板）可视区左上角；越界自动裁剪，不报错。
   * 样式是主题 scope 名（与 StyledLine/el 同一语义）；要自定义颜色先用 `set_theme` 注册 scope。
   * 画布**不参与交互**：Tab 焦点/点击仍由 `el("button")` / `el("input")` 承担。
   * 宽字符（CJK/全角）占 2 列，后续写格落在其第二列时会把该字清成空格（不会切出半个字）。
   */
  draw: {
    /** 矩形：可带边框/标题/内部填充 */
    rect(x: number, y: number, w: number, h: number, opts?: DrawRectOpts): void;
    /** 无边框填充块（缺省铺带样式的空格；`opts.ch` 给单字符纹理） */
    fill(x: number, y: number, w: number, h: number, opts?: { style?: string | null; ch?: string }): void;
    /** 水平线（缺省字符 `─`） */
    hline(x: number, y: number, len: number, opts?: { style?: string | null; ch?: string }): void;
    /** 垂直线（缺省字符 `│`） */
    vline(x: number, y: number, len: number, opts?: { style?: string | null; ch?: string }): void;
    /** 文字（字符串或富文本段数组） */
    text(x: number, y: number, text: string | StyledText[], opts?: DrawTextOpts): void;
    /**
     * **半像素点阵**(braille):`pts` = `[[dx,dy], …]` 或 `[{x,y}, …]`。
     *
     * 点坐标是**绝对点坐标**:1 列 = 2 点、1 行 = 4 点 ⇒ 分辨率是字符格的 8 倍
     * (曲线/散点/进度条的细粒度就靠它)。同格的点 OR 成一个盲文字符(U+2800..U+28FF);
     * 后画的 braille op 会覆盖同格(一个格子只能放一个字符 + 一份样式)。
     */
    braille(pts: [number, number][] | { x: number; y: number }[], opts?: { style?: string | null }): void;
    /**
     * 开始一个**裁剪区**:之后产生的 op 只在这个矩形内可见(坐标仍是绝对的)。
     * 必须与 `pop()` 配对;忘了 pop 时 `done()` 会兜底闭合。
     */
    push_clip(x: number, y: number, w: number, h: number): void;
    /**
     * 开始一个**滚动容器**:矩形**同时**是裁剪区,内部 op 的坐标与父空间同一套,
     * 显示时统一减去 `(dx, dy)`(屏幕位置 = 内容 - offset)。
     *
     * `dy = 10` 意味着"已滚过 10 行" ⇒ 内容第 10 行顶到容器上沿。于是长列表只需按
     * 内容坐标画一次,滚动时只改 `dy`,不必每帧重算屏幕坐标,也画不到容器外。
     *
     * ⚠️ 容器位置**不**平移坐标系:容器在 `(2,1)` 时,里面的内容要写 `(2,1)`。
     */
    push_scroll(x: number, y: number, w: number, h: number, opts?: { dx?: number; dy?: number }): void;
    /** 闭合**最内层**区域(clip 或 scroll 都行;栈空 = 无害 no-op) */
    pop(): void;
    /** 收尾：把本帧的 op 交给宿主。**render 必须 `return helix.draw.done()`** */
    done(): DrawSentinel;
  };

  // ── 显示宽度工具（与渲染器同一张宽度表）──
  text: {
    /** 显示列宽（CJK/全角 = 2） */
    width(s: string): number;
    /** 按显示宽度截断（不会切出半个宽字符） */
    truncate(s: string, width: number): string;
    /** 按显示宽度补空格对齐 */
    pad(s: string, width: number, opts?: { align?: "left" | "right" | "center" }): string;
  };

  // ── 插件管理 ──
  /** 当前工作目录的**绝对路径**,每次调用**现取**(不缓存;`:cd` 后立即变)。
   *  不要求任何能力(纯元信息)。 */
  cwd(): string;
  /** 用户配置目录（`~/.config/helix` 或平台等价）；未推入 → `null`。
   *  常用来定位 `init.js` / `layouts/` 等。 */
  config_dir(): string | null;
  /** 用户层插件根目录;未推入根时 null。注意写入**只落最后一个根**(用户层) */
  plugins_dir(): string | null;
  /** 家目录（跨平台：Unix `$HOME` / Windows `USERPROFILE`）；定位不到 → `null`。
   *  用它替代 `helix.run('printf %s "$HOME"')` 这类**只有 Unix 成立**的写法。 */
  home_dir(): string | null;
  /** 单线程定时器：`ms` 后执行 `fn`，返回任务 id。JS 侧没有 `setTimeout`。 */
  defer(fn: () => void, ms: number): number;
  /** 取消 `helix.defer` 返回的任务；返回是否真的删掉了一个任务。 */
  cancel_defer(id: number): boolean;
  /** 已加载脚本名(按加载顺序;与 `:plugin list` 同一数据源) */
  /** 已加载的脚本/插件名；插件私有模块（`<plugin>/lib/*.js`）不计入。 */
  loaded_plugins(): string[];
  /** 往插件根写文件(父目录按需创建),返回**写入的绝对路径**;
   *  只收相对路径、拒 `..`、越出插件根 → 抛错 */
  write_plugin_file(rel: string, text: string): string;
  /** **字节级**复制 `src` 到插件根内 `rel`(父目录按需创建),返回写入的绝对路径;
   *  限域同 `write_plugin_file`;用于图标/二进制资源(需要 `fs_read` + `fs_write`) */
  copy_plugin_file(src: string, rel: string): string;
  /** 删插件根内文件或目录:`true`=删了,`false`=本来不存在(幂等);非法路径 → 抛错 */
  remove_plugin_file(rel: string): boolean;
  plugin: HelixPlugin;
}
