// dapui/lib/state.js —— dapui 的**初始状态**（不碰渲染、不读写文件）。
//
// 由 plugin.js 通过 `helix.load("dapui/lib/state.js")` 加载；Node 测试直接 require。
// 状态对象仍是可变单例：plugin.js 里的命令/渲染共享同一份 T/B，模块只负责创建
// 初始值，避免把 100+ 行字段散落在入口文件里。

(function () {
  /** `:dapui-layout` 的本次运行覆盖（配置仍作为默认）。 */
  function create_layout() {
    return {
      override: null,
      loaded: false,
      panel_size: null,
      bottom_size: null,
      bottom_page: null,
    };
  }

  /** 右侧面板：变量树。 */
  function create_tree() {
    return {
      panel_id: null,
      /** 根层节点（树本体；`nodes` 是它按"可见"展平后的结果） */
      roots: [],
      nodes: [],
      cache: {},
      cursor: 0,
      /** 本次停止的上下文:`{ id, thread, frame, source, line }` */
      ctx: null,
      /** 最近一次停止的原因（`step` / `breakpoint` / `exception` …），just-my-code 用 */
      lastStopReason: "",
      /** 最近一次停止的附加说明（DAP `stopped.text`，异常/断点命中时可能有） */
      lastStopText: "",
      lastStopDescription: "",
      /** DAP `exceptionInfo` 的最近结果（异常停止时） */
      exceptionInfo: null,
      /** 监视表达式(跨停止保留,只在本进程内) */
      watches: [],
      /** Function breakpoint表达式（DAP setFunctionBreakpoints） */
      fnBreakpoints: [],
      /** 变量树过滤串（`/` 设置；空 = 不过滤） */
      filter: "",
      /** 变量树多选：`{ anchor, selected:Set<id> }`；null = 普通模式 */
      multi: null,
      /** 上次 `dap-exited` 的退出码（`terminated` 时决定要不要留着 Output） */
      exit: null,
      /** 异步请求代次：`continued/terminated/新 stop` 递增，迟到的栈帧响应直接丢弃 */
      epoch: 0,
      /** `flatten()` 全量重建次数（测试用；展开/折叠走增量，不应递增） */
      rebuilds: 0,
    };
  }

  /** 底部面板：REPL / Output / Breakpoints。 */
  function create_bottom() {
    return {
      panel_id: null,
      /** "repl" | "output" | "breakpoints" | "terminal" */
      tab: "repl",
      input: "",
      history: [],
      /** REPL 续行中（括号没配平） */
      more: false,
      /** REPL 补全候选（`{ items, idx }`；空 = 没有候选） */
      comp: { items: [], idx: -1 },
      /** 历史是否已尝试加载 */
      hist_loaded: false,
      pos: -1,
      /** REPL 转录（回显 / 结果 / 报错） */
      transcript: [],
      /** REPL 转录滚动偏移（0 = 跟随尾部；C-d/C-u 调整） */
      repl_scroll: 0,
      /** DAP output 环形缓冲（每条带会话 id；渲染时只取当前会话 + 全局构建输出） */
      output: [],
      /** 是否跟随尾部 */
      follow: true,
      /** Output 页滚动偏移（0 = 跟随尾部）；显式初始化，避免空页按 k 得到 NaN */
      scroll: 0,
      /** render_bottom 最近一次实际 body 行数（C-d/C-u 分页用） */
      body_rows: 10,
      /** Output 过滤串（空 = 不过滤） */
      out_filter: "",
      /** Output 会话过滤（null = 全部；否则只看该 sid + 全局构建输出） */
      out_session: null,
      /** 断点 tab 的光标（在可见断点列表里的下标） */
      bp_cursor: 0,
      /** 批量操作：被标记的断点 key（`bp_key`） */
      bp_marks: new Set(),
      /** 只看某个文件的断点（null = 全部） */
      bp_filter: null,
      /** Disassembly tab 状态 */
      disasm: {
        address: "",
        center: "",
        instructions: [],
        cursor: 0,
        loading: false,
        error: "",
      },
      /** 底栏内嵌终端：当前 active 的 view_id；隐藏时 pty 继续运行。 */
      terminal_id: null,
      /** 所有内嵌终端 view_id（多会话/多 debuggee 并存）。 */
      terminal_ids: [],
      /** view_id -> 标签（会话名/title/shell）。 */
      terminal_labels: new Map(),
      terminal_visible: false,
      /** Memory tab 状态（地址/字节/滚动位置；与浮层共用同一套渲染语义）。 */
      memory: {
        address: "",
        actual: "",
        count: 512,
        bytes: [],
        scroll: 0,
        /** 最近一次渲染的可视行数（j/k/G clamps 用）。 */
        rows: 14,
        loading: false,
        error: "",
      },
    };
  }

  /** 一次性创建 dapui 的全部可变状态。 */
  function create_states() {
    return {
      LAYOUT: create_layout(),
      T: create_tree(),
      B: create_bottom(),
      AUTO: { tree: false, bottom: false },
      FOCUS: { where: null },

      /** Function breakpoint按 adapter 隔离（同名 adapter 的多会话共享同一张表）。 */
      FN_BPS_BY_ADAPTER: new Map(),
      /** 异常过滤器选择按会话隔离（adapter 自己记住实际状态，这里只恢复 UI）。 */
      EX_FILTERS_BY_SESSION: new Map(),
      /** 异常过滤器条件：session id -> Map(filterId -> condition)。 */
      EX_CONDITIONS_BY_SESSION: new Map(),
      /** 持久化用：adapter 名 -> 最近一次异常过滤器/条件（跨重启恢复 UI）。 */
      EX_FILTERS_BY_ADAPTER: new Map(),
      EX_CONDITIONS_BY_ADAPTER: new Map(),

      /** 会话显示名/固定只存在本进程（不写磁盘；重启后回到 adapter 名）。 */
      SESSION_LABELS: new Map(),
      SESSION_PINS: new Set(),

      /** module/Loaded sources的按会话缓存：DAP event 增量维护，Picker 打开时先用缓存。 */
      MODULES_BY_SESSION: new Map(),
      SOURCES_BY_SESSION: new Map(),

      /** 监视表达式按会话隔离；`T.watches` 是当前会话的别名。 */
      WATCHES_BY_SESSION: new Map(),

      DATA_BPS: new Map(),
      DATA_BP_SPECS: [],
      INSTR_BP_SPECS: [],
    };
  }

  const API = { create_layout, create_tree, create_bottom, create_states };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
