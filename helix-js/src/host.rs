//! JS 引擎的**宿主**:把引擎的所有权从 thread_local 原语归到一个**显式对象**。
//!
//! 为什么值得:原来"引擎"只是一段 thread_local 状态,没有名字、无法指名、无法多份。
//! 归到 [`JsHost`] 之后,"一份 JS 运行时"成为一个可传递/可替换的对象 ——
//! `Application` 可以持有它(下一个任务)、测试可以构造多份。
//!
//! 生产路径使用显式 `JsHost` / `HostState` 所有权；`DEFAULT_HOST` 仅在 `#[cfg(test)]`
//! 下保留为旧单元测试的兜底槽，不再参与生产宿主解析。
//!
//! # 状态所有权地图(G11)
//!
//! 改这里的任何状态前先问一句:**它是跨线程的吗?**
//!
//! | 状态 | 归属 | 为什么 |
//! |---|---|---|
//! | 引擎 / echo 消息 / 脚本导出 / 已加载清单 / 权限 | **宿主字段** | 每引擎一份;跨宿主共享会串状态(实测:`helix.load` 换根不失效,见 `with_script_exports`) |
//! | UI 请求队列 | **进程级 + 按宿主分桶** | 消费端在 helix-term(16 个冻结签名的 `take_ui_requests`),worker 也会 push;本体必须 `Send` |
//! | `PICKER_STATE` / `VIEWPORT` / `LAST_LAYOUT` / `CONFIGS` / `DIAGNOSTICS` | **进程级** | 消费端是 helix-term 的帧路径(每帧读 viewport/布局) |
//! | `TERM_EVENTS` / `ASYNC_EVENTS` / `LSP_RESULTS`(含 `_RX`) | **thread_local** | worker → 主线程通道,必须 `Send` |
//! | `TERM_WORKERS` / `TERM_MASTERS` / `NEXT_ASYNC_ID` | **thread_local** | pty 进程/fd 表,与"哪个 JS 宿主"无关 |
//! | `TERM_WAKE` | **进程级** | 跨线程唤醒回调(`request_redraw`) |
//!
//! 结论:**"进程级"对第二、三类是本质属性,不是遗漏**(宿主持有 boa `Context`,是 `!Send`)。
//! 完整论证与"若真需要两个隔离宿主 ⇒ 用两个进程"的结论见模块内说明。
//!
//! ⚠️ **宿主永不 drop**(`ManuallyDrop`):引擎析构会释放 realm 堆,而 20 处**刻意不朽**的
//! JsValue 表(见 `state.rs`)经 Gc 句柄仍指向它 —— 实测(2026-10-11)drop 已用过的共享引擎
//! 会破坏堆(`tcache_thread_shutdown(): unaligned tcache chunk detected` /
//! `corrupted double-linked list`)。对照组:`dropping_a_fresh_context_is_safe` 证明
//! "新造 Context 的 drop"本身是安全的 ⇒ 问题在"引擎先走、引用者后走"。

/// 组件状态提供者表(组件 id → JSON 生成器)
pub(crate) type ComponentStateMap = HashMap<u64, Box<dyn Fn(u64) -> String>>;

use crate::types::{
    CursorRequest, DecorationRequest, DocSnapshot, Edit, NativeCommandReq, NodeHandlers,
    PopupCallbacks, ProtocolLoadRequest, SpawnResultCallback, TermCallbacks,
};
use boa_engine::builtins::promise::ResolvingFunctions;
use boa_engine::{Context, JsValue};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
#[cfg(test)]
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::rc::Rc;

/// **宿主状态**（4a L1）：从 `JsHost` 里搬出来的字段，放进 `Rc`，
/// 并**注入引擎**（`Context::insert_data`）—— 原生回调里 `Context` 是从宿主借出的，
/// 拿不到 `&mut JsHost`，但可以用 `host_state(ctx)` 取回这份状态。
///
/// 为什么不用裸指针：`Rc<HostState>` 的归属是类型关系（引擎持有它的一份引用），
/// "指针活得比宿主久"的约定由所有权保证。
///
/// ⚠ 逐层搬迁中：目前只有 `next_map_id` 一个字段在这里（L1 的闭环验证），
/// 其余 61 个字段仍在 `JsHost` 上。
/// Clear cached render-hook output. Called at JS state-mutation boundaries
/// (commands, events, input callbacks, async pump) so hooks that read plugin
/// state never serve stale UI when the input signature is unchanged.
pub(crate) fn invalidate_render_hook_caches(st: &HostState) {
    *st.picker_render_cache.borrow_mut() = None;
    *st.prompt_render_cache.borrow_mut() = None;
    *st.statusline_cache.borrow_mut() = None;
    *st.keymap_hint_cache.borrow_mut() = None;
}

/// 一条插件键位记录：(command, owner, 单条 doc 覆盖)。
pub(crate) type KeymapBindingRecord = (String, String, Option<String>);

pub struct HostState {
    /// 映射命令 id 计数器（4a L1 起就在这里）
    pub(crate) next_map_id: Cell<u64>,
    /// JS 引擎（**普通 `RefCell<Context>`**）。放在这里使只有 `&HostState` 的路径也能经
    /// [`with_engine_in`] 显式借引擎；`try_borrow_mut()` 仍是排他/重入检测。
    /// 引擎里 `insert_data` 持有同一个 `Rc<HostState>` ⇒ 宿主按既有设计永不 drop。
    pub(crate) engine: RefCell<Context>,
    /// echo 消息队列(**按宿主**隔离 —— 原来是进程级 `OnceLock<Mutex<..>>`)。
    /// 访问点实测只在主线程,
    /// 所以用 `RefCell` 而不是 `Mutex`;若将来真有非主线程访问,它会先撞上"host not registered"。
    messages: RefCell<Vec<String>>,
    /// Manifest-declared process plugins queued for the session runtime.
    pub(crate) pending_protocol_loads: RefCell<Vec<ProtocolLoadRequest>>,

    /// 加载缓存:脚本名 → `helix.export(...)` 的值(**按宿主**隔离;原来是 thread_local)
    exports: RefCell<HashMap<String, JsValue>>,

    /// 已加载脚本清单(名, 源码)—— 热重载按它重跑(**按宿主**隔离)
    loaded_scripts: RefCell<Vec<(String, String)>>,

    /// 打开的面板 id 列表(1b:原来是一张 `HashMap<宿主key, Vec<u64>>` 的进程级表)
    pub(crate) open_panels: RefCell<Vec<u64>>,

    /// 打开文档快照 JSON(1b:同款进程级键表 → 宿主字段)
    pub(crate) buffers: RefCell<String>,
    /// 窗口（View）快照 JSON；`helix.window.*` 与对象关系查询读取。
    pub(crate) windows: RefCell<String>,
    /// 原生命令元数据 JSON（启动时注入一次；`helix.command.*` 读取）。
    pub(crate) native_commands: RefCell<String>,
    /// 待执行的**原生命令**队列（`helix.command.run` / `helix.cmd` 产生）。
    ///
    /// 入队而不是当场执行：native 命令需要 `commands::Context`（含 `Jobs`），
    /// JS 回调里拿不到；由 Application 在命令边界 drain。
    pub(crate) native_command_queue: RefCell<Vec<NativeCommandReq>>,
    /// `helix.set_option` 的待写入队列（Application 在命令边界应用）。
    pub(crate) option_writes: RefCell<Vec<crate::types::SetOptionReq>>,
    /// 运行时注册的语言服务器（持久；`:config-reload` 后 Application 会重新套用）。
    pub(crate) runtime_servers: RefCell<Vec<crate::types::RuntimeServerReq>>,
    /// `runtime_servers` 变了（注册/注销）⇒ Application 需要同步 loader。
    pub(crate) lsp_servers_dirty: Cell<bool>,
    /// `editor` 段配置的 JSON 快照（`helix.get_option` 同步读取）。
    pub(crate) config_snapshot: RefCell<String>,
    /// Protocol workers route `helix.open_terminal` to the host UI instead of
    /// spawning a Pty in the worker thread.
    pub(crate) remote_terminal: Cell<bool>,
    /// 原生命令的 advice / override 注册表。
    pub(crate) advice: RefCell<crate::advice::AdviceRegistry>,
    /// 核心 keymap 展开快照 JSON；`helix.keymap.list/lookup/layers` 读取。
    pub(crate) keymaps: RefCell<String>,
    /// 内容提供者注册表（`helix.content.register_provider`）。核心不硬编码插件键位。
    pub(crate) content_providers: RefCell<Vec<crate::content_api::ContentProviderInfo>>,
    /// 折叠快照 JSON（`helix.fold.list()` 读；helix-term 每帧写，与 buffers 同款）
    pub(crate) folds: RefCell<String>,
    /// 布局用的折叠快照（按路径；`helix.layout.get/save` 并进布局 JSON）
    pub(crate) layout_folds: RefCell<String>,

    /// 布局快照 JSON(2:原为进程级 `static LAST_LAYOUT` —— 与 buffers 同类的跨宿主串味)
    pub(crate) layout: RefCell<String>,

    /// 诊断快照 JSON(2:原为进程级 `static DIAGNOSTICS`)
    pub(crate) diagnostics: RefCell<String>,

    /// 插件配置 schema 注册表(name → schema JSON)。**按宿主**:`define_config` 在插件脚本执行时
    /// 注册,进程级会让 A 的 schema 跑进 B 的 `get_config`(集成测试多 app 并行时实测串味)。
    pub(crate) config_schemas: RefCell<HashMap<String, String>>,

    /// 用户 `config.toml` 的 `[plugins]` 覆盖(JSON `{"<name>":{...}}`)。**按宿主**:每个 app
    /// 只该看见自己的配置 —— 合并缓存曾是进程级,A 的覆盖会漏进 B。
    pub(crate) config_overrides: RefCell<String>,

    /// 合并后的插件配置缓存(JSON `{"<name>": {...}}`)。**按宿主**(同上)。
    pub(crate) configs: RefCell<String>,

    /// 插件配置每个键的来源缓存（JSON `{"<name>": {"<key>": "default"|"setup"|"runtime"}}`）。
    pub(crate) config_sources: RefCell<String>,

    /// 由 `:plugin-set` / `:plugin-toggle` 写入的 (plugin, key) 运行期覆盖集合。
    pub(crate) runtime_plugin_overrides: RefCell<std::collections::HashSet<(String, String)>>,

    /// `editor.*` 设置来源快照（JSON：路径 → `defaults`/`config.toml`/`init.js setup`）。
    pub(crate) option_sources: RefCell<String>,

    /// `editor.*` 设置 schema 快照（JSON：路径 → `{type, default, startup}`）。
    pub(crate) option_schemas: RefCell<String>,

    /// `helix.set_option` 运行期写入的规范路径（`editor.*`）。
    pub(crate) runtime_option_overrides: RefCell<std::collections::HashSet<String>>,

    /// 主题覆盖的属主(scope → 插件名)。`:plugin-unload` 按它回收该插件的覆盖。
    pub(crate) theme_owners: RefCell<HashMap<String, String>>,

    /// 列表弹窗（`helix.dialog.select`）的运行期状态：弹层 id → 游标/勾选。
    /// 与声明（`PopupCallbacks.native`）分开：游标是会变的状态，声明每帧只读。
    pub(crate) dialog_select: RefCell<HashMap<u64, crate::dialog::SelectState>>,

    /// **作用域键位表**（`helix.keymap.scope`，见 `keymap_scope` 模块）。
    /// 面板/弹窗的按键声明都在这张表里 —— 与 `keymaps`(原生 trie) 是两套命名空间。
    pub(crate) key_scopes: RefCell<HashMap<String, crate::keymap_scope::Scope>>,

    /// 用户 `[keys.<作用域>]` 的覆盖（由 helix-term 推入；`resolve` 时优先于声明）。
    pub(crate) key_overrides: RefCell<
        HashMap<
            String,
            std::collections::BTreeMap<crate::keymap_scope::KeyId, crate::keymap_scope::Binding>,
        >,
    >,

    /// scope → 当前样式查询回调。**按宿主**：原先是进程级 `OnceLock`，多 app 并行时
    /// A 的插件会读到 B 的主题（于是 `helix.get_style` 在集成测试里时对时错）。
    pub(crate) style_source: RefCell<Option<Box<crate::theme::StyleQuery>>>,

    /// 当前主题名 + 可用主题列表。**按宿主**（同上）。
    pub(crate) theme_info_source: RefCell<Option<Box<crate::theme::ThemeInfoQuery>>>,

    /// 键位绑定的**完整记录**((mode, key) → (命令, 属主))。
    ///
    /// 比 `keymap_owners` 多存了命令名：`:config-reload` 会重建键位表，
    /// 重建后要**重放**插件的 `helix.map`（早先是"启动快照"，改完必须重启才生效）。
    pub(crate) keymap_bindings: RefCell<HashMap<(String, String, String), KeymapBindingRecord>>,

    /// 键位绑定的属主((mode, key) → 插件名)。卸载时对每条入队 `MapKey{unbind}`。
    pub(crate) keymap_owners: RefCell<HashMap<(String, String, String), String>>,

    /// manifest 的 `onUnload` 回调(插件名 → 函数)。**不放进 `PluginManifest`**:那个结构体
    /// 派生了 `PartialEq/Eq`,塞 `JsValue` 会破掉(`JsValue` 无 `Eq`)。
    pub(crate) unload_hooks: RefCell<HashMap<String, JsValue>>,

    /// `helix.fuzzy.session` 的条目快照（id → 字符串数组）。按宿主隔离。
    pub(crate) fuzzy_sessions: RefCell<HashMap<u64, Vec<String>>>,

    /// 会话 id 计数器（单调）
    pub(crate) next_fuzzy_session: Cell<u64>,

    /// 快照**读取**兴趣位(`SnapshotKind` 位掩码):有人读过才值得序列化。
    /// 帧路径每帧只查一个位,零分配、零 HashMap。
    pub(crate) snapshot_reads: Cell<u8>,

    /// 序列化次数(测试/诊断用):证明"没人读 ⇒ 一次都不做"
    pub(crate) serialized: Cell<(u64, u64)>,
    /// 每类快照已发布的修订号（`None` = 尚未发布过）；配合兴趣位做按需同步。
    pub(crate) snapshot_published: Cell<[Option<u64>; 6]>,
    /// 会话级单调修订号（任意快照/布局发布时递增；`helix.revision()` 只读暴露）。
    pub(crate) session_revision: Cell<u64>,
    /// 插件配置修订号（`cache_configs` 内容变化时递增；用于版本化配置缓存）。
    pub(crate) config_revision: Cell<u64>,
    /// 主题/图标修订号（主题切换、图标表变更时递增；用于图标缓存失效）。
    pub(crate) theme_revision: Cell<u64>,
    /// 按键频率修订号（成功记录键序列后递增；用于 which-key frecency 缓存）。
    pub(crate) frecency_revision: Cell<u64>,
    /// pane 清单快照修订号（`cache_panes` 内容变化时递增；用于面板几何缓存）。
    pub(crate) panes_revision: Cell<u64>,

    /// JS 侧统一对象注册表（Phase 0）。快照 epoch 变化后才在 JS 调用时对账。
    pub(crate) objects: RefCell<crate::objects::ObjectRegistry>,
    pub(crate) vars: RefCell<crate::objects::VarStore>,
    /// buffers/panes 快照的递增版本；对象注册表只认这个版本，不逐帧解析。
    pub(crate) snapshot_epoch: Cell<u64>,

    /// 平级模式快照 JSON(1b)
    pub(crate) pane_mode: RefCell<String>,
    /// 输入层徽标串（`DEBUG│PANE`，栈序）。compositor 每帧在写状态栏时同步一次。
    pub(crate) input_badges: RefCell<String>,

    /// 当前**占着键盘的插件层作用域**（`helix.keymap.active_scope()`，B 阶段）。
    /// 由 compositor 每帧推（它才知道焦点在哪个弹层/面板上）。
    pub(crate) active_scope: RefCell<String>,

    /// pane 清单快照 JSON(1b)
    pub(crate) panes: RefCell<String>,

    /// 打开的终端:pty_id → (view_id, cmd)(1b;原来这张表的键是 pty id,但状态本就是宿主的)
    pub(crate) open_terms: RefCell<HashMap<u64, (u64, String)>>,

    /// 插件根(**有序**:自带 runtime 在前、用户目录在后)。1b:原为
    /// `HashMap<宿主key, &'static [PathBuf]>` 键表。值仍是 `Box::leak` 出来的 `&'static` ——
    /// 为了**不改** `plugin_roots() -> &'static [PathBuf]` 签名(7 个读取点依赖它);
    /// 设置是"启动一次/测试每例一次" ⇒ 泄漏有界(比原来"每次 set 都漏"更收敛)。
    pub(crate) plugin_roots: RefCell<&'static [PathBuf]>,

    /// runtime 目录(含自带 runtime;1b 同上)
    pub(crate) runtime_dirs: RefCell<&'static [PathBuf]>,

    /// 布局文件目录(`<config>/layouts`;未设置 ⇒ `None`。1b 同上)
    pub(crate) layouts_dir: RefCell<Option<&'static PathBuf>>,

    /// 用户配置目录(`<config>`;未设置 ⇒ `None`。`helix.config_dir()` 用)
    pub(crate) config_dir: RefCell<Option<&'static PathBuf>>,

    /// 插件命令注册表(name → export)。1b-3:原为 thread_local 的
    /// `RefCell<Option<&'static mut …>>`(惰性 init + `Box::leak`)⇒ 状态跟**宿主**而不是线程,且不再泄漏。
    pub(crate) registry: RefCell<HashMap<String, JsValue>>,

    /// 事件处理器(事件名 → 处理器列表)。1b-3 同上
    pub(crate) event_handlers: RefCell<HashMap<String, Vec<JsValue>>>,

    /// 弹窗/面板回调注册表(id → 回调)。1b-3 同上
    pub(crate) popups: RefCell<HashMap<u64, PopupCallbacks>>,

    /// keymap 前缀提示回调。1b-3 同上
    pub(crate) keymap_hint_hook: RefCell<Option<JsValue>>,
    /// 上次 keymap hint 的输入指纹与结果。
    pub(crate) keymap_hint_cache: RefCell<Option<(u64, Option<crate::popup::KeymapHint>)>>,

    /// 整块 picker 渲染器（`helix.set_picker_render`）。单例钩子。
    pub(crate) picker_render_hook: RefCell<Option<JsValue>>,
    /// 上次 picker 渲染的输入指纹与结果（输入未变时不再进 JS）。
    pub(crate) picker_render_cache: RefCell<Option<(u64, Option<crate::types::Content>)>>,

    /// 整块命令行渲染器（`helix.set_prompt_render`）。单例钩子。
    pub(crate) prompt_render_hook: RefCell<Option<JsValue>>,
    /// 上次 prompt 渲染的输入指纹与结果。
    pub(crate) prompt_render_cache: RefCell<Option<(u64, Option<crate::types::Content>)>>,

    /// 组件节点事件处理器(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) node_handlers: RefCell<HashMap<(u64, String), NodeHandlers>>,

    /// bufferline 图标钩子(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) buffer_icon_hook: RefCell<Option<JsValue>>,

    /// 补全图标钩子(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) completion_icon_hook: RefCell<Option<JsValue>>,

    /// 补全渲染钩子(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) completion_render_hook: RefCell<Option<JsValue>>,

    /// picker 源(onKey)(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) picker_sources: RefCell<HashMap<String, JsValue>>,

    /// 状态栏钩子(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) statusline_hook: RefCell<Option<JsValue>>,
    /// 上次 statusline 上下文的指纹与分段结果。
    pub(crate) statusline_cache: RefCell<Option<(u64, Option<Vec<crate::types::StatuslinePart>>)>>,

    /// 待派发的 DAP 请求（`helix.dap.*` 的 Promise 已挂起，等 helix-term 派发）
    pub(crate) dap_requests: RefCell<Vec<crate::dap::DapRequest>>,
    /// DAP Promise 的兑现函数（id → resolve/reject）
    pub(crate) dap_promises:
        RefCell<HashMap<u64, boa_engine::builtins::promise::ResolvingFunctions>>,
    /// 调试快照缓存（`sessions()` / `list_breakpoints()` / `configs()` 读它们）
    pub(crate) dap_sessions: RefCell<String>,
    pub(crate) dap_breakpoints: RefCell<String>,
    pub(crate) dap_configs: RefCell<String>,

    /// 外部状态栏段:`段名 → 渲染函数`(由 `helix.register_statusline_segment` 注册)。
    /// 与内置段的关系:**内置优先** —— 段名冲突时 `statusline` 插件用内置实现,
    /// 核心不对名字空间做隔离(那是渲染方的决定,不是协议的事)。
    pub(crate) statusline_segments: RefCell<HashMap<String, JsValue>>,

    /// 终端回调(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) terms: RefCell<HashMap<u64, TermCallbacks>>,

    /// 非 JS 调用方（如 DAP `runInTerminal`）的 pty spawn 结果回调：
    /// `Spawn` 调 `Ok(pid)`，未 spawn 就 `Exit` 调 `Err(code)`。
    pub(crate) term_spawn_hooks: RefCell<HashMap<u64, SpawnResultCallback>>,

    /// 终端 Promise(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) term_promises: RefCell<HashMap<u64, ResolvingFunctions>>,

    /// 最近一次 helix.export(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) last_export: RefCell<Option<JsValue>>,
    /// picker 状态摘要（原 `state::PICKER_STATE` 进程级 OnceLock）。
    pub(crate) picker_state: RefCell<String>,
    /// 视口尺寸 `(width, height)`（原 `state::VIEWPORT` 进程级 OnceLock）。
    pub(crate) viewport: RefCell<(u16, u16)>,
    /// which-key 按键频率数据源（原 `state::KEY_FRECENCY_SOURCE` 进程级 OnceLock）。
    pub(crate) key_frecency_source: RefCell<Option<Box<dyn Fn() -> String + Send + Sync>>>,
    /// 状态栏进程自省缓存（约 1s 采样一次；`helix.proc_stats()` 与状态栏 ctx 共用）。
    pub(crate) proc_stats_cache:
        RefCell<Option<(std::time::Instant, crate::proc_stats::ProcStats)>>,
    /// 插件日志环缓冲（原 `log.rs` 进程级 OnceLock）。
    pub(crate) log_entries: RefCell<std::collections::VecDeque<crate::log::Entry>>,
    /// 插件日志 sink（原 `log.rs` 进程级 OnceLock）。
    pub(crate) log_sink: RefCell<Option<crate::log::Sink>>,
    /// 插件日志序号（原 `log.rs` 进程级 AtomicU64）。
    pub(crate) log_next_seq: Cell<u64>,
    /// 当前帧绘制状态（原 `draw.rs` thread_local）。
    pub(crate) draw_state: RefCell<crate::draw::DrawState>,
    /// promise job 泵重入保护（原 `shell.rs` thread_local）。
    pub(crate) in_pump: Cell<bool>,
    /// 图标 glyph_set 模式（原 `icons.rs` 进程级 AtomicU8）。
    pub(crate) icons_glyph_set: Cell<u8>,
    /// 图标默认表（原 `icons.rs` 进程级 OnceLock）。
    pub(crate) icons_default_set: RefCell<Option<crate::icons::IconSet>>,
    /// 图标当前主题表（原 `icons.rs` 进程级 OnceLock）。
    pub(crate) icons_active_set: RefCell<Option<crate::icons::IconSet>>,
    /// 图标主题搜索目录（原 `icons.rs` 进程级 OnceLock）。
    pub(crate) icons_dirs: RefCell<Vec<std::path::PathBuf>>,
    /// 诊断图标 JS 覆盖集（原 `icons.rs` 进程级 OnceLock）。
    pub(crate) diagnostic_icons: RefCell<HashMap<String, String>>,
    /// 文件 watcher 事件通道（原 `watch.rs` 进程级 OnceLock）。
    pub(crate) watch_channel: RefCell<
        Option<(
            std::sync::mpsc::Sender<crate::types::WatchEvent>,
            std::sync::mpsc::Receiver<crate::types::WatchEvent>,
        )>,
    >,
    /// 终端事件通道（原 `state.rs` thread_local）。
    pub(crate) term_events: RefCell<Option<crate::state::WakeSender<crate::types::TermEvent>>>,
    pub(crate) term_events_rx: RefCell<Option<std::sync::mpsc::Receiver<crate::types::TermEvent>>>,
    /// 终端 worker 控制通道表（原 `state.rs` thread_local）。
    pub(crate) term_workers: RefCell<HashMap<u64, std::sync::mpsc::Sender<crate::types::TermCtrl>>>,
    /// 终端 pty resize 句柄表（原 `state.rs` thread_local）。
    pub(crate) term_masters: RefCell<HashMap<u64, std::sync::Arc<dyn crate::pty::PtyResize>>>,
    /// 异步 fs 事件通道（原 `state.rs` thread_local）；载荷为统一 `Event`。
    pub(crate) async_events:
        RefCell<Option<crate::state::WakeSender<crate::session_runtime::Event>>>,
    pub(crate) async_events_rx:
        RefCell<Option<std::sync::mpsc::Receiver<crate::session_runtime::Event>>>,
    /// 待执行效果队列：JS API 只入队，runtime 在引擎借用释放后 drain。
    pub(crate) pending_effects: RefCell<Vec<crate::session_runtime::Effect>>,
    /// 异步 id 计数器（原 `state.rs` thread_local）。
    pub(crate) next_async_id: Cell<u64>,
    /// LSP 结果通道（原 `state.rs` thread_local）。
    pub(crate) lsp_results: RefCell<Option<crate::state::WakeSender<crate::lsp::LspResult>>>,
    pub(crate) lsp_results_rx: RefCell<Option<std::sync::mpsc::Receiver<crate::lsp::LspResult>>>,
    /// 待消费的 UI 请求队列（原 `state.rs` 进程级 OnceLock）。
    pub(crate) ui_requests: RefCell<Vec<crate::types::UiRequest>>,

    /// 后台 server 任务事件通道（原 `server_tasks.rs` 进程级 `TASK_CHANNELS`）。
    /// worker 通过 `ServerTaskReq` 携带的发送端回投，主线程 drain 自己的宿主。
    pub(crate) server_task_tx:
        RefCell<Option<crate::state::WakeSender<crate::types::ServerTaskEvent>>>,
    pub(crate) server_task_rx:
        RefCell<Option<std::sync::mpsc::Receiver<crate::types::ServerTaskEvent>>>,

    /// 跨线程唤醒回调槽（原 `state.rs` 进程级 `TERM_WAKE`）。
    pub(crate) term_wake: crate::state::WakeCell,

    /// 外层 crate（helix-term）的会话级扩展对象，按类型存一份。
    pub(crate) extensions: RefCell<HashMap<std::any::TypeId, Box<dyn std::any::Any>>>,

    /// 异步 Promise(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) async_promises: RefCell<HashMap<u64, ResolvingFunctions>>,

    /// `helix.defer` 的单线程定时任务（每帧由 `pump_jobs` 扫到期项）。
    pub(crate) deferred: RefCell<Vec<crate::defer::DeferredJob>>,
    /// 定时任务 id 计数器（单调）。
    pub(crate) next_defer_id: Cell<u64>,

    /// LSP Promise(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) lsp_promises: RefCell<HashMap<u64, ResolvingFunctions>>,

    /// server rows 一次性回调(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) server_rows_callbacks: RefCell<HashMap<u64, JsValue>>,

    /// server task 回调(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) server_task_callbacks: RefCell<HashMap<u64, JsValue>>,

    /// watch 回调(1b-3b:原 thread_local `Option<&'static mut …>` + leak)
    pub(crate) watch_callbacks: RefCell<HashMap<u64, JsValue>>,

    /// 1b-3c:原 thread_local(`LSP_REQUESTS`)
    pub(crate) lsp_requests: RefCell<Vec<crate::lsp::LspRequest>>,

    /// 1b-3c:原 thread_local(`INPUT_STATES`)
    pub(crate) input_states: RefCell<HashMap<(u64, String), crate::input::InputState>>,

    /// 1b-3c:原 thread_local;状态改跟**宿主**(不泄漏,但换线程不应丢)
    pub(crate) current_edits: RefCell<Vec<Edit>>,

    pub(crate) decoration_requests: RefCell<Vec<DecorationRequest>>,

    pub(crate) doc_snapshots: RefCell<Vec<DocSnapshot>>,

    pub(crate) cursor_requests: RefCell<Vec<CursorRequest>>,

    pub(crate) last_plugin_deps: RefCell<Vec<String>>,

    pub(crate) pending_command_args: RefCell<Vec<String>>,

    pub(crate) load_stack: RefCell<Vec<String>>,

    pub(crate) load_roots: RefCell<Vec<PathBuf>>,

    /// 当前加载脚本的**目录**栈：`helix.load("./lib/x.js")` 用它解析相对路径。
    pub(crate) load_paths: RefCell<Vec<PathBuf>>,

    pub(crate) command_docs: RefCell<HashMap<String, String>>,

    pub(crate) theme_overrides: RefCell<HashMap<String, crate::theme::StyleOverride>>,

    pub(crate) component_states: RefCell<ComponentStateMap>,

    pub(crate) theme_dirty: Cell<bool>,

    pub(crate) statusline_replace: Cell<bool>,

    pub(crate) statusline_zones: RefCell<[u16; 3]>,

    pub(crate) edit_txn_depth: Cell<usize>,

    pub(crate) last_panel_id: Cell<Option<u64>>,

    pub(crate) next_popup_id: Cell<u64>,

    // 非 unix 没有流式 worker（`spawn`/`run_async`/pty 都报错）⇒ 该计数器暂时无人读。
    // ConPTY + Windows 读线程落地后自动恢复。
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) next_term_id: Cell<u64>,

    pub(crate) next_terminal_view_id: Cell<u64>,

    /// T0:原 `server_rows::NEXT_ID`(thread_local)—— server rows 一次性回调 id 计数器
    pub(crate) next_server_row_id: Cell<u64>,

    /// T0:原 `watch::NEXT_WATCH_ID`(thread_local)—— watcher id 计数器
    pub(crate) next_watch_id: Cell<u64>,

    /// C-1/C-2:能力清单与授权状态(按宿主隔离)
    pub(crate) permissions: RefCell<crate::permissions::PermissionState>,

    /// 编辑器版本(如 `25.07.1 (c4831272)`;由 helix-term 启动时推入)。
    /// 用于 manifest 的 `min_editor` 比较 —— helix-js 自己不知道宿主软件的版本。
    pub(crate) editor_version: RefCell<Option<String>>,

    /// 静态 manifest(`<name>/plugin.json`)解析缓存：插件名 → 结果。
    /// `Err` 也缓存(`:plugin list`/诊断要能展示错误);`:plugin-reload` 时清空。
    pub(crate) static_manifests: RefCell<HashMap<String, crate::state::StaticManifestLookup>>,

    /// 已注册命令桩、尚未真正 eval 的 lazy 插件（Phase 1）。
    /// 命令桩本身在 `registry` 里;这张表只回答“初始化是否做过”。
    pub(crate) lazy_plugins: RefCell<HashSet<String>>,

    /// 事件名 → 需要该事件激活的 lazy 插件（`onEvent:save` ⇒ save → [name]）。
    pub(crate) lazy_events: RefCell<HashMap<String, Vec<String>>>,

    /// 激活失败过的 lazy 插件：命令不再重试，直到 `:plugin-reload`。
    pub(crate) lazy_failed: RefCell<HashSet<String>>,
}
pub struct JsHost {
    /// **宿主状态**（4a）：由 `Rc` 持有并注入引擎，原生回调用 `host_state(ctx)` 取回。
    /// 引擎本身也在 `HostState.engine` 里（`Deref` 后 `host.engine` 仍可用）。
    state: Rc<HostState>,
}

/// 让 `h.<field>` 继续可用：字段全在 `HostState` 上，且都是 `RefCell`/`Cell`
/// （`&HostState` 就足够做内部可变写入），所以 `Deref` 是安全的。
///
/// 为什么需要它：L2 把 60 个字段搬进 `HostState` 后，原有 100+ 处 `h.field` 访问
/// 不必逐个改成 `h.state.field` —— 编译器不会因此变宽松，只是少一次搬迁噪音。
impl std::ops::Deref for JsHost {
    type Target = HostState;
    fn deref(&self) -> &HostState {
        &self.state
    }
}

impl JsHost {
    /// 建宿主,并在其中注册 `helix` 全局(建引擎的代码在 `crate::build_engine`)。
    pub fn new() -> Self {
        let state = Rc::new(HostState {
            next_map_id: Cell::new(1),
            engine: RefCell::new(Context::default()),
            messages: RefCell::new(Vec::new()),
            pending_protocol_loads: RefCell::new(Vec::new()),
            exports: RefCell::new(HashMap::new()),
            loaded_scripts: RefCell::new(Vec::new()),
            open_panels: RefCell::new(Vec::new()),
            buffers: RefCell::new(String::new()),
            windows: RefCell::new(String::new()),
            native_commands: RefCell::new(String::new()),
            native_command_queue: RefCell::new(Vec::new()),
            option_writes: RefCell::new(Vec::new()),
            runtime_servers: RefCell::new(Vec::new()),
            lsp_servers_dirty: Cell::new(false),
            config_snapshot: RefCell::new(String::new()),
            remote_terminal: Cell::new(false),
            advice: RefCell::new(crate::advice::AdviceRegistry::default()),
            keymaps: RefCell::new(String::new()),
            content_providers: RefCell::new(Vec::new()),
            folds: RefCell::new(String::new()),
            layout_folds: RefCell::new(String::new()),
            layout: RefCell::new(String::new()),
            diagnostics: RefCell::new(String::new()),
            config_schemas: RefCell::new(HashMap::new()),
            config_overrides: RefCell::new(String::new()),
            configs: RefCell::new(String::new()),
            config_sources: RefCell::new(String::new()),
            runtime_plugin_overrides: RefCell::new(std::collections::HashSet::new()),
            option_sources: RefCell::new(String::new()),
            option_schemas: RefCell::new(String::new()),
            runtime_option_overrides: RefCell::new(std::collections::HashSet::new()),
            theme_owners: RefCell::new(HashMap::new()),
            key_scopes: RefCell::new(HashMap::new()),
            dialog_select: RefCell::new(HashMap::new()),
            keymap_bindings: RefCell::new(HashMap::new()),
            key_overrides: RefCell::new(HashMap::new()),
            style_source: RefCell::new(None),
            theme_info_source: RefCell::new(None),
            keymap_owners: RefCell::new(HashMap::new()),
            unload_hooks: RefCell::new(HashMap::new()),
            fuzzy_sessions: RefCell::new(HashMap::new()),
            next_fuzzy_session: Cell::new(1),
            snapshot_reads: Cell::new(0),
            serialized: Cell::new((0, 0)),
            snapshot_published: Cell::new([None; 6]),
            session_revision: Cell::new(0),
            config_revision: Cell::new(0),
            theme_revision: Cell::new(0),
            frecency_revision: Cell::new(0),
            panes_revision: Cell::new(0),
            objects: RefCell::new(Default::default()),
            vars: RefCell::new(Default::default()),
            snapshot_epoch: Cell::new(0),
            pane_mode: RefCell::new(String::new()),
            input_badges: RefCell::new(String::new()),
            active_scope: RefCell::new(String::new()),
            panes: RefCell::new(String::new()),
            open_terms: RefCell::new(HashMap::new()),
            plugin_roots: RefCell::new(&[]),
            runtime_dirs: RefCell::new(&[]),
            layouts_dir: RefCell::new(None),
            config_dir: RefCell::new(None),
            registry: RefCell::new(HashMap::new()),
            event_handlers: RefCell::new(HashMap::new()),
            popups: RefCell::new(HashMap::new()),
            keymap_hint_hook: RefCell::new(None),
            keymap_hint_cache: RefCell::new(None),
            picker_render_hook: RefCell::new(None),
            picker_render_cache: RefCell::new(None),
            prompt_render_hook: RefCell::new(None),
            prompt_render_cache: RefCell::new(None),
            node_handlers: RefCell::new(HashMap::new()),
            buffer_icon_hook: RefCell::new(None),
            completion_icon_hook: RefCell::new(None),
            completion_render_hook: RefCell::new(None),
            picker_sources: RefCell::new(HashMap::new()),
            statusline_hook: RefCell::new(None),
            statusline_cache: RefCell::new(None),
            statusline_segments: RefCell::new(HashMap::new()),
            dap_requests: RefCell::new(Vec::new()),
            dap_promises: RefCell::new(HashMap::new()),
            dap_sessions: RefCell::new(String::new()),
            dap_breakpoints: RefCell::new(String::new()),
            dap_configs: RefCell::new(String::new()),
            terms: RefCell::new(HashMap::new()),
            term_spawn_hooks: RefCell::new(HashMap::new()),
            term_promises: RefCell::new(HashMap::new()),
            last_export: RefCell::new(None),
            picker_state: RefCell::new(String::new()),
            viewport: RefCell::new((0, 0)),
            key_frecency_source: RefCell::new(None),
            proc_stats_cache: RefCell::new(None),
            log_entries: RefCell::new(std::collections::VecDeque::new()),
            log_sink: RefCell::new(None),
            log_next_seq: Cell::new(1),
            draw_state: RefCell::new(crate::draw::DrawState::default()),
            in_pump: Cell::new(false),
            icons_glyph_set: Cell::new(0),
            icons_default_set: RefCell::new(Some(crate::icons::build_default_set())),
            icons_active_set: RefCell::new(None),
            icons_dirs: RefCell::new(Vec::new()),
            diagnostic_icons: RefCell::new(HashMap::new()),
            watch_channel: RefCell::new(None),
            term_events: RefCell::new(None),
            term_events_rx: RefCell::new(None),
            term_workers: RefCell::new(HashMap::new()),
            term_masters: RefCell::new(HashMap::new()),
            async_events: RefCell::new(None),
            async_events_rx: RefCell::new(None),
            pending_effects: RefCell::new(Vec::new()),
            next_async_id: Cell::new(1),
            lsp_results: RefCell::new(None),
            lsp_results_rx: RefCell::new(None),
            ui_requests: RefCell::new(Vec::new()),
            server_task_tx: RefCell::new(None),
            server_task_rx: RefCell::new(None),
            term_wake: std::sync::Arc::new(std::sync::Mutex::new(None)),
            extensions: RefCell::new(HashMap::new()),
            async_promises: RefCell::new(HashMap::new()),
            deferred: RefCell::new(Vec::new()),
            next_defer_id: Cell::new(1),
            lsp_promises: RefCell::new(HashMap::new()),
            server_rows_callbacks: RefCell::new(HashMap::new()),
            server_task_callbacks: RefCell::new(HashMap::new()),
            watch_callbacks: RefCell::new(HashMap::new()),
            lsp_requests: RefCell::new(Vec::new()),
            input_states: RefCell::new(HashMap::new()),
            current_edits: RefCell::new(Vec::new()),
            decoration_requests: RefCell::new(Vec::new()),
            doc_snapshots: RefCell::new(Vec::new()),
            cursor_requests: RefCell::new(Vec::new()),
            last_plugin_deps: RefCell::new(Vec::new()),
            pending_command_args: RefCell::new(Vec::new()),
            load_stack: RefCell::new(Vec::new()),
            load_roots: RefCell::new(Vec::new()),
            load_paths: RefCell::new(Vec::new()),
            command_docs: RefCell::new(HashMap::new()),
            theme_overrides: RefCell::new(HashMap::new()),
            component_states: RefCell::new(HashMap::new()),
            theme_dirty: Cell::new(false),
            statusline_replace: Cell::new(false),
            statusline_zones: RefCell::new([1, 1, 1]),
            edit_txn_depth: Cell::new(0),
            last_panel_id: Cell::new(None),
            next_popup_id: Cell::new(1),
            next_term_id: Cell::new(1),
            next_terminal_view_id: Cell::new(1),
            next_server_row_id: Cell::new(1),
            next_watch_id: Cell::new(1),
            permissions: RefCell::new(crate::permissions::PermissionState::default()),
            editor_version: RefCell::new(None),
            static_manifests: RefCell::new(HashMap::new()),
            lazy_plugins: RefCell::new(HashSet::new()),
            lazy_events: RefCell::new(HashMap::new()),
            lazy_failed: RefCell::new(HashSet::new()),
        });
        // 会话事件通道随宿主建立（原先在 `crate::init()` 里按线程惰性建；
        // 多宿主/显式 Session 下通道必须属于宿主本身）。
        let wake = state.term_wake.clone();
        {
            let (tx, rx) = std::sync::mpsc::channel();
            *state.term_events.borrow_mut() = Some(crate::state::wake_sender(tx, wake.clone()));
            *state.term_events_rx.borrow_mut() = Some(rx);
            let (tx, rx) = std::sync::mpsc::channel();
            *state.async_events.borrow_mut() = Some(crate::state::wake_sender(tx, wake.clone()));
            *state.async_events_rx.borrow_mut() = Some(rx);
            let (tx, rx) = std::sync::mpsc::channel();
            *state.lsp_results.borrow_mut() = Some(crate::state::wake_sender(tx, wake));
            *state.lsp_results_rx.borrow_mut() = Some(rx);
        }
        {
            let mut engine = state.engine.borrow_mut();
            crate::build_engine(&mut engine);
            // 注入引擎：原生回调经 `host_state(ctx)` 取回（4a 的核心机制）
            engine.insert_data(Rc::clone(&state));
        }
        Self { state }
    }
}

#[cfg(test)]
thread_local! {
    /// **默认宿主**（仅单元测试兜底）：`init()` 在没有外部宿主时自建。永不 drop。
    static DEFAULT_HOST: ManuallyDrop<RefCell<Option<Box<JsHost>>>> =
        const { ManuallyDrop::new(RefCell::new(None)) };
}

impl Default for JsHost {
    fn default() -> Self {
        Self::new()
    }
}

/// 推入编辑器版本(启动期由 helix-term 调用一次)。
///
/// 为什么由外部推:`helix-js` 是库,不知道宿主软件的版本;而 manifest 的 `min_editor`
/// 只有跟真实版本比才有意义(此前只记录不比较 ⇒ 字段是装饰)。
pub fn set_editor_version_in(st: &HostState, version: &str) {
    *st.editor_version.borrow_mut() = Some(version.to_string());
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn set_editor_version(version: &str) {
    with_host_ref_or_init(|h| set_editor_version_in(h.state(), version));
}

/// 显式会话版本：编辑器版本(未推入 ⇒ `None`)。
pub(crate) fn editor_version_in(st: &HostState) -> Option<String> {
    st.editor_version.borrow().clone()
}

/// 安装默认宿主(由 `init()` 调用;幂等由调用方守 —— 已有宿主时不要覆盖)。仅测试用。
#[cfg(test)]
pub(crate) fn with_host_swapped<T>(host: JsHost, f: impl FnOnce() -> T) -> T {
    // 测试专用：临时把 `host` 放进默认槽，让仅测试用的隐式访问器解析到它；
    // 结束后恢复原宿主并遗忘新宿主（引擎永不 drop）。
    let prev = DEFAULT_HOST.with(|cell| cell.borrow_mut().take());
    DEFAULT_HOST.with(|cell| *cell.borrow_mut() = Some(Box::new(host)));
    let out = f();
    let used = DEFAULT_HOST.with(|cell| cell.borrow_mut().take());
    DEFAULT_HOST.with(|cell| *cell.borrow_mut() = prev);
    if let Some(used) = used {
        std::mem::forget(used);
    }
    out
}

#[cfg(test)]
pub(crate) fn install_default(host: JsHost) {
    // 单元测试夹具:新宿主默认"脚本一律已授权"(helix-js 的单测直接 eval 脚本验
    // API 机制,它们没有 manifest)。**在宿主创建时**设,而不是每次 init() ——
    // 否则权限用例调 reset_for_test() 清掉之后,下一次 init() 又把它打开。
    // 集成测试走真实路径(那边没有 cfg(test))。
    #[cfg(test)]
    {
        host.permissions.borrow_mut().trust_all = true;
    }
    DEFAULT_HOST.with(|h| *h.borrow_mut() = Some(Box::new(host)));
}

/// **接管**已有宿主(若有) —— `Application` 优先用它,而不是新建一个引擎。
///
/// 为什么必要:集成测试每个用例都构造一个 `Application`。若每次新建引擎,
/// ①同线程会先后出现多份引擎(而注册表/队列**仍是进程级** ⇒ 拿不到任何隔离,
/// 只是白花内存与注册开销,并让"旧引擎的 JsValue 被新引擎调用"成为可能),
/// ②之前每线程一份、复用的行为被破坏。接管后:**一个线程永远只有一份引擎**。
#[cfg(test)]
pub fn take_existing() -> Option<Box<JsHost>> {
    DEFAULT_HOST.with(|cell| cell.borrow_mut().take())
}

/// 把宿主**停放**回默认槽(供下个 `Application` 接管)。
///
/// 槽已被占(罕见:同线程两个 Application 同时存在)或宿主不可停放时,**遗忘而不 drop** ——
/// 与模块根本不变式一致:引擎永不可 drop。
#[cfg(test)]
pub fn park_or_forget(host: Box<JsHost>) {
    let slot = DEFAULT_HOST.with(|cell| cell.borrow_mut().take());
    match slot {
        None => DEFAULT_HOST.with(|cell| *cell.borrow_mut() = Some(host)),
        Some(existing) => {
            DEFAULT_HOST.with(|cell| *cell.borrow_mut() = Some(existing));
            std::mem::forget(host);
        }
    }
}

/// JS 的**泵入口**(Phase D-2):全部要求 `&mut JsHost`。
///
/// 关键性质:这些方法拿的是**独占借用**。同一个宿主在同一棵 Rust 调用树里
/// 只需两次就会撞上借用检查器 ⇒ “JS 回调里再调一次 `render_component`”
/// 不再是一个运行期 panic(借用冲突),而是**编译不过**。
/// 反例见 `helix-term/src/compositor.rs` 的 `Context::with_js` 文档。
/// **原生回调路径**：从引擎取回宿主状态。
///
/// 引擎里没有状态 = 有人绕过了 `JsHost::new` 自己建 `Context` —— 明确 panic 并说清原因
/// （静默返回默认值会让"状态丢失"变成难查的 bug）。
pub fn host_state(ctx: &Context) -> &HostState {
    ctx.get_data::<Rc<HostState>>()
        .map(Rc::as_ref)
        .expect("宿主状态缺失：Context 必须由 JsHost::new 创建（它负责 insert_data）")
}

/// 从引擎取回宿主持有的一份 `Rc<HostState>`（可在继续可变借用 `Context` 前持有）。
pub fn host_state_rc(ctx: &Context) -> Rc<HostState> {
    ctx.get_data::<Rc<HostState>>()
        .cloned()
        .expect("宿主状态缺失：Context 必须由 JsHost::new 创建（它负责 insert_data）")
}

/// 取宿主上按类型保存的会话级扩展对象（不存在则 `Default::default()`）。
/// 供 `helix-term` 这类外层 crate 把其自有状态挂到会话而不是进程级静态。
pub fn with_extension<T: 'static + Default, R>(st: &HostState, f: impl FnOnce(&mut T) -> R) -> R {
    let mut ext = st.extensions.borrow_mut();
    let slot = ext
        .entry(std::any::TypeId::of::<T>())
        .or_insert_with(|| Box::new(T::default()));
    f(slot
        .downcast_mut::<T>()
        .expect("host extension type mismatch"))
}

impl JsHost {
    /// 显式路径：宿主状态（`&HostState` 足够，字段内部都是 `RefCell`/`Cell`）。
    pub fn state(&self) -> &HostState {
        &self.state
    }

    /// 状态的 `Rc`(**L4-③ 的捕获点**):UI 闭包/渲染上下文在**创建时**克隆一份,
    /// 之后用显式访问器 `fn xxx(&HostState, …)`,不再摸隐式宿主。
    pub fn state_rc(&self) -> &Rc<HostState> {
        &self.state
    }

    /// 在 `self` 上执行 `f`，闭包拿到本宿主的 `&HostState`（不依赖任何线程级活动指针）。
    fn pump<R>(&mut self, f: impl FnOnce(&HostState) -> R) -> R {
        f(self.state())
    }

    /// 泵入口·运行插件命令(`helix.register_command` 注册的命令)
    pub fn run_command(
        &mut self,
        name: &str,
        ctx: &crate::types::CommandContext,
    ) -> anyhow::Result<bool> {
        self.pump(|st| crate::commands::run_command(st, name, ctx))
    }

    /// 泵入口·兑现已就绪的 Promise 续体(`.then`/`.catch`)
    pub fn pump_jobs(&mut self) -> anyhow::Result<()> {
        self.pump(crate::shell::pump_jobs_in)
    }

    /// 泵入口·通知型事件(save / buffer-open / mode-change / theme-change …)
    pub fn emit_event(
        &mut self,
        name: &str,
        ctx: &crate::types::CommandContext,
        extra: Option<&str>,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::emit_event_in(st, name, ctx, extra))
    }

    /// 泵入口·`cwd-change`（工作目录**真的**变了；见 `apply_directory_change`）
    pub fn emit_cwd_change(
        &mut self,
        ctx: &crate::types::CommandContext,
        prev: Option<&std::path::Path>,
        cwd: &std::path::Path,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::emit_cwd_change_in(st, ctx, prev, cwd))
    }

    /// 泵入口·`doc-change`(带防抖窗口内合并的范围)
    pub fn emit_doc_change(
        &mut self,
        ctx: &crate::types::CommandContext,
        changes: &[crate::types::DocChange],
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::emit_doc_change_in(st, ctx, changes))
    }

    /// 泵入口·`doc-change` 的**逐文档**版(显式带 doc id;后台 buffer 变更用)
    pub fn emit_doc_change_for(
        &mut self,
        ctx: &crate::types::CommandContext,
        doc_id: u64,
        changes: &[crate::types::DocChange],
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::emit_doc_change_for_in(st, ctx, doc_id, changes))
    }

    /// 泵入口·`startup`;`ctx` 是**启动后的当前 buffer**(处理器据此判断"有没有打开文件")
    pub fn emit_startup(
        &mut self,
        ctx: &crate::types::CommandContext,
        open_paths: usize,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::emit_startup_in(st, ctx, open_paths))
    }

    /// 泵入口·`layout-change`;`kind` 是变更种类(`None` = 不携带)。
    ///
    /// 谁在用:**批量投递模式**的边界(`Compositor::flush_layout_change`,那里有 `cx.js`)。
    /// 默认的**逐点**模式不用它 —— 变更点在 27 个布局原语里,拿不到宿主 ⇒ 走隐式解析
    /// (见 `with_host_ref` 的分类文档)。
    pub fn emit_layout_change(&mut self, kind: Option<&'static str>) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::emit_layout_change_kind_in(st, kind))
    }

    /// 泵入口·渲染组件(返回 `Content`)
    ///
    /// # 重入为什么是**编译错**(D-4 的反例)
    ///
    /// 泵入口拿的是 `&mut JsHost`。JS 回调运行期间,引擎是从**同一个宿主**里借出去的
    /// (`RefCell` 借用守卫),所以回调再想进一次宿主、就得再要一份 `&mut JsHost` ——
    /// 而那份宿主正处于排他借用中。下面把“回调体”建模成一个必须与入口**同时存在**的闭包
    /// (而不是“入口返回后再调一次”—— 那种是先后调用,本来就没问题):
    ///
    /// ```compile_fail,E0501
    /// use helix_js::host::JsHost;
    ///
    /// /// 模型:一个“会回到回调里”的泵入口(实际形态就是 `host.*` 泵方法:
    /// /// 宿主被排他借走,回调由宿主自己调用)。
    /// fn js_entry(host: &mut JsHost, callback: &dyn Fn()) {
    ///     let _ = host;
    ///     callback();
    /// }
    ///
    /// fn from_js_callback(host: &mut JsHost) {
    ///     js_entry(host, &|| {
    ///         // 这里就是“JS 回调内部”:手上只有引擎借用,没有宿主。
    ///         // 再进一次 ⇒ 与外面那份排他借用冲突。
    ///         js_entry(host, &|| {});
    ///     });
    /// }
    /// ```
    ///
    /// 语言上的要点:**归属**的两种写法差别很大 —— “先 `render_component` 拿返回值、
    /// 再调一次”是合法的(借用已结束),而“在本次入口还在跑的时候再进一次”不合法。
    /// 后者就是重入,而这里用借用检查器挡住了它。
    ///
    /// 边界(不夸大):两条**旧的自由函数**(`helix_js::render_component` 等)走的是
    /// 那层隐式宿主解析,重入仍会在运行期报“engine used again while already borrowed”。
    /// 它们的存在理由是 D-3 那三类“拿不到 `cx`”的调用点;新代码应当走 `host.*` 泵方法。
    ///
    /// 对照:纯**查询**入口(`has_component_render`/`command_names`/`input_has_state`)
    /// 不拿宿主也不执行 JS,从回调里调它们合法、也不该被收进来。
    pub fn render_component(
        &mut self,
        id: u64,
        width: u16,
        height: u16,
        focus: Option<&str>,
    ) -> anyhow::Result<crate::types::Content> {
        self.pump(|st| crate::popup::render_component(st, id, width, height, focus))
    }

    /// 泵入口·带输入签名缓存的组件渲染
    pub fn render_component_cached(
        &mut self,
        id: u64,
        width: u16,
        height: u16,
        focus: Option<&str>,
        sig: &str,
    ) -> anyhow::Result<crate::types::Content> {
        self.pump(|st| crate::popup::render_component_cached(st, id, width, height, focus, sig))
    }

    /// 泵入口·渲染弹窗
    pub fn render_popup(
        &mut self,
        id: u64,
        width: u16,
        height: u16,
        focus: Option<&str>,
    ) -> anyhow::Result<crate::types::Content> {
        self.pump(|st| crate::popup::render_popup(st, id, width, height, focus))
    }

    /// 泵入口·把按键送给节点回调(`onKey`)
    pub fn dispatch_input_key(
        &mut self,
        popup_id: u64,
        node_id: &str,
        key: &str,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::input::dispatch_input_key(st, popup_id, node_id, key))
    }

    /// 泵入口·把粘贴文本送给节点回调
    pub fn dispatch_input_paste(
        &mut self,
        popup_id: u64,
        node_id: &str,
        text: &str,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::input::dispatch_input_paste(st, popup_id, node_id, text))
    }

    /// 泵入口·把节点事件(`onPress`/`onChange`)送给回调
    pub fn dispatch_node_event(
        &mut self,
        view_id: u64,
        node_id: &str,
        key: Option<&str>,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::dispatch_node_event(st, view_id, node_id, key))
    }

    /// 泵入口·弹窗/面板节点按键(`onKey` + 节点路由),返回插件决定
    pub fn popup_key(
        &mut self,
        id: u64,
        key: &crate::types::PluginKey,
        ctx: &crate::types::CommandContext,
    ) -> anyhow::Result<crate::types::PopupKeyResult> {
        self.pump(|st| crate::popup::popup_key(st, id, key, ctx))
    }

    /// 泵入口·组件节点上的鼠标/输入事件;返回 true = 插件消费了该事件
    pub fn emit_component_event(&mut self, id: u64, kind: &str, x: u16, y: u16) -> bool {
        self.pump(|st| crate::commands::emit_component_event(st, id, kind, x, y))
    }

    /// 泵入口·终端尺寸通知(`term-resize`)
    pub fn emit_term_resize(&mut self, pty_id: u64, rows: u16, cols: u16) {
        self.pump(|st| crate::commands::emit_term_resize_in(st, pty_id, rows, cols))
    }

    /// 泵入口·终端标题通知(`term-title`)
    pub fn emit_term_title(&mut self, pty_id: u64, title: &str) {
        self.pump(|st| crate::commands::emit_term_title_in(st, pty_id, title))
    }

    /// 泵入口·终端开门通知(`term-open`)
    pub fn emit_term_open(&mut self, pty_id: u64, cmd: &str) {
        self.pump(|st| crate::commands::emit_term_open_in(st, pty_id, cmd))
    }

    /// 泵入口·兑现 term 事件(worker 回投)对应的 Promise
    pub fn resolve_term_event(
        &mut self,
        id: u64,
        event: crate::types::TermEvent,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::shell::resolve_term_event(st, id, event))
    }

    /// 泵入口·兑现异步 fs 事件对应的 Promise
    pub fn resolve_async_event(
        &mut self,
        id: u64,
        event: crate::types::AsyncEvent,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::shell::resolve_async_event(st, id, event))
    }

    /// 泵入口·兑现 LSP 请求对应的 Promise
    pub fn resolve_lsp(
        &mut self,
        id: u64,
        result: Result<Option<String>, String>,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::lsp::resolve_lsp(st, id, result))
    }

    /// 泵入口·按**源码**加载脚本(启动引导 `init.js` 用)
    ///
    /// 边界说明:JS 侧的 `helix.load(name)`(插件依赖解析)走的是 `load_script_checked`,
    /// 它**不能**收宿主 —— 它是在引擎已借出、正在执行 JS 的时候被调用的(那正是
    /// "重入拿不到 `&mut JsHost`"的设计后果)。所以宿主显式只覆盖**Rust 侧**的加载入口。
    pub fn load_script(&mut self, src: &str) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::load_script_named(st, "<anon>", src))
    }

    /// 泵入口·按**名字**加载脚本(名字用于报错定位与热重载记录)
    pub fn load_script_named(&mut self, name: &str, src: &str) -> anyhow::Result<()> {
        // ⚠ 这里**不要**在 pump 内部再借一次宿主：`load_script_named` 已经在
        // `pump` 的 `&mut HostState` 借用里，`try_with_messages` 会撞
        // "already borrowed" **panic** ⇒ 整个 init.js 起不来（所有插件全灭，实测）。
        // 需要"加载失败可见"的话，改成把错误累积在 `pump` 的返回值里、由调用方显示。
        self.pump(|st| crate::commands::load_script_named(st, name, src))
    }

    /// 泵入口·`pane-mode-change`(平级模式切换;与 `helix.pane_mode.*` 快照同一来源)
    pub fn emit_pane_mode_change(&mut self, mode: &str) {
        self.pump(|st| crate::commands::emit_pane_mode_change_in(st, mode));
    }

    /// 泵入口·内容协议事件（Phase C）。
    pub fn emit_content_event(
        &mut self,
        name: &str,
        ctx: &crate::types::CommandContext,
        data: crate::types::ContentEventData,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::commands::emit_content_event_in(st, name, ctx, data))
    }

    /// 泵入口·缓冲区行图标(`helix.set_bufferline_icon`;返回值给渲染用)
    pub fn bufferline_icon(&mut self, path: Option<&str>) -> Option<String> {
        self.pump(|st| crate::popup::bufferline_icon(st, path))
    }

    /// 泵入口·光标移动事件(`cursor-move`)
    pub fn emit_cursor_move(&mut self, doc_id: u64, row: usize, col: usize, mode: &str) -> bool {
        self.pump(|st| crate::cursor::emit_cursor_move(st, doc_id, row, col, mode))
    }

    /// 泵入口·选区变化事件(`selection-change`)
    pub fn emit_selection_change(
        &mut self,
        doc_id: u64,
        count: usize,
        primary_row: usize,
        primary_col: usize,
    ) -> bool {
        self.pump(|st| {
            crate::cursor::emit_selection_change_in(st, doc_id, count, primary_row, primary_col)
        })
    }

    // ── 快照/配置写入（P4-1：显式宿主；原先只能走 `with_host_ref_or_init`）──
    //
    // 这些都是"宿主持有、调用方写入"的状态。Application 明明已经拿着宿主，却绕道
    // 线程局部指针去写 —— 显式方法让所有权在类型上可见。

    pub fn cache_buffers(&mut self, json: &str) {
        crate::state::cache_buffers(self.state(), json);
    }

    /// 每帧推窗口（View）快照（`helix.window.*` 与对象关系读取）
    pub fn cache_windows(&mut self, json: &str) {
        crate::state::cache_windows(self.state(), json);
    }

    /// 启动时推一次原生命令元数据（`helix.command.list/get` 读取）。
    pub fn cache_native_commands(&mut self, json: &str) {
        crate::state::cache_native_commands(self.state(), json);
    }

    /// 取走待执行的原生命令（Application 在命令边界调用）。
    pub fn take_native_commands(&self) -> Vec<NativeCommandReq> {
        std::mem::take(&mut *self.native_command_queue.borrow_mut())
    }

    /// 取走待应用的运行时选项写入。
    pub fn take_option_writes(&self) -> Vec<crate::types::SetOptionReq> {
        std::mem::take(&mut *self.option_writes.borrow_mut())
    }

    /// 当前所有运行时语言服务器注册（持久；Application 用来重放/同步）。
    pub fn runtime_servers(&self) -> Vec<crate::types::RuntimeServerReq> {
        self.runtime_servers.borrow().clone()
    }

    /// 注册/注销后置脏；Application 每帧检查一次。
    pub fn take_lsp_servers_dirty(&self) -> bool {
        self.lsp_servers_dirty.replace(false)
    }

    /// 推 `editor` 段配置的 JSON 快照（启动 / config-reload / set_option 后）。
    pub fn cache_config(&mut self, json: &str) {
        *self.config_snapshot.borrow_mut() = json.to_string();
    }

    /// 推 `editor.*` 来源快照；配置重新加载会清空上次的运行期覆盖标记。
    pub fn cache_option_sources(&mut self, json: &str) {
        *self.option_sources.borrow_mut() = json.to_string();
        self.runtime_option_overrides.borrow_mut().clear();
    }

    /// Push the `editor.*` schema/default/startup snapshot for the unified settings registry.
    pub fn cache_option_schemas(&mut self, json: &str) {
        *self.option_schemas.borrow_mut() = json.to_string();
    }

    /// 标记 `helix.set_option` 写入的路径为 runtime 来源。
    pub fn mark_runtime_option(&mut self, path: &str) {
        let normalized = if path.starts_with("editor.") || path == "editor" {
            path.to_string()
        } else {
            format!("editor.{path}")
        };
        self.runtime_option_overrides
            .borrow_mut()
            .insert(normalized);
    }

    /// `:js <expr>` —— 在**这个宿主**的引擎里求值并返回字符串结果。
    ///
    /// 只在命令/事件边界调用（引擎不能已经借出）；对象结果用 `toString`
    /// （要 JSON 就自己写 `JSON.stringify(...)`）。
    pub fn eval(&mut self, expr: &str) -> Result<String, String> {
        let mut engine = self.engine.borrow_mut();
        let value = engine
            .eval(boa_engine::Source::from_bytes(expr))
            .map_err(|e| format!("{e}"))?;
        value
            .to_string(&mut engine)
            .map(|s| s.to_std_string_escaped())
            .map_err(|e| format!("{e}"))
    }

    /// 启动、config reload、插件 MapKey 后推核心 keymap 快照。
    pub fn cache_keymaps(&mut self, json: &str) {
        crate::state::cache_keymaps(self.state(), json);
    }

    /// 每帧推折叠快照（`helix.fold.list()` 的读取口）
    pub fn cache_folds(&mut self, json: &str) {
        crate::state::cache_folds(self.state(), json);
    }

    /// 每帧推"布局用的折叠快照"（`helix.layout.get/save` 并进布局 JSON）
    pub fn cache_layout_folds(&mut self, json: &str) {
        crate::state::cache_layout_folds(self.state(), json);
    }

    pub fn cache_diagnostics(&mut self, json: &str) {
        crate::state::cache_diagnostics(self.state(), json);
    }

    /// 快照兴趣位（查询，不需要 `&mut`，为对称起见放在宿主方法里）
    pub fn snapshot_wanted(&self, kind: crate::state::SnapshotKind) -> bool {
        crate::state::snapshot_wanted_in(self.state(), kind)
    }

    pub fn set_plugin_roots(&mut self, roots: Vec<std::path::PathBuf>) {
        crate::state::set_plugin_roots(self.state(), roots);
    }

    pub fn set_layouts_dir(&mut self, dir: std::path::PathBuf) {
        crate::state::set_layouts_dir(self.state(), dir);
    }

    pub fn set_config_dir(&mut self, dir: std::path::PathBuf) {
        crate::state::set_config_dir(self.state(), dir);
    }

    pub fn set_editor_version(&mut self, version: &str) {
        set_editor_version_in(self.state(), version);
    }

    pub fn set_runtime_dirs(&mut self, dirs: Vec<std::path::PathBuf>) {
        crate::state::set_runtime_dirs(self.state(), dirs);
    }

    /// 写入用户 `[plugins]` 覆盖(config load / `:config-reload` 时由 helix-term 调)。
    pub fn cache_plugin_overrides(&self, json: &str) {
        crate::state::cache_plugin_overrides(self.state(), json);
    }

    /// 某个插件声明的配置 schema（未声明 ⇒ None）。
    pub fn plugin_config_schema(&self, name: &str) -> Option<serde_json::Value> {
        crate::config_schemas(self.state())
            .into_iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, json)| serde_json::from_str(&json).ok())
    }

    /// 合并后的当前值（`configs` 缓存）。
    pub fn plugin_config_value(&self, plugin: &str, key: &str) -> Option<serde_json::Value> {
        let cfg: serde_json::Value =
            serde_json::from_str(&crate::state::configs_json(self.state())).ok()?;
        cfg.get(plugin)?.get(key).cloned()
    }

    /// 运行时写一个插件配置：合并进用户覆盖并立即重建合并缓存。
    /// 只影响当前进程；`config.toml` / `init.js` 未被修改。
    pub fn set_plugin_config(
        &self,
        plugin: &str,
        key: &str,
        value: serde_json::Value,
    ) -> Result<(), String> {
        let schema = self
            .plugin_config_schema(plugin)
            .ok_or_else(|| format!("没有插件配置 {plugin}"))?;
        let field = schema
            .get(key)
            .and_then(|v| v.as_object())
            .ok_or_else(|| format!("没有插件配置 {plugin}.{key}"))?;
        let ftype = field
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("string");
        crate::config::validate_field(ftype, field, &value)?;

        let raw = crate::state::plugin_overrides_json(self.state());
        let mut all: serde_json::Value =
            serde_json::from_str(&raw).unwrap_or_else(|_| serde_json::json!({}));
        if !all.is_object() {
            all = serde_json::json!({});
        }
        let obj = all.as_object_mut().expect("object");
        let entry = obj
            .entry(plugin.to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !entry.is_object() {
            *entry = serde_json::json!({});
        }
        entry
            .as_object_mut()
            .expect("object")
            .insert(key.to_string(), value);
        crate::state::cache_plugin_overrides_keep_runtime(
            self.state(),
            &serde_json::to_string(&all).map_err(|e| e.to_string())?,
        );
        crate::state::mark_runtime_plugin_override(self.state(), plugin, key);
        self.refresh_plugin_configs();
        Ok(())
    }

    /// 按 schema + 本宿主的用户覆盖重建合并缓存,返回校验/告警(并写回缓存)。
    /// 插件 load/reload 之后必须调一次:define_config 只在脚本执行时注册 schema。
    pub fn refresh_plugin_configs(&self) -> Vec<String> {
        crate::config::rebuild_and_cache(self.state())
    }

    /// 纯计算:合并结果(不写缓存)
    pub fn rebuild_configs(&self) -> (String, Vec<String>) {
        crate::config::rebuild_configs(self.state())
    }

    /// 预置 schema(测试 / 无脚本场景用;插件正常走 `helix.define_config`)
    pub fn seed_config_schema(&self, name: &str, json: &str) {
        crate::state::seed_config_schema(self.state(), name, json);
    }

    pub fn take_lsp_requests(&mut self) -> Vec<crate::lsp::LspRequest> {
        crate::lsp::take_lsp_requests(self.state())
    }

    /// 泵入口·热重载:重跑已加载的全部脚本(`:plugin-reload` / `:plugin reload`)
    pub fn reload_all(&mut self) -> anyhow::Result<()> {
        self.pump(crate::commands::reload_all)
    }

    // 注意:这里**没有** `picker_invoke_action` 的泵版本。
    // Picker 的 action 回调契约(`ui::picker::Picker::new` 的闭包)只给 `&mut Context`,**不带宿主**;
    // preview/onKey 的契约才带 `js: Option<&mut JsHost>`。所以 action 只能走自由函数
    // `crate::picker::invoke_action`(隐式解析宿主),这不是遗漏而是契约形状决定的。
    // 原有一个同名的泵方法从未被接线(2026-10-17 收尾体检发现并删除)。

    /// 泵入口·picker preview 回调(`define` 的 preview → `{path, line}`)
    pub fn picker_invoke_preview(
        &mut self,
        source: &str,
        payload: &[String],
    ) -> Option<(String, usize)> {
        self.pump(|st| crate::picker::invoke_preview(st, source, payload))
    }

    /// 泵入口·picker `onKey` 钩子;返回 true = 插件消费了该键
    #[allow(clippy::too_many_arguments)]
    pub fn picker_key_hook(
        &mut self,
        source: &str,
        key: &str,
        ctrl: bool,
        alt: bool,
        shift: bool,
        query: &str,
        selected: i64,
    ) -> bool {
        self.pump(|st| {
            crate::picker::picker_key_hook_in(st, source, key, ctrl, alt, shift, query, selected)
        })
    }

    /// 泵入口·把 `helix.server.rows` 的行数据回投给 JS 回调
    pub fn deliver_server_rows(
        &mut self,
        id: u64,
        rows: Vec<crate::types::HelixServersSnapshot>,
    ) -> anyhow::Result<()> {
        self.pump(|st| crate::server_rows::deliver_in(st, id, rows))
    }

    /// 泵入口·兑现 fs-watcher 事件对应的 JS 回调(`watch::resolve_watch_events`)
    pub fn resolve_watch_events(&mut self) -> anyhow::Result<()> {
        self.pump(crate::watch::resolve_watch_events_in)
    }

    /// 泵入口·兑现 server 后台任务事件对应的 JS 回调(`server_tasks::resolve_events`)
    pub fn resolve_server_task_events(&mut self) -> anyhow::Result<()> {
        self.pump(crate::server_tasks::resolve_events_in)
    }

    /// 泵入口·状态栏插件钩子(`helix.set_statusline`)
    pub fn statusline_parts(
        &mut self,
        ctx: &crate::types::StatuslineCtx,
    ) -> Option<Vec<crate::types::StatuslinePart>> {
        self.pump(|st| crate::popup::statusline_parts(st, ctx))
    }
}

/// 测试兜底：没有宿主时先 `crate::init()`，再把测试默认宿主的 `HostState`
/// 交给显式访问器。生产代码不经过这里，而是直接传 `&HostState` / `host_state(ctx)`。
#[cfg(test)]
pub(crate) fn with_state_or_init<T>(f: impl FnOnce(&HostState) -> T) -> T {
    with_host_ref_or_init(|h| f(h.state()))
}

/// 测试兜底：取测试默认宿主的 `HostState`（只编译进测试构建）。
/// 生产路径需要状态时从 `JsHost` / `Editor` 会话扩展槽捕获 `Rc<HostState>`。
#[cfg(test)]
pub fn state_handle() -> Option<Rc<HostState>> {
    try_with_host_ref(|h| Rc::clone(h.state_rc()))
}

/// 测试兜底：没有宿主时先 `init()` 再取默认宿主状态（只编译进测试构建）。
/// 生产路径显式持有宿主，不再走隐式解析。
#[cfg(test)]
pub fn state_handle_or_init() -> Rc<HostState> {
    with_host_ref_or_init(|h| Rc::clone(h.state_rc()))
}

#[cfg(test)]
pub(crate) fn current_state_rc() -> Rc<HostState> {
    with_host_ref_or_init(|h| Rc::clone(h.state_rc()))
}

#[cfg(test)]
pub(crate) fn with_host_ref_or_init<T>(f: impl FnOnce(&JsHost) -> T) -> T {
    if try_with_host_ref(|_| ()).is_none() {
        crate::init();
    }
    with_host_ref(f)
}

/// 与 [`with_host_ref`] 相同,但**没有宿主时返回 `None`**(而不是 panic)。
///
/// 给**查询类**入口用:它们被放在每帧路径上,**不得**为了回答一个布尔而顺手建宿主
/// (`crate::init()` 在没有宿主时会 `install_default(JsHost::new())` —— 整个 boa 引擎)。
#[cfg(test)]
pub(crate) fn try_with_host_ref<T>(f: impl FnOnce(&JsHost) -> T) -> Option<T> {
    DEFAULT_HOST.with(|cell| cell.borrow().as_deref().map(f))
}

/// 同 [`with_messages`],但无宿主时给 `None`(仅测试兜底路径)。
#[cfg(test)]
pub(crate) fn try_with_messages<T>(f: impl FnOnce(&mut Vec<String>) -> T) -> Option<T> {
    try_with_host_ref(|h| f(&mut h.messages.borrow_mut()))
}

/// **唯一的 legacy 隐式宿主解析**(Phase D 的**分类结论**;2026-10-16 全量核对过一遍)。
///
/// 现状:helix-term 侧 **35 个"会执行 JS"的入口全部有宿主显式形态**
/// (`JsHost::*` 泵方法,见上面的 `impl JsHost`)。仍然走这条隐式路径的只剩两类:
///
/// 1. **结构上拿不到宿主 / 为保真度而有意保留**(不是待办 —— 每条都写明"为什么"):
///    * `Compositor::sync_layout_cache` → `layout-change`:**为了逐点语义而故意**保留 ——
///      它挂在 27 个布局原语里,攒到帧首再发会让"同一批变更的多条事件都在最终布局上观察",
///      依赖变更点当时状态的插件会看到不一致的中间态(2026-10-16 因此改回逐点发);
///    * `plugin_terminal::feed` → `term-title`:调用方是 `job::dispatch_blocking` 的
///      **`Send` 闭包**(`&mut JsHost` 是 `!Send`);
///    * `picker::invoke_preview`(`ui/js_picker.rs`):preview 闭包的签名只给 `&Editor`;
///    * `completion_kind_icon` / `render_completion_row`(`ui/completion.rs`):在
///      `PickerColumn::format` 这个**格式化闭包**里被调,闭包存在 picker 里、比 `cx` 活得久;
///    * JS 侧 `helix.load(name)`:它在引擎**已经借出**时被调用 —— 正是"重入拿不到
///      `&mut JsHost`"这件事本身(即 D-4 反例的现实版本)。
/// 2. **不执行 JS,拿宿主只为定位队列/快照**:
///    * 状态读写:`take_*` / `set_viewport` / `set_picker_state` / `cache_*` /
///      `theme_overrides` / `set_layout_change_kind`(已删)/ `reset_theme` …;
///    * 纯查询:`has_handlers` / `has_component_render` / `input_has_state` /
///      `command_names` / `popup_exists` / `panel_has_onkey` …(走 `try_with_host_ref`:
///      无宿主 ⇒ **不建**宿主、给默认值);
///    * 通道/worker:`server_tasks::push_event` / `watch::push_watch_event` / `drain_*`(跨线程);
///    * 宿主生命周期:`set_active` / `clear_active` / `take_existing` / `park_or_forget`。
///
/// 换句话说:这条路的名字就是"**跨线程通道 / Send 闭包 / 比 cx 活得久的闭包专用**",
/// 而不是"新代码的顺手通道"。需要排他性证明的新代码应调 `JsHost::*` 泵方法。
/// 按**只读**方式访问当前宿主(不改所有权)。
#[cfg(test)]
pub(crate) fn with_host_ref<T>(f: impl FnOnce(&JsHost) -> T) -> T {
    DEFAULT_HOST.with(|cell| match cell.borrow().as_deref() {
        Some(host) => f(host),
        None => panic!("helix-js: host not registered — call init() first"),
    })
}

/// 从 **helix-term 侧**入队一条要上状态栏的消息(与插件 `helix.echo` 同一个队列,
/// 由下个命令/事件边界 drain)。
///
/// 为什么需要一个公开入口:宿主显式的边界代码(如 `Compositor::flush_layout_change`
/// 发现"处理器反复改布局"要丢弃事件)**必须让失败可见** —— 只 `log::warn!` 等于静默
/// (本仓已有一次实证:静默的失败浪费了好几轮)。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn push_message(msg: impl Into<String>) {
    with_host_ref(|h| push_message_in(h.state(), msg));
}

/// 显式会话版本：入队一条状态栏消息。
pub fn push_message_in(st: &HostState, msg: impl Into<String>) {
    with_messages_for(st, |v| v.push(msg.into()));
}

/// echo 消息队列的访问器(**按宿主**隔离)。入队 / 取走都走它。
/// 同 `with_messages`，但**指定宿主**（核心弹窗的回调/关闭要走它 —— 隐式解析在
/// 多宿主下是另一条队列，实测表现是"echo 了但状态栏是空的"）。
pub(crate) fn with_messages_for<T>(st: &HostState, f: impl FnOnce(&mut Vec<String>) -> T) -> T {
    f(&mut st.messages.borrow_mut())
}

/// 加载缓存的访问器(**按宿主**隔离)。
///
/// `helix.load` 按**脚本名**命中这个缓存,而且**换根不会失效** ⇒ 它必须是每宿主一份:
/// 否则同一线程上先跑的测试会把属于**另一个引擎**的 export 留给后面的测试(T5-b1 的由来)。
/// 显式会话版本：加载缓存的访问器。
pub(crate) fn with_script_exports_in<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<String, JsValue>) -> T,
) -> T {
    f(&mut st.exports.borrow_mut())
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub(crate) fn with_script_exports<T>(f: impl FnOnce(&mut HashMap<String, JsValue>) -> T) -> T {
    with_host_ref(|h| with_script_exports_in(h.state(), f))
}

/// 显式会话版本：已加载脚本清单的访问器。
pub(crate) fn with_loaded_scripts_in<T>(
    st: &HostState,
    f: impl FnOnce(&mut Vec<(String, String)>) -> T,
) -> T {
    f(&mut st.loaded_scripts.borrow_mut())
}

/// 已加载脚本清单的访问器(**按宿主**隔离)
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub(crate) fn with_loaded_scripts<T>(f: impl FnOnce(&mut Vec<(String, String)>) -> T) -> T {
    with_host_ref(|h| with_loaded_scripts_in(h.state(), f))
}

/// 当前宿主 key;**没有宿主 ⇒ None**(不进 init、不改状态)。
///
/// 宿主线程一定有宿主(Application::new 里 `set_active`),worker / 纯单测线程可能没有。
#[cfg(test)]
pub(crate) fn try_current_host_key() -> Option<u64> {
    DEFAULT_HOST.with(|cell| {
        cell.borrow()
            .as_deref()
            .map(|host| host as *const JsHost as u64)
    })
}

/// 当前宿主的**稳定标识**(宿主永不 drop ⇒ 地址稳定且不会被复用)。
#[cfg(test)]
pub(crate) fn current_host_key() -> u64 {
    DEFAULT_HOST.with(|cell| match cell.borrow().as_deref() {
        Some(host) => host as *const JsHost as u64,
        None => panic!("helix-js: host not registered — call init() first"),
    })
}

/// 仅测试兜底路径：当前线程是否有宿主。
#[cfg(test)]
pub fn engine_exists() -> bool {
    DEFAULT_HOST.with(|h| h.borrow().is_some())
}

/// 借出**指定宿主**的引擎执行 `f`;**同一线程重入会得到指名道姓的报错**。
///
/// 排他靠 `HostState.engine` 的 `RefCell` 借用守卫(`try_borrow_mut`),而不是"把引擎取出宿主槽":
/// 引擎始终留在宿主里 ⇒ 没有"借出期间槽为空"的中间态,也不需要 `Owner`/`put_engine` 判定
/// "该归还给谁";而重入仍是**运行时可识别**的(借用冲突 ⇒ 下面这条 panic 直指调用点)。
#[track_caller]
pub(crate) fn with_engine_in<T>(st: &HostState, f: impl FnOnce(&mut Context) -> T) -> T {
    let out = match st.engine.try_borrow_mut() {
        Ok(mut engine) => f(&mut engine),
        Err(_) => panic!(
            "helix-js: engine used again while already borrowed \
             (同一线程在 JS 调用树内重入;见 commands.rs 里 helix.load 的注释)"
        ),
    };
    // 引擎借用已释放：runtime 现在执行命令体排出的效果（起 worker / 回灌事件）。
    crate::session_runtime::run_pending_effects(st);
    out
}

/// 旧隐式入口（测试用）；生产用 [`with_engine_in`]。
#[cfg(test)]
#[track_caller]
pub(crate) fn with_engine<T>(f: impl FnOnce(&mut Context) -> T) -> T {
    with_host_ref(|host| with_engine_in(host.state(), f))
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn eval_active(expr: &str) -> Result<String, String> {
    with_engine(|engine| {
        let value = engine
            .eval(boa_engine::Source::from_bytes(expr))
            .map_err(|e| format!("{e}"))?;
        value
            .to_string(engine)
            .map(|s| s.to_std_string_escaped())
            .map_err(|e| format!("{e}"))
    })
}

// ── 测试专用访问器 ────────────────────────────────────────────────
/// 测试专用:把默认宿主**摘掉**(模拟"未注册")。用 `forget` 而不是丢弃 ——
/// 直接 `= None` 会析构 `Box<JsHost>` ⇒ 触发"drop 已用过的引擎"那条破坏堆的路径。
#[cfg(test)]
pub(crate) fn clear_host_for_test() {
    DEFAULT_HOST.with(|cell| {
        if let Some(host) = cell.borrow_mut().take() {
            std::mem::forget(host);
        }
    });
}

#[cfg(test)]
mod engine_ownership_tests {
    use super::*;
    use boa_engine::Source;

    /// 引擎是**宿主持有的同一份**:跨多次借用状态不丢(注册的命令还在),且宿主身份不变。
    ///
    /// (改自 `engine_slot_is_owned_and_reusable`:那时靠"取出引擎"来证明所有权/可复用,
    /// 现在引擎是普通 `RefCell<Context>` 字段 ⇒ 用**身份 + 状态延续**来钉同一件事。)
    #[test]
    fn engine_stays_in_host_across_borrows() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        let key_before = current_host_key();
        crate::load_script(r#"helix.register_command("survives-reborrow", () => {});"#)
            .expect("注册一个命令用做“引擎身份”的标记");

        assert!(
            crate::command_names()
                .iter()
                .any(|n| n == "survives-reborrow"),
            "跨借用后注册表应仍在(否则引擎被换掉了)"
        );
        assert_eq!(current_host_key(), key_before, "宿主身份不得变");
        with_engine(|e| {
            let v = e.eval(Source::from_bytes("typeof helix")).unwrap();
            assert_eq!(v.to_string(e).unwrap().to_std_string_escaped(), "object");
        });
    }

    /// `init()` 幂等:第二次不得重建引擎(重建会把注册命令/事件/键位全清掉)。
    #[test]
    fn init_is_idempotent_and_keeps_registry() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::load_script(r#"helix.register_command("keep-me", () => {});"#).unwrap();
        crate::init(); // 再来一次
        assert!(
            crate::command_names().iter().any(|n| n == "keep-me"),
            "init() 不得重建引擎"
        );
    }

    /// 重入必须**点名**:消息含 "again while already borrowed"。
    #[test]
    fn nested_borrow_is_named_not_opaque() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        let err = std::panic::catch_unwind(|| with_engine(|_| with_engine(|_| {})))
            .expect_err("重入必须报错");
        let msg = err
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        assert!(
            msg.contains("again while already borrowed"),
            "错误信息应点名重入,实得: {msg}"
        );
    }

    /// `f` 里 panic ⇒ 借出的引擎**必须归还**(挡"不用 RAII"的实现)。
    #[test]
    fn engine_returned_after_panic_in_closure() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        let r = std::panic::catch_unwind(|| with_engine(|_| panic!("boom")));
        assert!(r.is_err(), "闭包应当 panic");
        with_engine(|e| assert!(e.eval(Source::from_bytes("1+1")).is_ok()));
    }

    /// **宿主未注册**时任何入口都要明确报错(不是 UB、不是静默 no-op)。
    /// 末尾必须恢复宿主 —— 同进程还有别的测试要用它。
    #[test]
    fn unregistered_host_reports_clearly() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        clear_host_for_test();
        let err =
            std::panic::catch_unwind(|| with_engine(|_| {})).expect_err("未注册宿主时必须报错");
        let msg = err
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        // 恢复:重建宿主,免得后面的测试全挂
        install_default(JsHost::new());
        assert!(
            msg.contains("host not registered"),
            "未注册宿主的信息应点名,实得: {msg}"
        );
    }

    /// **借出期间**调用 `init()` 不得重建宿主:宿主在借出期间**仍然存在**(只是引擎被取走)
    /// ⇒ `init()` 必须幂等早退。
    ///
    /// 这条比 Steps 1 的同名测试更硬:若真去重建,`install_default` 会**替换**旧的
    /// `Box<JsHost>` ⇒ 析构一个**正被借出**的引擎 = 注释里那条破坏堆的路径。
    #[test]
    fn init_while_borrowed_does_not_rebuild_host_engine() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        let key_before = current_host_key();
        with_engine(|_| {
            crate::init(); // 借出期间再调
            assert_eq!(
                current_host_key(),
                key_before,
                "init() 不得在引擎借出期间重建(宿主)"
            );
        });
        with_engine(|e| assert!(e.eval(Source::from_bytes("1+1")).is_ok()));
    }

    /// **两个宿主的引擎互不干扰**(Task 3:隔离性的第一个可测证据)。
    ///
    /// 它同时是「活动宿主句柄」的行为测试:切到新宿主后,旧引擎里的**全局变量**看不见;
    /// 切回来又看得见。
    ///
    /// ⚠️ **边界(实测)**:命令/事件/钩子的注册表(`REGISTRY`/`EVENT_HANDLERS`…)
    /// **仍在进程级**、不随宿主走 ⇒ 今天能断言的隔离只是**引擎级**的。
    /// 第一版测试写成断言「命令隔离」⇒ 当场红 —— 这个红正好把真实边界钉了下来。
    /// 为什么**不再**计划把它们搬进宿主:见模块头「状态所有权地图」。
    #[test]
    fn two_hosts_are_isolated() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        with_engine(|e| {
            e.eval(Source::from_bytes("globalThis.marker = 1;"))
                .unwrap();
        });

        with_host_swapped(JsHost::new(), || {
            with_engine(|e| {
                let v = e
                    .eval(Source::from_bytes("typeof globalThis.marker"))
                    .unwrap();
                assert_eq!(
                    v.to_string(e).unwrap().to_std_string_escaped(),
                    "undefined",
                    "新宿主的引擎里不该有旧宿主的全局变量(引擎级隔离)"
                );
            });
        });

        with_engine(|e| {
            let v = e
                .eval(Source::from_bytes("String(globalThis.marker)"))
                .unwrap();
            assert_eq!(
                v.to_string(e).unwrap().to_std_string_escaped(),
                "1",
                "切回后旧引擎状态应完好"
            );
        });
    }

    /// **负结果记录**:注册表是进程级(不随宿主持有),里面存的是 `JsValue`;Task 2 之后
    /// 同一线程上会先后存在多个引擎,于是"用**新引擎**去调**旧引擎**的 JsValue"是可能的。
    /// 本测试就是那条路径 —— 结论:**boa 容忍它,不会立即崩**。
    ///
    /// 为什么留着它:并发 SIGABRT 排查时,"跨引擎 JsValue"是第一个被怀疑的机制;
    /// 有了这条测试,下次不必再重新推一遍(它同时守住这条路径继续可用)。
    #[test]
    fn cross_engine_jsvalue_is_dangerous() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        // ① 在宿主 A 的引擎里注册命令(REGISTRY 里留下一个属于 A 的 JsValue)
        crate::load_script(r#"helix.register_command("cross-probe", () => helix.echo("x"));"#)
            .unwrap();
        // ② 同一线程换到新宿主 B
        with_host_swapped(JsHost::new(), || {
            // ③ 用 **B 的引擎**去调 **A 的 JsValue**
            let ctx = crate::CommandContext {
                docs: vec![],
                path: None,
                text: String::new(),
                cursor: (0, 0),
                selection: ((0, 0), (0, 0)),
            };
            let r =
                crate::host::with_state_or_init(|st| crate::run_command(st, "cross-probe", &ctx));
            assert!(
                r.is_ok(),
                "跨引擎调用目前是**可用**的(负结果;若某天 boa 收紧,这条会红)"
            );
            let _ = crate::take_messages();
        });
    }

    /// **接管/停放往返后必须是同一个引擎**(这是"一个线程一份引擎"的机制保证)。
    ///
    /// 由来:集成测试每个用例都构造一个 `Application`;若每个都新建引擎,同线程会先后出现多份
    /// 引擎 —— 而注册表**仍是进程级**,多份引擎换不来隔离,只白花内存与注册开销
    /// (哪些状态按宿主、哪些必须进程级:见模块头「状态所有权地图」)。
    #[test]
    fn park_and_take_reuses_the_same_engine() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        with_engine(|e| {
            e.eval(Source::from_bytes("globalThis.reuse_marker = 7;"))
                .unwrap();
        });

        let host = take_existing().expect("init() 之后应有默认宿主可接管");
        assert!(take_existing().is_none(), "接管后槽应为空");

        park_or_forget(host);
        with_engine(|e| {
            let v = e
                .eval(Source::from_bytes("String(globalThis.reuse_marker)"))
                .unwrap();
            assert_eq!(
                v.to_string(e).unwrap().to_std_string_escaped(),
                "7",
                "接管 + 停放之后必须还是**同一个**引擎"
            );
        });
    }

    /// **宿主 key 随活动宿主切换,并在 `clear_active` 后回落到默认宿主**(G11a 不变量)。
    ///
    /// 为什么值得单独钉:`current_host_key` 是「按宿主分桶」的唯一标识(UI 请求、
    /// 跨线程投递路由都用它)。它若在切换后漂移,分桶就会串 —— 而这条**没有**任何
    /// 直接的断言保护过。
    #[test]
    fn host_key_is_stable_per_host_and_falls_back() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        let default_key = current_host_key();
        assert_eq!(
            default_key,
            current_host_key(),
            "同一宿主两次取 key 必须相同(按宿主分桶的前提)"
        );

        let other_key = with_host_swapped(JsHost::new(), current_host_key);
        assert_ne!(other_key, default_key, "切到别的宿主后 key 必须变");
        assert_eq!(
            current_host_key(),
            default_key,
            "换回原槽后应回到原宿主(同一份引擎 ⇒ 同一个 key)"
        );
    }

    /// **查询类入口不得顺手建宿主**(G11a 不变量)。
    ///
    /// 由来:`init()` 在没有宿主时会 `install_default(JsHost::new())` —— 那是整个 boa 引擎。
    /// 查询类入口(`engine_exists` / `try_current_host_key` / `try_with_*`)被放在每帧路径上,
    /// 为一个布尔建引擎是静默的性能事故。
    ///
    /// 做法:**在一条干净线程上**验(thread_local 的 `DEFAULT_HOST` 在该线程为空),
    /// 这样不用动测试线程的默认宿主、也就不会和并行用例互相踩。
    #[test]
    fn queries_do_not_create_host() {
        std::thread::spawn(|| {
            assert!(!engine_exists(), "无宿主时 engine_exists() 必须为 false");
            assert!(
                try_current_host_key().is_none(),
                "无宿主时 try_current_host_key() 必须给 None(而不是 init())"
            );
            assert!(
                try_with_host_ref(|_| ()).is_none(),
                "无宿主时 try_with_host_ref() 必须给 None"
            );
            // 关键:以上三个查询不得留下宿主
            assert!(!engine_exists(), "查询之后仍然不得有宿主");
        })
        .join()
        .expect("线程内断言失败");
    }

    /// **队列要按宿主隔离,而不是进程级共享**(T1 步骤 2 的目标行为)。
    ///
    /// 今天是 `OnceLock<Mutex<Vec<String>>>`(进程级) ⇒ 一个线程 `echo` 的消息,
    /// **另一个线程**能取到 ⇒ 本测试会红。搬进宿主后,另一线程自建的宿主看不到它 ⇒ 绿。
    #[test]
    fn messages_are_per_host_not_process_global() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::load_script(r#"helix.echo("from-main-thread");"#).unwrap();

        let got = std::thread::spawn(|| {
            crate::init(); // 该线程自建宿主(与主线程那份是两份)
            crate::take_messages()
        })
        .join()
        .expect("子线程不应 panic");

        assert!(
            got.is_empty(),
            "队列应是**按宿主**隔离的,而不是进程级共享;实得 {got:?}"
        );
        let _ = crate::take_messages(); // 清掉主线程那条,免得污染后续测试
    }

    /// **UI 请求队列也要按宿主隔离**(T1 步骤 3 的目标行为)。
    ///
    /// 今天它是进程级 `OnceLock<Mutex<..>>` ⇒ 主线程排的请求,子线程能取到 ⇒ 本测试红。
    #[test]
    fn ui_requests_are_per_host_not_process_global() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        let st = crate::host::state_handle_or_init();
        crate::state::push_ui_request_in(&st, crate::types::UiRequest::Quit);

        let got = std::thread::spawn(|| {
            crate::init(); // 该线程自建宿主
            crate::take_ui_requests()
        })
        .join()
        .expect("子线程不应 panic");

        assert!(
            got.is_empty(),
            "UI 请求队列应**按宿主**隔离,而不是进程级共享;实得 {} 项",
            got.len()
        );
        let _ = crate::take_ui_requests();
    }

    /// **打开的面板清单也要按宿主隔离**(T1 步骤 4 的目标行为)。
    ///
    /// 今天它是进程级 `OnceLock<Mutex<Vec<u64>>>` ⇒ 主线程记下的面板 id,子线程能读到
    /// ⇒ 并发测试会互相"抢面板"(任务 1 时代留下的不一致)。
    #[test]
    fn open_panels_are_per_host_not_process_global() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::state::with_open_panels_current(|p| p.push(42));

        let got = std::thread::spawn(|| {
            crate::init(); // 该线程自建宿主
            crate::state::with_open_panels_current(|p| p.clone())
        })
        .join()
        .expect("子线程不应 panic");

        assert!(
            got.is_empty(),
            "面板清单应按宿主隔离,而不是进程级共享;实得 {got:?}"
        );
        let _ = crate::host::with_state_or_init(|st| {
            crate::state::with_open_panels(st, std::mem::take)
        });
    }

    /// **布局目录也要按宿主隔离**(T5-a 的目标行为)。
    ///
    /// 今天它是进程级 `OnceLock<PathBuf>`(首设生效、不可重置)⇒ 并行跑时"谁先跑谁赢",
    /// 后面的测试静默拿到别人的目录 —— 这正是本会话 5 个"单用例偶发"的机制。
    #[test]
    fn layouts_dir_is_per_host_not_process_global() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::host::with_state_or_init(|st| {
            crate::state::set_layouts_dir(st, std::path::PathBuf::from("/tmp/LAYOUTS-RED"))
        });
        assert_eq!(
            crate::host::with_state_or_init(crate::state::layouts_dir)
                .map(|p| p.to_string_lossy().to_string()),
            Some("/tmp/LAYOUTS-RED".to_string()),
            "本宿主应看到自己刚设的目录"
        );

        let got = std::thread::spawn(|| {
            crate::init(); // 该线程自建宿主
            crate::host::with_state_or_init(crate::state::layouts_dir)
                .map(|p| p.to_string_lossy().to_string())
        })
        .join()
        .expect("子线程不应 panic");

        // ⚠️ 结尾必须覆盖回默认:本测试改的是**本宿主的桶**,不清会污染同进程其它用到 layouts 的测试
        crate::host::with_state_or_init(|st| {
            crate::state::set_layouts_dir(st, std::env::temp_dir())
        });
        assert!(
            got.is_none(),
            "另一线程的宿主不该看到别人设的 layouts 目录;实得 {got:?}"
        );
    }

    /// **加载缓存 / 已加载脚本清单要按宿主隔离**(T5-b1)。
    ///
    /// 关键:必须**同一线程换宿主**才算数 —— 第一版测试用子线程,天然被 `thread_local` 隔离,
    /// 于是"改造前就通过"(一条关于测试本身的发现,已记入账本)。
    /// `SCRIPT_EXPORTS` 按**脚本名**命中、换根不失效 ⇒ 同一线程上先跑的测试会把属于**另一个引擎**
    /// 的 export 留在缓存里,后面的测试 `helix.load(同名)` 拿到陈旧对象 —— 这正是 4 个 `reload_*`
    /// 测试删掉"跳过 guard"后变红的原因。
    #[test]
    fn load_caches_are_per_host_not_process_global() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::state::with_script_exports(|m| {
            m.insert(
                "probe.js".to_string(),
                boa_engine::JsValue::from(boa_engine::JsString::from("A")),
            );
        });
        crate::state::with_loaded_scripts(|s| s.push(("probe.js".to_string(), "src".to_string())));

        // 同一线程换到另一个宿主(真实污染场景:同一线程先后建多个宿主 —— 串行跑时
        // 所有测试共用同一条线程)
        let got = with_host_swapped(JsHost::new(), || {
            (
                crate::state::with_script_exports(|m| m.contains_key("probe.js")),
                crate::state::with_loaded_scripts(|s| s.iter().any(|(n, _)| n == "probe.js")),
            )
        });

        // ⚠️ 清理本宿主的桶,免得污染同进程其它测试
        crate::state::with_script_exports(|m| {
            m.remove("probe.js");
        });
        crate::state::with_loaded_scripts(|s| s.retain(|(n, _)| n != "probe.js"));
        assert_eq!(got, (false, false), "加载缓存应按宿主隔离;实得 {got:?}");
    }

    /// `BUFFERS`(打开文档快照)必须按宿主隔离 —— 这张表是 `helix.buffer.list()` /
    /// `helix.buffer.current()` 的数据源,原先是**进程级** `OnceLock<Mutex<String>>`:
    /// 并行跑时"谁最后写谁赢",一个用例会读到**别人的** buffer 列表(实测:
    /// `plugin_terminal_hooks` 的 `buffer_traversal_and_focus` 拿到另一个用例的 `z.txt`)。
    ///
    /// ⚠️ 断言必须**比身份**(各自看到各自那份),不能只比"空/非空" —— 我第一版就是先把自己那份
    /// 清成空串再换宿主,于是"另一宿主读到空"必然成立 ⇒ **假绿**(本会话第三次踩同类陷阱)。
    #[test]
    fn buffers_are_per_host_not_process_global() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::host::with_state_or_init(|st| {
            crate::state::cache_buffers(st, r#"{"current":1,"buffers":[{"name":"A-RED.txt"}]}"#)
        });

        // 同一线程换到另一个宿主(真实污染场景),让**它**写自己那份
        let other_saw = with_host_swapped(JsHost::new(), || {
            crate::host::with_state_or_init(|st| {
                crate::state::cache_buffers(
                    st,
                    r#"{"current":2,"buffers":[{"name":"B-BLUE.txt"}]}"#,
                )
            });
            with_host_ref(|h| crate::state::buffers_json_in(h.state()))
        });

        // 回到宿主 A:必须仍看到**自己**那份
        let a_saw = with_host_ref(|h| crate::state::buffers_json_in(h.state()));
        crate::host::with_state_or_init(|st| crate::state::cache_buffers(st, ""));

        assert!(
            other_saw.contains("B-BLUE.txt"),
            "另一宿主应看到自己写的快照;实得 {other_saw:?}"
        );
        assert!(
            a_saw.contains("A-RED.txt"),
            "宿主 A 的快照不该被别的宿主覆盖;实得 {a_saw:?}"
        );
    }

    /// 4a L1：`Rc<HostState>` 真的被注进了引擎 —— 原生回调取回的就是宿主那一个（地址相同）。
    #[test]
    fn engine_carries_the_host_state_rc() {
        crate::init();
        let same = crate::state::with_engine(|ctx| {
            let via_engine = crate::host::host_state(ctx) as *const HostState;
            let via_host: *const HostState = with_host_ref(|h| h.state() as *const HostState);
            via_engine == via_host
        });
        assert!(same, "引擎里的 HostState 必须与 JsHost.state 是同一个 Rc");
    }

    /// 布局/诊断快照必须**按宿主**隔离(2:它们此前是进程级 `static`,
    /// 与 `buffers` 曾经的跨用例串味是同一类 bug —— 并行跑的两个 Application 会互相覆盖)。
    #[test]
    fn layout_and_diagnostics_are_per_host_not_process_global() {
        let a = Box::new(JsHost::new());
        install_default(*a);
        crate::host::with_state_or_init(|st| crate::state::cache_layout(st, "A-layout"));
        crate::host::with_state_or_init(|st| crate::state::cache_diagnostics(st, "A-diag"));

        // 换一个宿主:读不到上一个宿主写的东西
        let b = Box::new(JsHost::new());
        install_default(*b);
        assert_eq!(
            with_host_ref(|h| crate::state::layout_json_in(h.state())),
            "",
            "新宿主不该看到旧宿主布局"
        );
        assert_eq!(
            with_host_ref(|h| crate::state::diagnostics_json_in(h.state())),
            ""
        );

        crate::host::with_state_or_init(|st| crate::state::cache_layout(st, "B-layout"));
        assert_eq!(
            with_host_ref(|h| crate::state::layout_json_in(h.state())),
            "B-layout"
        );
    }

    /// **对照实验**:新造的 `Context` 丢弃是**安全**的。
    ///
    /// 为什么留着:`DEFAULT_HOST` 的注释断言"drop 已用过的共享引擎会破坏堆" ——
    /// 本测试是那个结论的**对照组**(新鲜引擎的 drop 正常)。没有对照组,"引擎必须不朽"
    /// 看起来像偷懒而不是结论;有人想删掉那句注释时,会先被这条测试问到"那为什么这个能 drop?"
    #[test]
    fn dropping_a_fresh_context_is_safe() {
        let mut e = Context::default();
        e.eval(Source::from_bytes(
            "globalThis.x = {a:1, b:'yy', c:[1,2,3]};",
        ))
        .unwrap();
        drop(e);
    }

    /// 两个无头 session（各自线程、各自宿主）并发跑时互不污染：
    /// 写各自的 buffer 快照、注册同名命令、并发执行后只看到自己的状态。
    #[test]
    fn two_headless_sessions_run_concurrently_without_crosstalk() {
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|i| {
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    crate::init();
                    let st = crate::host::state_handle_or_init();
                    let marker = format!("session-{i}");
                    let other = format!("session-{}", 1 - i);
                    crate::state::cache_buffers(
                        &st,
                        &format!(r#"{{"current":{i},"buffers":[{{"name":"{marker}"}}]}}"#),
                    );
                    crate::load_script(&format!(
                        "helix.register_command('who', () => {{ helix.echo('{marker}'); }});"
                    ))
                    .unwrap();
                    barrier.wait();
                    let got = crate::state::buffers_json_in(&st);
                    assert!(got.contains(&marker), "session {i} 快照串味: {got}");
                    assert!(!got.contains(&other), "session {i} 看到了别人的快照: {got}");
                    let ctx = crate::CommandContext {
                        docs: vec![],
                        path: None,
                        text: String::new(),
                        cursor: (0, 0),
                        selection: ((0, 0), (0, 0)),
                    };
                    assert!(crate::run_command(&st, "who", &ctx).unwrap());
                    let msgs = crate::take_messages_in(&st).join(" ");
                    assert!(msgs.contains(&marker), "session {i} 命令输出串味: {msgs}");
                    assert!(!msgs.contains(&other), "session {i} 看到别人输出: {msgs}");
                })
            })
            .collect();
        for handle in handles {
            handle.join().expect("并发 session 线程不应 panic");
        }
    }
}
