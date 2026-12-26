//! 全局状态：thread_local 引擎/注册表/队列 + 跨线程事件通道 + 访问器。
//! 所有状态集中于此，其他模块经 `with_*` 访问器读写（thread_local 无法跨模块直接访问）。

use crate::host::HostState;
use boa_engine::builtins::promise::ResolvingFunctions;
use boa_engine::{Context, JsValue};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// 加载缓存 / 已加载脚本清单已按宿主分桶(T5-b1),见 host.rs
#[cfg(test)]
pub(crate) use crate::host::{with_loaded_scripts, with_script_exports};
pub(crate) use crate::host::{with_loaded_scripts_in, with_script_exports_in};

use crate::types::{
    CursorRequest, DecorationRequest, DocSnapshot, Edit, NodeHandlers, PopupCallbacks,
    TermCallbacks, UiRequest,
};

/// T7 诊断开关：`HX_DBG_JS_THREAD=1` 时把"通道建在哪个线程 / 在哪个线程 spawn / 在哪个线程 drain"
/// 打到 stderr。**只打印，不改任何行为**（默认关闭 ⇒ 零开销、零语义变化）。
///
/// 用途：定位 1/5 概率的"事件丢了"。当前假说（`plugin_async.rs` 文件头）是"主任务迁移 OS 线程"，
/// 但 `Application` 持有 boa `Context`（`!Send`）⇒ 该假说站不住，必须靠日志找出真正的第二线程。
pub(crate) fn js_dbg(args: std::fmt::Arguments<'_>) {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("HX_DBG_JS_THREAD").is_some()) {
        eprintln!("[jsdbg tid={:?}] {}", std::thread::current().id(), args);
    }
}

/// 宿主注册的跨线程唤醒回调（helix-term 启动时设置：request_redraw）。
/// `Arc<Mutex<..>>` 让通道发送端与宿主共享同一个可重注册的槽位，
/// 且发送端跨线程持有它，不需要全局 `TERM_WAKE`。
pub(crate) type WakeHook = std::sync::Arc<dyn Fn() + Send + Sync>;
pub(crate) type WakeCell = std::sync::Arc<Mutex<Option<WakeHook>>>;

pub struct WakeSender<T> {
    inner: std::sync::mpsc::Sender<T>,
    wake: WakeCell,
}

impl<T> Clone for WakeSender<T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            wake: std::sync::Arc::clone(&self.wake),
        }
    }
}

impl<T> std::fmt::Debug for WakeSender<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WakeSender").finish_non_exhaustive()
    }
}

impl<T> WakeSender<T> {
    pub fn send(&self, t: T) -> Result<(), std::sync::mpsc::SendError<T>> {
        let r = self.inner.send(t);
        // 发送时触发当前注册的唤醒回调（set_term_wake 随时生效）
        fire_term_wake(&self.wake);
        r
    }
}

/// 注册跨线程唤醒回调（worker 发事件时调用；未注册时 no-op）
pub fn set_term_wake_in(st: &HostState, f: Box<dyn Fn() + Send + Sync>) {
    *st.term_wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::sync::Arc::from(f));
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn set_term_wake(f: Box<dyn Fn() + Send + Sync>) {
    crate::host::with_host_ref_or_init(|h| set_term_wake_in(h.state(), f));
}

/// 触发注册的唤醒回调（无注册 no-op）。worker 任意线程可调。
fn fire_term_wake(wake: &WakeCell) {
    let wake = wake.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(w) = wake {
        (w)();
    }
}

pub(crate) fn wake_sender<T>(inner: std::sync::mpsc::Sender<T>, wake: WakeCell) -> WakeSender<T> {
    WakeSender { inner, wake }
}

// 引擎的存储/借出/归还已搬进 `host.rs`:
//   所有权 → `JsHost` / `HostState`;显式引擎访问走 `host::with_engine_in`
#[cfg(test)]
pub(crate) use crate::host::with_engine;
pub(crate) use crate::host::with_engine_in;

/// 访问 REGISTRY：首次触达惰性 Box::leak 创建；线程退出时内容泄漏（见上）
/// 命令注册表访问器。**显式**取态(L3):有 `ctx` 的调用点传 `host_state(ctx)`。
pub(crate) fn with_registry<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<String, JsValue>) -> T,
) -> T {
    f(&mut st.registry.borrow_mut())
}

/// 同 [`with_registry`],但**没有宿主时给 `None`**(查询类入口不得为了回答而建宿主)。
#[cfg(test)]
pub(crate) fn try_with_registry<T>(
    f: impl FnOnce(&mut HashMap<String, JsValue>) -> T,
) -> Option<T> {
    crate::host::try_with_host_ref(|h| f(&mut h.registry.borrow_mut()))
}

/// 访问 LAST_EXPORT：同上（内容泄漏）
pub(crate) fn with_last_export<T>(st: &HostState, f: impl FnOnce(&mut Option<JsValue>) -> T) -> T {
    f(&mut st.last_export.borrow_mut())
}

/// 当前 eval 脚本声明的依赖（helix.plugin deps 累积处；load eval 后 take 递归加载）
pub(crate) fn with_last_plugin_deps<T>(st: &HostState, f: impl FnOnce(&mut Vec<String>) -> T) -> T {
    f(&mut st.last_plugin_deps.borrow_mut())
}

/// 访问插件配置 schema 注册表(**按宿主**;原来是进程级静态 —— 那让 A 的 schema 跑进 B 的
/// `get_config`,集成测试多 app 并行时实测串味)
pub(crate) fn with_config_schemas<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<String, String>) -> T,
) -> T {
    f(&mut st.config_schemas.borrow_mut())
}

/// 写入 schema(测试/预置用;插件正常走 define_config)
pub fn seed_config_schema(st: &HostState, name: &str, json: &str) {
    with_config_schemas(st, |m| {
        m.insert(name.to_string(), json.to_string());
    });
}

/// 读取全部插件配置 schema name → schema JSON
pub fn config_schemas(st: &HostState) -> Vec<(String, String)> {
    with_config_schemas(st, |m| {
        m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    })
}

/// 写入用户 `config.toml` `[plugins]` 原始覆盖(JSON: `{"<name>": {...}}`)。
/// 由 helix-term 在 config load / `:config-reload` 时写入 ⇒ 插件 load/reload 后重建配置
/// 不必再碰 helix-term 的 Config(`Editor::config()` 只含 editor 段,拿不到 plugins 表)。
pub fn cache_plugin_overrides(st: &HostState, json: &str) {
    *st.config_overrides.borrow_mut() = json.to_string();
    // A config reload replaces setup/user overrides wholesale; runtime-only
    // `:plugin-set` marks from the previous generation no longer apply.
    st.runtime_plugin_overrides.borrow_mut().clear();
}

/// Write the merged override map while preserving runtime-source marks.
pub(crate) fn cache_plugin_overrides_keep_runtime(st: &HostState, json: &str) {
    *st.config_overrides.borrow_mut() = json.to_string();
}

/// Mark one plugin config key as overridden at runtime (`:plugin-set`).
pub(crate) fn mark_runtime_plugin_override(st: &HostState, plugin: &str, key: &str) {
    st.runtime_plugin_overrides
        .borrow_mut()
        .insert((plugin.to_string(), key.to_string()));
}

pub(crate) fn runtime_plugin_override_keys(
    st: &HostState,
) -> std::collections::HashSet<(String, String)> {
    st.runtime_plugin_overrides.borrow().clone()
}

/// 读取用户覆盖(未写入过 ⇒ `{}`)
pub(crate) fn plugin_overrides(st: &HostState) -> String {
    let s = st.config_overrides.borrow().clone();
    if s.is_empty() {
        "{}".to_string()
    } else {
        s
    }
}

/// 写入插件配置合并缓存；内容变化时递增 `config_revision`（插件缓存失效依据）。
pub fn cache_configs(st: &HostState, json: &str) {
    let mut slot = st.configs.borrow_mut();
    if slot.as_str() != json {
        *slot = json.to_string();
        st.config_revision
            .set(st.config_revision.get().wrapping_add(1));
    }
}

/// 读取插件配置合并缓存(未建过 ⇒ 空串)
pub(crate) fn configs(st: &HostState) -> String {
    st.configs.borrow().clone()
}

/// 插件配置合并缓存（供 `:plugin-set` / 补全读取）。
pub fn configs_json(st: &HostState) -> String {
    configs(st)
}

/// Write cached per-key plugin config sources.
pub(crate) fn cache_config_sources(st: &HostState, json: &str) {
    *st.config_sources.borrow_mut() = json.to_string();
}

/// Read cached per-key plugin config sources (`{}` when unbuilt).
pub(crate) fn config_sources(st: &HostState) -> String {
    let s = st.config_sources.borrow().clone();
    if s.is_empty() {
        "{}".to_string()
    } else {
        s
    }
}

/// 用户 `[plugins]` 覆盖的原始 JSON（供运行时改写）。
pub fn plugin_overrides_json(st: &HostState) -> String {
    plugin_overrides(st)
}

/// 访问 EVENT_HANDLERS：同上（内容泄漏）
/// 事件处理器表访问器。**显式**取态(L3)
pub(crate) fn with_event_handlers<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<String, Vec<JsValue>>) -> T,
) -> T {
    f(&mut st.event_handlers.borrow_mut())
}

/// 同 [`with_event_handlers`],但**没有宿主时给 `None`**(查询类入口不得为了回答而建宿主)。
#[cfg(test)]
pub(crate) fn try_with_event_handlers<T>(
    f: impl FnOnce(&mut HashMap<String, Vec<JsValue>>) -> T,
) -> Option<T> {
    crate::host::try_with_host_ref(|h| f(&mut h.event_handlers.borrow_mut()))
}

/// 注册组件状态提供者：组件 id → 序列化为 JSON 的闭包（helix-term 侧调用）。
pub fn register_component_state(st: &HostState, id: u64, f: impl Fn(u64) -> String + 'static) {
    {
        let s = &st.component_states;
        {
            s.borrow_mut().insert(id, Box::new(f));
        }
    }
}

/// 注销组件状态提供者（组件 Drop 时调用）。
pub fn unregister_component_state(st: &HostState, id: u64) {
    {
        let s = &st.component_states;
        {
            s.borrow_mut().remove(&id);
        }
    }
}

/// 读取组件状态（JSON 字符串；未注册 → None）。
pub(crate) fn get_component_state_json(st: &HostState, id: u64) -> Option<String> {
    st.component_states.borrow().get(&id).map(|f| f(id))
}

/// 访问 POPUPS：同上（内容泄漏）
/// 弹窗/面板回调注册表。**显式**取态(L3)
pub(crate) fn with_popups<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<u64, PopupCallbacks>) -> T,
) -> T {
    f(&mut st.popups.borrow_mut())
}

/// **L3 过渡 shim**(见 `with_registry_current` 的说明)
#[cfg(test)]
pub(crate) fn with_popups_current<T>(f: impl FnOnce(&mut HashMap<u64, PopupCallbacks>) -> T) -> T {
    crate::host::with_host_ref_or_init(|h| f(&mut h.popups.borrow_mut()))
}

/// 同 [`with_popups`],但**没有宿主时给 `None`**(查询类入口不得为了回答而建宿主)。
#[cfg(test)]
pub(crate) fn try_with_popups<T>(
    f: impl FnOnce(&mut HashMap<u64, PopupCallbacks>) -> T,
) -> Option<T> {
    crate::host::try_with_host_ref(|h| f(&mut h.popups.borrow_mut()))
}

pub(crate) fn with_buffer_icon_hook<T>(
    st: &HostState,
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> T {
    f(&mut st.buffer_icon_hook.borrow_mut())
}

pub(crate) fn with_completion_icon_hook<T>(
    st: &HostState,
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> T {
    f(&mut st.completion_icon_hook.borrow_mut())
}

pub(crate) fn with_completion_render_hook<T>(
    st: &HostState,
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> T {
    f(&mut st.completion_render_hook.borrow_mut())
}

/// 访问 PICKER_SOURCES：同上（内容泄漏）
pub(crate) fn with_picker_sources<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<String, JsValue>) -> T,
) -> T {
    f(&mut st.picker_sources.borrow_mut())
}

#[cfg(test)]
pub(crate) fn with_picker_sources_current<T>(
    f: impl FnOnce(&mut HashMap<String, JsValue>) -> T,
) -> T {
    crate::host::with_host_ref_or_init(|h| f(&mut h.picker_sources.borrow_mut()))
}

pub(crate) fn with_keymap_hint_hook<T>(
    st: &HostState,
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> T {
    f(&mut st.keymap_hint_hook.borrow_mut())
}

/// 整块 picker 渲染器槽（单例钩子）。
pub(crate) fn with_picker_render_hook<T>(
    st: &HostState,
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> T {
    f(&mut st.picker_render_hook.borrow_mut())
}

/// 查询类入口：无宿主直接返回 `None`，不得为了回答而建宿主。
#[cfg(test)]
pub(crate) fn try_with_picker_render_hook<T>(
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> Option<T> {
    crate::host::try_with_host_ref(|h| f(&mut h.picker_render_hook.borrow_mut()))
}

/// 整块命令行渲染器槽（单例钩子）。
pub(crate) fn with_prompt_render_hook<T>(
    st: &HostState,
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> T {
    f(&mut st.prompt_render_hook.borrow_mut())
}

/// 旧隐式查询入口（测试用）：无宿主直接返回 `None`，不得为了回答而建宿主。
#[cfg(test)]
pub(crate) fn try_with_prompt_render_hook<T>(
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> Option<T> {
    crate::host::try_with_host_ref(|h| f(&mut h.prompt_render_hook.borrow_mut()))
}

/// 访问 STATUSLINE_HOOK：同上（内容泄漏）
pub(crate) fn with_statusline_hook<T>(
    st: &HostState,
    f: impl FnOnce(&mut Option<JsValue>) -> T,
) -> T {
    f(&mut st.statusline_hook.borrow_mut())
}

/// 只剩单测在用(`unload_orphans` 走显式取态后失去生产调用点)—— 保留给测试,别再加生产调用
#[cfg(test)]
pub(crate) fn with_statusline_hook_current<T>(f: impl FnOnce(&mut Option<JsValue>) -> T) -> T {
    crate::host::with_host_ref_or_init(|h| f(&mut h.statusline_hook.borrow_mut()))
}

/// DAP Promise 兑现函数表（按宿主隔离）。
pub(crate) fn with_dap_promises<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<u64, ResolvingFunctions>) -> T,
) -> T {
    f(&mut st.dap_promises.borrow_mut())
}

pub(crate) fn store_statusline_replace(st: &HostState, v: bool) {
    st.statusline_replace.set(v);
}

/// 访问外部状态栏段表：段名 → 渲染函数。
///
/// 存在的理由：`statusline` 插件的段是**闭集**(它自己的 `SEGMENTS` 常量)，别的插件无法往
/// 状态栏加段；而 statusline 模板 的追加模式会被 `replace: true` 短路(核心全替换分支直接
/// `return`)。这道口子让"渲染方"(statusline 插件)能按段名拿到"注册方"(外部插件)的函数。
pub(crate) fn with_statusline_segments<T>(
    st: &HostState,
    f: impl FnOnce(&mut std::collections::HashMap<String, JsValue>) -> T,
) -> T {
    f(&mut st.statusline_segments.borrow_mut())
}

pub fn statusline_replaces(st: &HostState) -> bool {
    {
        let r = &st.statusline_replace;
        r.get()
    }
}

/// 设置 replace 模式区域比例 [左, 中, 右]（0 允许：该区不分配宽度）
pub(crate) fn store_statusline_zones(st: &HostState, zones: [u16; 3]) {
    *st.statusline_zones.borrow_mut() = zones;
}

/// replace 模式区域比例 [左, 中, 右]
pub fn statusline_zones(st: &HostState) -> [u16; 3] {
    {
        let z = &st.statusline_zones;
        *z.borrow()
    }
}

/// 访问 NODE_HANDLERS：同上（内容泄漏）
pub(crate) fn with_node_handlers<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<(u64, String), NodeHandlers>) -> T,
) -> T {
    f(&mut st.node_handlers.borrow_mut())
}

/// 访问批量编辑事务深度(普通 usize,随线程 drop)
/// 编辑事务深度。**显式**取态(L3)
pub(crate) fn with_txn_depth<T>(st: &HostState, f: impl FnOnce(&mut usize) -> T) -> T {
    let d = &st.edit_txn_depth;
    let mut v = d.get();
    let out = f(&mut v);
    d.set(v);
    out
}

/// 测试兜底 shim（生产路径已改显式 `with_txn_depth`）。
#[cfg(test)]
pub(crate) fn with_txn_depth_current<T>(f: impl FnOnce(&mut usize) -> T) -> T {
    crate::host::with_host_ref_or_init(|h| {
        let d = &h.edit_txn_depth;
        let mut v = d.get();
        let out = f(&mut v);
        d.set(v);
        out
    })
}

/// 访问 CURRENT_EDITS（宿主字段;1b-3c 前为 thread_local）
/// 待应用编辑队列。**显式**取态(L3)
pub(crate) fn with_edits<T>(st: &HostState, f: impl FnOnce(&mut Vec<Edit>) -> T) -> T {
    f(&mut st.current_edits.borrow_mut())
}

/// 测试兜底 shim（生产路径已改显式 `with_edits`）。
#[cfg(test)]
pub(crate) fn with_edits_current<T>(f: impl FnOnce(&mut Vec<Edit>) -> T) -> T {
    crate::host::with_host_ref_or_init(|h| {
        let e = &h.current_edits;
        f(&mut e.borrow_mut())
    })
}

/// 访问 DECORATION_REQUESTS（宿主字段;1b-3c 前为 thread_local）
pub(crate) fn with_decoration_requests<T>(
    st: &HostState,
    f: impl FnOnce(&mut Vec<DecorationRequest>) -> T,
) -> T {
    {
        let c = &st.decoration_requests;
        f(&mut c.borrow_mut())
    }
}

/// 写入其它已打开 buffer 快照（命令/事件入口调用，覆盖上次）
pub(crate) fn set_doc_snapshots(st: &HostState, docs: Vec<DocSnapshot>) {
    st.doc_snapshots.replace(docs);
}

/// 读取其它已打开 buffer 快照（by_path 查找）
pub(crate) fn with_doc_snapshots<T>(st: &HostState, f: impl FnOnce(&Vec<DocSnapshot>) -> T) -> T {
    f(&st.doc_snapshots.borrow())
}

/// 访问 CURSOR_REQUESTS（宿主字段;1b-3c 前为 thread_local）
pub(crate) fn with_cursor_requests<T>(
    st: &HostState,
    f: impl FnOnce(&mut Vec<CursorRequest>) -> T,
) -> T {
    {
        let c = &st.cursor_requests;
        f(&mut c.borrow_mut())
    }
}

/// 访问 COMMAND_DOCS（宿主字段;1b-3c 前为 thread_local）
pub(crate) fn with_command_docs<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<String, String>) -> T,
) -> T {
    {
        let d = &st.command_docs;
        f(&mut d.borrow_mut())
    }
}

#[cfg(test)]
pub(crate) fn with_command_docs_current<T>(f: impl FnOnce(&mut HashMap<String, String>) -> T) -> T {
    crate::host::with_host_ref_or_init(|h| {
        let d = &h.command_docs;
        f(&mut d.borrow_mut())
    })
}

/// 访问 LOAD_STACK（加载中的脚本 key 栈；普通 Vec，随线程 drop）
/// 加载栈访问器。**显式**取态(L3)
pub(crate) fn with_load_stack<T>(st: &HostState, f: impl FnOnce(&mut Vec<String>) -> T) -> T {
    f(&mut st.load_stack.borrow_mut())
}

/// 当前脚本目录栈：相对 `helix.load("./lib/x.js")` 的解析基准。
pub(crate) fn push_load_path(st: &HostState, dir: PathBuf) {
    st.load_paths.borrow_mut().push(dir);
}

pub(crate) fn pop_load_path(st: &HostState) {
    st.load_paths.borrow_mut().pop();
}

pub(crate) fn current_load_path(st: &HostState) -> Option<PathBuf> {
    st.load_paths.borrow().last().cloned()
}

pub(crate) fn push_load_root(st: &HostState, root: PathBuf) {
    st.load_roots.borrow_mut().push(root);
}

pub(crate) fn pop_load_root(st: &HostState) {
    st.load_roots.borrow_mut().pop();
}

pub(crate) fn clear_load_roots(st: &HostState) {
    let s = &st.load_roots;
    s.borrow_mut().clear()
}

/// 当前正在展开的插件由哪个根提供(无 → None)。**取栈顶**:嵌套加载时以最内层为准。
pub(crate) fn current_load_root(st: &HostState) -> Option<PathBuf> {
    let s = &st.load_roots;
    {
        s.borrow()
            .last()
            .filter(|p| !p.as_os_str().is_empty())
            .cloned()
    }
}

/// 访问 THEME_OVERRIDES（宿主字段;1b-3c 前为 thread_local）
pub(crate) fn with_theme_overrides<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<String, crate::theme::StyleOverride>) -> T,
) -> T {
    {
        let o = &st.theme_overrides;
        f(&mut o.borrow_mut())
    }
}

/// 主题覆盖属主(scope → 插件名;`helix.set_theme` 写,卸载读)
pub(crate) fn with_theme_owners<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<String, String>) -> T,
) -> T {
    f(&mut st.theme_owners.borrow_mut())
}

/// 键位属主((mode,key) → 插件名;`helix.map` 写,卸载读)
pub(crate) fn with_keymap_owners<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<(String, String, String), String>) -> T,
) -> T {
    f(&mut st.keymap_owners.borrow_mut())
}

/// 记录插件的 `onUnload`(manifest 解析后写)
pub fn set_unload_hook(st: &HostState, plugin: &str, f: JsValue) {
    st.unload_hooks.borrow_mut().insert(plugin.to_string(), f);
}

/// 取走插件的 `onUnload`(卸载时只跑一次)
pub(crate) fn take_unload_hook(st: &HostState, plugin: &str) -> Option<JsValue> {
    st.unload_hooks.borrow_mut().remove(plugin)
}

/// 置主题脏位（set/reset_theme 调用；helix-term drain 读取）
pub(crate) fn mark_theme_dirty(st: &HostState) {
    let d = &st.theme_dirty;
    d.set(true)
}

/// 读取并清主题脏位
pub(crate) fn take_theme_dirty_flag(st: &HostState) -> bool {
    let d = &st.theme_dirty;
    d.replace(false)
}

pub(crate) fn next_popup_id(st: &HostState) -> u64 {
    let c = &st.next_popup_id;
    let v = c.get();
    c.set(v + 1);
    v
}

/// 下一个映射命令 id（4a L1：**显式**接收宿主状态，不再走隐式宿主）。
pub(crate) fn next_map_id(st: &crate::host::HostState) -> u64 {
    let c = &st.next_map_id;
    let v = c.get();
    c.set(v + 1);
    v
}

/// Route `helix.open_terminal` through the host UI instead of spawning a Pty
/// in the current realm (used by isolated protocol workers).
pub fn set_remote_terminal_in(st: &HostState, remote: bool) {
    st.remote_terminal.set(remote);
}

pub(crate) fn remote_terminal_in(st: &HostState) -> bool {
    st.remote_terminal.get()
}

/// Terminal view ids share the UI surface id namespace with popups/panels so a
/// split terminal or panel can never collide with an opened popup/panel.
pub(crate) fn next_terminal_view_id(st: &HostState) -> u64 {
    next_popup_id(st)
}

// 非 unix：见 `host.rs` 同名字段的说明（没有流式 worker ⇒ 暂时无人调用）。
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn next_term_id(st: &HostState) -> u64 {
    let c = &st.next_term_id;
    let v = c.get();
    c.set(v + 1);
    v
}

pub(crate) fn next_async_id_in(st: &HostState) -> u64 {
    let c = &st.next_async_id;
    let v = c.get();
    c.set(v + 1);
    v
}

pub(crate) fn last_panel_id(st: &HostState) -> Option<u64> {
    let c = &st.last_panel_id;
    c.get()
}

pub(crate) fn set_last_panel_id(st: &HostState, v: Option<u64>) {
    let c = &st.last_panel_id;
    c.set(v)
}

/// 当前打开的面板 id 列表(reload 时全部关闭 —— 只关 last 会残留僵尸面板)。
/// **按宿主分桶**(见 `host::with_open_panels`):并发测试各看各的桶,不再互相"抢面板"。
/// 打开的面板 id 列表。**显式**取态(L4-④)
pub(crate) fn with_open_panels<T>(st: &HostState, f: impl FnOnce(&mut Vec<u64>) -> T) -> T {
    f(&mut st.open_panels.borrow_mut())
}

/// 测试兜底 shim（生产路径已改显式 `with_open_panels`）。
#[cfg(test)]
pub(crate) fn with_open_panels_current<T>(f: impl FnOnce(&mut Vec<u64>) -> T) -> T {
    crate::host::with_host_ref_or_init(|h| with_open_panels(h.state(), f))
}

/// **picker 状态摘要** —— 由核心在渲染 picker 时推进来 ✓（存 `HostState.picker_state`）。
///
/// 为什么需要:渲染回调只拿到 `(focus, {width,height})` ✗ —— **没有数据** ✗
/// (弹窗探针实测:`POP-RENDER focus=null w=96 h=105` ✓)
/// ⇒ 要把"绘 UI"交给 JS,必须先把**状态**喂过去 ✓ —— 这正是本字段的作用 ✓
/// 记录 picker 的状态摘要(由核心渲染路径调用 ✓;每帧一次,代价≈一次借用+分配 ✓)
pub fn set_picker_state_in(st: &HostState, s: &str) {
    *st.picker_state.borrow_mut() = s.to_string();
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn set_picker_state(s: &str) {
    crate::host::with_host_ref_or_init(|h| set_picker_state_in(h.state(), s));
}

/// 显式会话版本（JS 回调优先用这个）。
pub(crate) fn picker_state_in(st: &HostState) -> String {
    st.picker_state.borrow().clone()
}

/// 最近一次的**视口尺寸** (width, height) —— 由 `Compositor::resize` 推进来 ✓
/// 为什么需要:插件要"真正居中/铺满"就必须知道列数,而此前**没有任何接口**能读到 ✗
/// (曾据此猜过 `helix.width`/`helix.rows` ⇒ 都是 undefined ✗ —— 探针实测过)
///
/// 记录视口尺寸(由核心在 `Compositor::resize` 里调用 ✓)
pub fn set_viewport_in(st: &HostState, width: u16, height: u16) {
    *st.viewport.borrow_mut() = (width, height);
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn set_viewport(width: u16, height: u16) {
    crate::host::with_host_ref_or_init(|h| set_viewport_in(h.state(), width, height));
}

/// 显式会话版本（JS 回调优先用这个）。
pub(crate) fn viewport_in(st: &HostState) -> (u16, u16) {
    *st.viewport.borrow()
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub(crate) fn viewport() -> (u16, u16) {
    crate::host::with_host_ref_or_init(|h| viewport_in(h.state()))
}

/// 显式会话版本：入队一条插件 UI 请求。
pub fn push_ui_request_in(st: &HostState, req: UiRequest) {
    st.ui_requests.borrow_mut().push(req);
}

/// 设置插件根(**有序**)。1b:值存进宿主字段;`Box::leak` 保留只为不动 `plugin_roots()` 的
/// `&'static` 签名。同宿主重复设置 = **覆盖**(与 T5-a/T5-b 的"首设生效"相反,那正是并行串台的根源)。
pub fn set_plugin_roots(st: &HostState, roots: Vec<PathBuf>) {
    let leaked: &'static [PathBuf] = Box::leak(roots.into_boxed_slice());
    *st.plugin_roots.borrow_mut() = leaked;
    // 根变了 ⇒ 静态 manifest / lazy 注册结果全部失效
    clear_static_manifests(st);
    clear_lazy_state(st);
}

/// 当前宿主的插件根;未设置 ⇒ 空切片(集成测试依赖这个语义)
pub(crate) fn plugin_roots(st: &HostState) -> &'static [PathBuf] {
    *st.plugin_roots.borrow()
}

/// 宿主插件根快照（用于给协议 worker 注入同一套插件根）。
pub fn plugin_roots_snapshot_in(st: &HostState) -> Vec<PathBuf> {
    plugin_roots(st).to_vec()
}

/// 某个提供根是不是"内置"(随软件分发的 runtime)。
///
/// 判据取**根而不是名字**:用户可以用 `config/plugins/<同名>/plugin.js` 覆盖内置插件,
/// 那份是**第三方代码**,不该继承内置的豁免。
/// 只剩一个根时(set_plugins_dir 的单根语义 / 单测)那个根就是用户层 ⇒ 都不是内置。
pub(crate) fn is_builtin_root_in(st: &HostState, root: &std::path::Path) -> bool {
    // **空根 = 无提供根**(绝对路径加载 / `load_script_named`,如 `:plugin-load /abs/x.js`)
    // ⇒ 按**第三方**对待:这不是"内置",只是"没有根信息"。
    // 早先的写法(`last() != root`)会把这个情形判成内置 ⇒ 检查点对 `:plugin-load` 失效(假阴性)。
    if root.as_os_str().is_empty() {
        return false;
    }
    let roots = plugin_roots(st);
    // 内置 = 提供根是**用户插件目录(末位)以外**的已知根(即随软件分发的 runtime roots)
    roots.len() > 1 && roots[..roots.len() - 1].iter().any(|r| r == root)
}

/// 插件目录(**用户层 = 最后一个根**;`resolve_in` 用 `rev()` 迭代 ⇒ 末位优先级最高)。
/// `manifest.json` 与插件文件都在这里 —— `:plugin` 管理器必需
/// (此前 JS 侧**没有任何** config/插件目录访问器,实测 `config_dir`/`plugin_dir` 注册数为 0)。
pub(crate) fn plugins_dir_in(st: &HostState) -> Option<PathBuf> {
    plugin_roots(st).last().cloned()
}

// ── 键入命令的参数通道(§12.0)──────────────────────────────────────
// 为什么是**独立通道**而不是给 `CommandContext` 加字段:它有 ~57 个构造点
// (3 处 typed.rs · 2 处 helix-js 非测试 · ≈52 处单测),加字段就是 57 处都要改 ——
// 正是本项目反复吃亏的"漏一处**不报错**"的形态。(同 `OpenScratchFile` 那次的取舍。)
/// 分派器在调用 JS 命令**之前**设入(`run_plugin_command`)。
pub fn set_command_args(st: &HostState, args: Vec<String>) {
    let a = &st.pending_command_args;
    *a.borrow_mut() = args
}

/// **调用之后必须清空** —— 否则参数会"粘"到下一个命令,而那类 bug 极难查。
pub fn clear_command_args(st: &HostState) {
    let a = &st.pending_command_args;
    a.borrow_mut().clear()
}

/// 当前待处理参数(JS 侧 `helix.command_args()` 读它)
pub(crate) fn command_args(st: &HostState) -> Vec<String> {
    let a = &st.pending_command_args;
    a.borrow().clone()
}

/// 设置 runtime 目录(同上:进宿主字段,`&'static` 签名不变)
pub fn set_runtime_dirs(st: &HostState, dirs: Vec<PathBuf>) {
    let leaked: &'static [PathBuf] = Box::leak(dirs.into_boxed_slice());
    *st.runtime_dirs.borrow_mut() = leaked;
}

/// 当前宿主的 runtime 目录(`runtime_path()` 的读取口);未设置 ⇒ 空切片
pub(crate) fn runtime_dirs(st: &HostState) -> &'static [PathBuf] {
    *st.runtime_dirs.borrow()
}

/// 宿主 runtime 目录快照（用于给协议 worker 注入同一套 runtime 目录）。
pub fn runtime_dirs_snapshot_in(st: &HostState) -> Vec<PathBuf> {
    runtime_dirs(st).to_vec()
}

/// `name` → runtime 里的绝对路径(**按序取第一个存在的**)。
/// 纯函数(吃 dirs)便于单测 —— 同 `resolve_in` / `plugin_roots_for`。
pub(crate) fn runtime_file_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    if Path::new(name).is_absolute() {
        return Path::new(name).exists().then(|| PathBuf::from(name));
    }
    dirs.iter().map(|d| d.join(name)).find(|p| p.exists())
}

/// 给 JS 侧用的包装:`helix.runtime_path(name)`
pub(crate) fn runtime_path_in(st: &HostState, name: &str) -> Option<PathBuf> {
    runtime_file_in(runtime_dirs(st), name)
}

/// 加载参数 → **候选 key(按序尝试)**。
///
/// 约定见 `docs/plugin-layout.md` §3.3:
/// - 带 `.js` → 按**文件路径**(后门:一次性脚本/调试/共享库)
/// - 含 `/` 但没 `.js` → 补 `.js`(旧行为,共享库走这类)
/// - **裸名** → 先按约定找**插件入口** `<name>/plugin.js`,找不到再回退旧的 `<name>.js`
///   (回退这一条是为了**不破坏**任何现有加载:约定是新增的第二条路,不是替换)
pub(crate) fn entry_keys(name: &str) -> Vec<String> {
    if name.ends_with(".js") {
        return vec![name.to_string()];
    }
    if name.contains('/') {
        return vec![format!("{name}.js")];
    }
    vec![format!("{name}/plugin.js"), format!("{name}.js")]
}

/// 裸插件名（`helix.load("filetree")`）才查静态 manifest；
/// 文件路径 / `.js` 后门 / 带 `/` 的 key 一律不查。
pub(crate) fn is_bare_plugin_name(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with(".js")
        && !name.contains('/')
        && !name.contains('\\')
        && name != "."
        && name != ".."
}

/// 相对名 → 绝对路径的**纯函数**(便于单测,不碰全局)。
///
/// 从**后往前**找第一个存在的:后加的根覆盖先加的(用户覆盖内置)。
/// 一个都不存在时回落到**最后一个根** —— 报错信息指向用户目录,更贴近实际。
pub(crate) fn resolve_in(roots: &[PathBuf], key: &str) -> Option<PathBuf> {
    if Path::new(key).is_absolute() {
        return Some(PathBuf::from(key));
    }
    for r in roots.iter().rev() {
        let p = r.join(key);
        if p.exists() {
            return Some(p);
        }
    }
    roots.last().map(|r| r.join(key))
}

// ── 静态 manifest（`<name>/plugin.json`）──────────────────────────────
//
// 目的：宿主在**执行插件代码之前**知道入口（`main`）与声明面。
// 读取规则与加载解析完全一致：多根从后往前（用户层优先）；**目录级覆盖**——
// 用户层同名目录**提供了入口**（`plugin.js` 或 `plugin.json`）就以它为准；
// 只有 helper 文件、没有入口的目录不会遮住内置插件（与加载解析同口径）。
// 绝不把"用户的入口 + 内置的 manifest"拼在一起。

/// 静态 manifest 的解析结果：`Err` 也缓存（`:plugin list` 要能展示错误）。
pub(crate) type StaticManifestLookup =
    Result<Option<(PathBuf, crate::types::PluginStaticManifest)>, String>;

/// 静态 manifest 决定的一个插件入口。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StaticEntry {
    /// 加载 key（相对插件根，如 `demo/src/main.js`）
    pub key: String,
    /// 提供根（用户层 / 内置层）
    pub root: PathBuf,
    /// 已经校验过的 manifest
    pub manifest: crate::types::PluginStaticManifest,
}

/// `helix.plugin.manifests()` 的一行（按插件名排序）。
#[derive(Debug, Clone)]
pub(crate) struct StaticManifestInfo {
    pub name: String,
    pub root: PathBuf,
    /// `None` = 该插件没有 `plugin.json`（旧约定）
    pub manifest: Option<crate::types::PluginStaticManifest>,
    /// 解析出的入口 key；manifest 非法 ⇒ `None`
    pub entry: Option<String>,
    pub error: Option<String>,
    /// 入口脚本是否已经真正加载（lazy 插件的“已激活”状态）
    pub loaded: bool,
    /// manifest 只靠 `onCommand:` 激活且尚未加载
    pub lazy: bool,
    /// Resolved runtime policy for diagnostics (`None` when manifest is missing/invalid).
    pub effective_runtime: Option<helix_protocol::RuntimeKind>,
}

impl StaticManifestInfo {
    pub(crate) fn to_json(&self) -> serde_json::Value {
        let m = self.manifest.as_ref();
        let runtime_str = |runtime: helix_protocol::RuntimeKind| match runtime {
            helix_protocol::RuntimeKind::InProcess => "inprocess",
            helix_protocol::RuntimeKind::Process => "process",
        };
        serde_json::json!({
            "name": &self.name,
            "root": self.root.to_string_lossy(),
            "has_manifest": m.is_some(),
            "loaded": self.loaded,
            "lazy": self.lazy,
            "entry": &self.entry,
            "main": m.and_then(|m| m.main.clone()),
            "version": m.and_then(|m| m.version.clone()),
            "runtime": m.and_then(|m| m.runtime.map(runtime_str)),
            "effective_runtime": self.effective_runtime.map(runtime_str),
            "schema_version": m.and_then(|m| m.schema_version),
            "min_editor": m.and_then(|m| m.min_editor.clone()),
            "deps": m.map(|m| m.deps.clone()).unwrap_or_default(),
            "permissions": m.and_then(|m| {
                m.permissions.map(|p| serde_json::json!({
                    "process": p.process,
                    "fs_read": p.fs_read,
                    "fs_write": p.fs_write,
                    "editor": p.editor,
                }))
            }),
            "activation_events": m.map(|m| m.activation_events.clone()).unwrap_or_default(),
            "commands": m
                .map(|m| {
                    m.contributes
                        .commands
                        .iter()
                        .map(|c| c.name().to_string())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            "events": m.map(|m| m.contributes.events.clone()).unwrap_or_default(),
            "keymaps": m
                .map(|m| {
                    m.contributes
                        .keymaps
                        .iter()
                        .map(|k| serde_json::json!({
                            "mode": &k.mode,
                            "key": &k.key,
                            "command": &k.command,
                        }))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            "error": &self.error,
        })
    }
}

/// 解析 `main`：只允许落在插件目录内的相对路径。
fn validate_static_main(main: &str) -> Result<(), String> {
    if main.is_empty() {
        return Err("main 不能为空".to_string());
    }
    let p = Path::new(main);
    if p.is_absolute() {
        return Err(format!("main={main:?} 必须是相对路径"));
    }
    if p.components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(format!("main={main:?} 不能包含 `..`、`.`、根或前缀"));
    }
    Ok(())
}

/// manifest 中非空的 settings schema（序列化 JSON），供宿主预置配置 schema。
pub(crate) fn manifest_settings_schema(
    manifest: &crate::types::PluginStaticManifest,
) -> Option<String> {
    let settings = &manifest.contributes.settings;
    let obj = settings.as_object()?;
    if obj.is_empty() {
        return None;
    }
    Some(settings.to_string())
}

fn validate_static_manifest(
    name: &str,
    manifest: &crate::types::PluginStaticManifest,
) -> Result<(), String> {
    if manifest.name != name {
        return Err(format!(
            "name={:?} 与插件目录名 {name:?} 不一致",
            manifest.name
        ));
    }
    helix_protocol::ensure_manifest_schema_version(manifest.schema_version)?;
    if let Some(main) = manifest.main.as_deref() {
        validate_static_main(main)?;
    }

    // 激活事件白名单：`onStartup` / `onCommand:<name>` / `onEvent:<name>`
    let mut seen_activation = std::collections::HashSet::new();
    for ev in &manifest.activation_events {
        let ok = ev == "onStartup"
            || ev.strip_prefix("onCommand:").is_some_and(|s| !s.is_empty())
            || ev.strip_prefix("onEvent:").is_some_and(|s| !s.is_empty());
        if !ok {
            return Err(format!(
                "activationEvents 非法（只接受 onStartup / onCommand:<name> / onEvent:<name>）: {ev:?}"
            ));
        }
        if !seen_activation.insert(ev.as_str()) {
            return Err(format!("activationEvents 重复: {ev:?}"));
        }
    }

    // 同一插件内的重复项只报一次 —— 跨插件冲突留给后续诊断。
    let mut seen = std::collections::HashSet::new();
    for cmd in &manifest.contributes.commands {
        if cmd.name().is_empty() {
            return Err("contributes.commands 里有空命令名".to_string());
        }
        if !seen.insert(cmd.name()) {
            return Err(format!("contributes.commands 重复: {:?}", cmd.name()));
        }
    }
    // 声明的每条命令都要有激活路径：`onCommand:<name>`，或 `onStartup`
    let startup = manifest.activation_events.iter().any(|e| e == "onStartup");
    for cmd in &manifest.contributes.commands {
        let activated = manifest
            .activation_events
            .iter()
            .any(|e| e == &format!("onCommand:{}", cmd.name()));
        if !startup && !activated {
            return Err(format!(
                "命令 {:?} 未出现在 activationEvents 的 onCommand: 中（或声明 onStartup）",
                cmd.name()
            ));
        }
    }
    // 反向：每个 onCommand:X 都必须真的贡献了 X（否则桩注册了却没有实现）
    for ev in &manifest.activation_events {
        if let Some(cmd) = ev.strip_prefix("onCommand:") {
            if !seen.contains(cmd) {
                return Err(format!(
                    "activationEvents 的 onCommand:{cmd} 没有对应的 contributes.commands 条目"
                ));
            }
        }
        if let Some(event) = ev.strip_prefix("onEvent:") {
            if !crate::commands::EVENT_WHITELIST.contains(&event) {
                return Err(format!(
                    "activationEvents 的 onEvent:{event} 不在事件白名单里"
                ));
            }
        }
    }

    let mut seen_events = std::collections::HashSet::new();
    for ev in &manifest.contributes.events {
        if !seen_events.insert(ev.as_str()) {
            return Err(format!("contributes.events 重复: {ev:?}"));
        }
    }
    for km in &manifest.contributes.keymaps {
        if !crate::commands::KEYMAP_MODES.contains(&km.mode.as_str()) {
            return Err(format!(
                "keymaps 的 mode={:?} 非法（只接受 normal / insert / select）",
                km.mode
            ));
        }
        if km.key.trim().is_empty() {
            return Err("keymaps 的 key 不能为空".to_string());
        }
        if !seen.contains(km.command.as_str()) {
            return Err(format!(
                "keymaps 指向未贡献的命令 {:?}（先写进 contributes.commands）",
                km.command
            ));
        }
    }
    if !manifest.contributes.settings.is_null() {
        let Some(settings) = manifest.contributes.settings.as_object() else {
            return Err(
                "contributes.settings 必须是对象（key → {type, default, doc}）".to_string(),
            );
        };
        for (key, field) in settings {
            let Some(field_obj) = field.as_object() else {
                return Err(format!("contributes.settings.{key} 必须是对象"));
            };
            let ftype = field_obj
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("string");
            if let Some(default) = field_obj.get("default") {
                if !default.is_null() {
                    crate::config::validate_field(ftype, field_obj, default)
                        .map_err(|e| format!("contributes.settings.{key}: 默认值 {e}"))?;
                }
            }
        }
    }
    Ok(())
}

/// 读取并校验某个插件目录里的 `plugin.json`。
///
/// 不负责多根查找（调用方已经选定提供根）；`None` = 该目录没有 manifest。
fn read_static_manifest_at(
    dir: &Path,
    name: &str,
) -> Result<Option<crate::types::PluginStaticManifest>, String> {
    let manifest_path = dir.join("plugin.json");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    let manifest: crate::types::PluginStaticManifest = serde_json::from_str(&text)
        .map_err(|e| format!("{}: 非法 JSON: {e}", manifest_path.display()))?;
    validate_static_manifest(name, &manifest)
        .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
    Ok(Some(manifest))
}

/// 找**提供该插件入口**的根：从后往前，第一个含 `plugin.js` 或 `plugin.json` 的同名目录。
///
/// 与加载解析同口径：只有 helper 文件、没有入口的目录不算覆盖（否则会遮住内置插件）。
fn static_provider_dir(roots: &[PathBuf], name: &str) -> Option<(PathBuf, PathBuf)> {
    if !is_bare_plugin_name(name) {
        return None;
    }
    for root in roots.iter().rev() {
        let dir = root.join(name);
        if !dir.is_dir() {
            continue;
        }
        if dir.join("plugin.json").is_file() || dir.join("plugin.js").is_file() {
            return Some((root.clone(), dir));
        }
    }
    None
}

/// 读取并校验 `<plugin-root>/<name>/plugin.json`（纯函数，便于单测）。
///
/// 返回 `(提供根, manifest)`；`None` = 没有静态 manifest（走旧约定）。
/// 多个根都含同名入口时，**用户层(末位)优先**。
pub(crate) fn static_manifest_in(
    roots: &[PathBuf],
    name: &str,
) -> Result<Option<(PathBuf, crate::types::PluginStaticManifest)>, String> {
    let Some((root, dir)) = static_provider_dir(roots, name) else {
        return Ok(None);
    };
    let manifest = read_static_manifest_at(&dir, name)?;
    Ok(manifest.map(|m| (root, m)))
}

/// 带宿主编缓的版本（`:plugin-reload` 清空）。
pub(crate) fn static_manifest_cached(st: &HostState, name: &str) -> StaticManifestLookup {
    if let Some(hit) = st.static_manifests.borrow().get(name).cloned() {
        return hit;
    }
    let got = static_manifest_in(plugin_roots(st), name);
    st.static_manifests
        .borrow_mut()
        .insert(name.to_string(), got.clone());
    got
}

/// 清空静态 manifest 缓存（插件重载 / 插件根变更时）。
pub(crate) fn clear_static_manifests(st: &HostState) {
    st.static_manifests.borrow_mut().clear();
}

/// Phase 1/2 的 lazy 判定：manifest 靠 `onCommand:` / `onEvent:` 激活。
///
/// 条件：`activationEvents` 非空 · 不含 `onStartup` · 全部是已知的
/// `onCommand:` / `onEvent:` 前缀。`onStartup` 或缺省 = 立即加载。
pub(crate) fn is_lazy_activation_manifest(m: &crate::types::PluginStaticManifest) -> bool {
    !m.activation_events.is_empty()
        && !m.activation_events.iter().any(|e| e == "onStartup")
        && m.activation_events.iter().all(|e| {
            e.strip_prefix("onCommand:").is_some_and(|s| !s.is_empty())
                || e.strip_prefix("onEvent:").is_some_and(|s| !s.is_empty())
        })
}

/// 命令桩是否已经注册过（避免重复 `helix.load` 反复注册）。
pub(crate) fn lazy_registered(st: &HostState, name: &str) -> bool {
    st.lazy_plugins.borrow().contains(name)
}

pub(crate) fn mark_lazy_registered(st: &HostState, name: &str) {
    st.lazy_plugins.borrow_mut().insert(name.to_string());
}

/// 已注册命令桩、尚未激活的 lazy 插件名。
///
/// `unload_all` 需要它们：这类插件不在 `loaded_scripts`、也没有运行时 manifest，
/// 否则 `:plugin-reload` 会留下旧命令桩/键位。
pub(crate) fn lazy_plugin_names(st: &HostState) -> Vec<String> {
    st.lazy_plugins.borrow().iter().cloned().collect()
}

/// 登记一个事件激活项（`onEvent:save` ⇒ save 触发时加载该插件）。
/// 同一插件对同一事件只记一次（manifest 校验已拒绝重复 activationEvents）。
pub(crate) fn register_lazy_event(st: &HostState, event: &str, name: &str) {
    let mut map = st.lazy_events.borrow_mut();
    let list = map.entry(event.to_string()).or_default();
    if !list.iter().any(|n| n == name) {
        list.push(name.to_string());
    }
}

/// 某个事件需要激活的插件（按注册顺序；空 = 没有）。
pub(crate) fn lazy_event_plugins(st: &HostState, event: &str) -> Vec<String> {
    st.lazy_events
        .borrow()
        .get(event)
        .cloned()
        .unwrap_or_default()
}

/// 是否在激活时失败过（失败后不再重试，直到 `:plugin-reload`）。
pub(crate) fn lazy_failed(st: &HostState, name: &str) -> bool {
    st.lazy_failed.borrow().contains(name)
}

pub(crate) fn mark_lazy_failed(st: &HostState, name: &str) {
    st.lazy_failed.borrow_mut().insert(name.to_string());
}

/// 卸载单个插件时清掉它的 lazy 状态（命令桩由属主回收负责）。
pub(crate) fn forget_lazy_plugin(st: &HostState, name: &str) {
    st.lazy_plugins.borrow_mut().remove(name);
    st.lazy_failed.borrow_mut().remove(name);
    let mut events = st.lazy_events.borrow_mut();
    events.retain(|_, list| {
        list.retain(|n| n != name);
        !list.is_empty()
    });
}

/// `:plugin-reload` 的瞬态清理：所有 lazy 插件重新从 init.js 注册。
pub(crate) fn clear_lazy_state(st: &HostState) {
    st.lazy_plugins.borrow_mut().clear();
    st.lazy_events.borrow_mut().clear();
    st.lazy_failed.borrow_mut().clear();
}

fn entry_from_manifest(
    name: &str,
    root: &Path,
    manifest: crate::types::PluginStaticManifest,
) -> Result<StaticEntry, String> {
    let dir = root.join(name);
    let main = manifest.main.as_deref().unwrap_or("plugin.js");
    validate_static_main(main)?;
    let entry = dir.join(main);
    if !entry.is_file() {
        return Err(format!(
            "{}: main={main:?} 指向的入口不存在（不会静默回退 plugin.js）",
            dir.join("plugin.json").display()
        ));
    }
    // 符号链接兜底：解析后仍须落在插件目录内。
    let real_dir = dir.canonicalize().map_err(|e| e.to_string())?;
    let real_entry = entry.canonicalize().map_err(|e| e.to_string())?;
    if !real_entry.starts_with(&real_dir) {
        return Err(format!("main={main:?} 解析后落在插件目录之外"));
    }
    Ok(StaticEntry {
        key: format!("{name}/{main}"),
        root: root.to_path_buf(),
        manifest,
    })
}

/// 静态 manifest 的入口；无 manifest ⇒ `None`（旧路径）。
///
/// `main` 缺省 = `plugin.js`。声明了 `main` 但文件不存在 ⇒ **报错**：
/// 静默回退 `plugin.js` 会让人以为改的入口生效了，实际跑的是另一个文件。
#[cfg(test)]
pub(crate) fn static_entry_in(
    roots: &[PathBuf],
    name: &str,
) -> Result<Option<StaticEntry>, String> {
    match static_manifest_in(roots, name)? {
        Some((root, manifest)) => entry_from_manifest(name, &root, manifest).map(Some),
        None => Ok(None),
    }
}

/// 带宿主编缓的入口解析（加载路径用）。
pub(crate) fn static_entry_cached(
    st: &HostState,
    name: &str,
) -> Result<Option<StaticEntry>, String> {
    match static_manifest_cached(st, name)? {
        Some((root, manifest)) => entry_from_manifest(name, &root, manifest).map(Some),
        None => Ok(None),
    }
}

/// 扫描所有插件目录的静态 manifest（按插件名排序；用户层覆盖内置层）。
///
/// 这是 `helix.plugin.manifests()` / `:plugin list` 的数据源。没有 `plugin.json`
/// 的旧插件也会列出（`manifest: null`），便于对比“哪些还停在旧约定”。
pub(crate) fn scan_static_manifests(st: &HostState) -> Vec<StaticManifestInfo> {
    let roots = plugin_roots(st);
    // 先收集"哪些名字像插件目录"（含 plugin.js 或 plugin.json），后加的根覆盖前面的。
    let mut dirs: std::collections::BTreeMap<String, PathBuf> = std::collections::BTreeMap::new();
    for root in roots {
        let Ok(rd) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_bare_plugin_name(&name) {
                continue;
            }
            if path.join("plugin.js").is_file() || path.join("plugin.json").is_file() {
                dirs.insert(name, root.clone());
            }
        }
    }

    let entry_loaded = |key: Option<&str>| {
        key.is_some_and(|k| {
            crate::host::with_loaded_scripts_in(st, |s| s.iter().any(|(n, _)| n == k))
        })
    };
    dirs.into_iter()
        .map(
            |(name, fallback_root)| match static_manifest_cached(st, &name) {
                Ok(Some((root, manifest))) => {
                    match entry_from_manifest(&name, &root, manifest.clone()) {
                        Ok(entry) => {
                            let loaded = entry_loaded(Some(&entry.key));
                            let lazy = is_lazy_activation_manifest(&manifest) && !loaded;
                            let effective_runtime =
                                Some(manifest.effective_runtime(is_builtin_root_in(st, &root)));
                            StaticManifestInfo {
                                name,
                                root,
                                manifest: Some(manifest),
                                entry: Some(entry.key),
                                error: None,
                                loaded,
                                lazy,
                                effective_runtime,
                            }
                        }
                        Err(error) => StaticManifestInfo {
                            effective_runtime: Some(
                                manifest.effective_runtime(is_builtin_root_in(st, &root)),
                            ),
                            name,
                            root,
                            manifest: Some(manifest),
                            entry: None,
                            error: Some(error),
                            loaded: false,
                            lazy: false,
                        },
                    }
                }
                Ok(None) => StaticManifestInfo {
                    name,
                    root: fallback_root,
                    manifest: None,
                    entry: None,
                    error: None,
                    loaded: false,
                    lazy: false,
                    effective_runtime: None,
                },
                Err(error) => StaticManifestInfo {
                    name,
                    root: fallback_root,
                    manifest: None,
                    entry: None,
                    error: Some(error),
                    loaded: false,
                    lazy: false,
                    effective_runtime: None,
                },
            },
        )
        .collect()
}

/// 静态 manifest 的入口 key → 插件名（`filetree/src/main.js` ⇒ `filetree`）。
///
/// 只用于**属主回收**（`:plugin-unload`）这类按脚本 key 反查插件名的路径；
/// 普通 `<name>/plugin.js` 仍由 `permissions::plugin_name_from_key` 处理。
pub(crate) fn plugin_name_for_entry_key_in(roots: &[PathBuf], key: &str) -> Option<String> {
    let (name, rel) = key.split_once('/')?;
    if !is_bare_plugin_name(name) {
        return None;
    }
    let (_, manifest) = static_manifest_in(roots, name).ok().flatten()?;
    let main = manifest.main.as_deref().unwrap_or("plugin.js");
    (rel == main).then(|| name.to_string())
}

pub(crate) fn plugin_name_for_entry_key_in_st(st: &HostState, key: &str) -> Option<String> {
    plugin_name_for_entry_key_in(plugin_roots(st), key)
}

// ── 插件文件删除(§12.2 的唯一新接口)──────────────────────────────
// **必须限域**:`remove_files` 那类操作的输入来自 manifest(可被插件/用户改动),
// 若允许任意路径,一次笔误就能删掉插件目录之外的东西。所以:
//   ① 只接受**相对路径**;绝对路径直接拒绝
//   ② 拒绝任何含 `..` 的段(防穿越)
//   ③ 解析**只走插件根**(与加载同一套多根),命中后删除
// 返回:Ok(true) 删掉了 · Ok(false) 本来就不存在 · Err(原因)

/// 纯函数版(吃 roots)便于单测:校验 + 限域删除。
/// 插件根内相对路径的统一校验：拒绝空、绝对、`.`、`..`、根/前缀.
/// 返回 `Err` 时调用方原样上抛（错误串带 API 名，便于定位）。
fn check_plugin_rel(api: &str, rel: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("{api}({rel:?}): {why}"));
    if rel.is_empty() {
        return bad("路径不能为空");
    }
    if rel.split(['/', '\\']).any(|seg| seg == "." || seg == "..") {
        return bad("路径不能含 `.`/`..` 段");
    }
    if Path::new(rel).is_absolute() {
        return bad("只接受相对路径");
    }
    let mut normal = 0;
    for c in Path::new(rel).components() {
        match c {
            std::path::Component::Normal(_) => normal += 1,
            std::path::Component::CurDir => return bad("路径不能是 `.` 或含 `.` 段"),
            std::path::Component::ParentDir => return bad("路径不能含 `..`"),
            _ => return bad("只接受相对路径"),
        }
    }
    if normal == 0 {
        return bad("路径必须包含至少一个普通段");
    }
    Ok(())
}

pub(crate) fn remove_plugin_file_in(roots: &[PathBuf], rel: &str) -> Result<bool, String> {
    check_plugin_rel("helix.remove_plugin_file", rel)?;
    let bad = |why: &str| Err(format!("helix.remove_plugin_file({rel:?}): {why}"));
    // 从后往前找(与 resolve_in 同序:用户层覆盖内置层)
    for r in roots.iter().rev() {
        let p = r.join(rel);
        if !p.exists() {
            continue;
        }
        // 双保险:解析后仍须落在该根之下(符号链接/奇怪路径的最后一道闸)
        let real_root = r.canonicalize().map_err(|e| format!("{e}"))?;
        let real_p = p.canonicalize().map_err(|e| format!("{e}"))?;
        if !real_p.starts_with(&real_root) {
            return bad("解析后落在插件根之外");
        }
        return if real_p.is_dir() {
            std::fs::remove_dir_all(&real_p)
                .map(|_| true)
                .map_err(|e| format!("{e}"))
        } else {
            std::fs::remove_file(&real_p)
                .map(|_| true)
                .map_err(|e| format!("{e}"))
        };
    }
    Ok(false) // 本来就不存在 → 幂等
}

/// 用当前插件根（显式宿主）
pub(crate) fn remove_plugin_file_in_st(st: &HostState, rel: &str) -> Result<bool, String> {
    remove_plugin_file_in(plugin_roots(st), rel)
}

// ── 插件文件写入(§12.2:`install` 需要)────────────────────────────
// 与删除同一套限域:**相对路径** · 拒 `..` · 只落插件根之内。
// 不同点:写入有明确目标 —— **用户层(最后一个根)**,因为覆盖优先级在末位
// (见 `resolve_in` 的 `rev()`),装到内置层既无意义也可能没权限。
// 父目录**按需创建**:实测 `helix-js` 原本没有任何建目录 API,连单文件安装都做不了。

/// Verify the destination (and each existing ancestor) resolves inside `root`,
/// rejecting symlinked destinations before writing/copying.
fn ensure_contained_destination(root: &Path, p: &Path) -> Result<(), String> {
    let real_root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut ancestor = p.parent();
    while let Some(a) = ancestor {
        if a.exists() {
            break;
        }
        ancestor = a.parent();
    }
    if let Some(a) = ancestor {
        let real_a = a.canonicalize().map_err(|e| e.to_string())?;
        if !real_a.starts_with(&real_root) {
            return Err("目标路径解析后落在插件根之外".to_string());
        }
    }
    if let Ok(meta) = std::fs::symlink_metadata(p) {
        if meta.file_type().is_symlink() {
            return Err("目标路径是符号链接".to_string());
        }
        if meta.file_type().is_file() {
            let real_p = p.canonicalize().map_err(|e| e.to_string())?;
            if !real_p.starts_with(&real_root) {
                return Err("目标路径解析后落在插件根之外".to_string());
            }
        }
    }
    Ok(())
}

/// 纯函数版(吃 roots)便于单测:校验 + 写入 + 按需建父目录。返回写入的绝对路径。
pub(crate) fn write_plugin_file_in(
    roots: &[PathBuf],
    rel: &str,
    text: &str,
) -> Result<PathBuf, String> {
    check_plugin_rel("helix.write_plugin_file", rel)?;
    let root = roots
        .last()
        .ok_or_else(|| "helix.write_plugin_file: 没有可写的插件根(未推入?)".to_string())?;
    let p = root.join(rel);
    ensure_contained_destination(root, &p)?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let real_root = root.canonicalize().map_err(|e| e.to_string())?;
        let real_parent = parent.canonicalize().map_err(|e| e.to_string())?;
        if !real_parent.starts_with(&real_root) {
            return Err("目标父目录解析后落在插件根之外".to_string());
        }
    }
    std::fs::write(&p, text).map_err(|e| e.to_string())?;
    Ok(p)
}

/// 用当前插件根（显式宿主）
pub(crate) fn write_plugin_file_in_st(
    st: &HostState,
    rel: &str,
    text: &str,
) -> Result<PathBuf, String> {
    write_plugin_file_in(plugin_roots(st), rel, text)
}

/// **字节级**复制到用户层插件根内（`helix.copy_plugin_file`）。
///
/// `write_plugin_file` 只收文本；插件目录里的图标/二进制资源若走它会被 UTF-8 lossy
/// 破坏。这里用 `fs::copy` 原样搬字节，同时沿用同一套限域校验（相对路径、无 `..`、
/// 只落最后一个根）。返回写入的绝对路径。
pub(crate) fn copy_plugin_file_in(
    roots: &[PathBuf],
    src: &str,
    rel: &str,
) -> Result<PathBuf, String> {
    check_plugin_rel("helix.copy_plugin_file", rel)?;
    let root = roots
        .last()
        .ok_or_else(|| "helix.copy_plugin_file: 没有可写的插件根(未推入?)".to_string())?;
    let p = root.join(rel);
    ensure_contained_destination(root, &p)?;
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let real_root = root.canonicalize().map_err(|e| e.to_string())?;
        let real_parent = parent.canonicalize().map_err(|e| e.to_string())?;
        if !real_parent.starts_with(&real_root) {
            return Err("目标父目录解析后落在插件根之外".to_string());
        }
    }
    std::fs::copy(src, &p).map_err(|e| format!("copy_plugin_file({src:?} → {rel:?}): {e}"))?;
    Ok(p)
}

pub(crate) fn copy_plugin_file_in_st(
    st: &HostState,
    src: &str,
    rel: &str,
) -> Result<PathBuf, String> {
    copy_plugin_file_in(plugin_roots(st), src, rel)
}

/// 相对名 → **(绝对路径, 提供它的根)**。从后往前找第一个存在的 = 后加的根覆盖先加的。
/// 绝对路径没有"根"的概念(返回空 Path)。
pub(crate) fn resolve_in_with_root(roots: &[PathBuf], key: &str) -> Option<(PathBuf, PathBuf)> {
    if Path::new(key).is_absolute() {
        return Some((PathBuf::from(key), PathBuf::new()));
    }
    for r in roots.iter().rev() {
        let p = r.join(key);
        if p.exists() {
            return Some((p, r.clone()));
        }
    }
    roots.last().map(|r| (r.join(key), r.clone()))
}

/// **目录级覆盖(规格 §4-2)**:优先在 `pref`(提供当前插件的那个根)内解析,
/// 找不到再按正常多根顺序。
///
/// 语义取舍:这里选的是 **prefer(自身根优先)** 而不是 strict(只在自身根内)。
/// 因为共享库是**独立插件**(§4-3 的 deps 用插件名),strict 会让用户插件
/// 用不到内置的共享库。prefer 已经解决"用户的 plugin.js + 内置的同名 sibling"这种
/// 版本不匹配的混合体 —— 那是 §4-2 真正要治的病。
pub(crate) fn resolve_in_pref(
    roots: &[PathBuf],
    key: &str,
    pref: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(pref) = pref {
        if !pref.as_os_str().is_empty() {
            let p = pref.join(key);
            if p.exists() {
                return Some(p);
            }
        }
    }
    resolve_in(roots, key)
}

/// 相对名 → 绝对路径(显式宿主插件根)
pub(crate) fn resolve_plugin_path_in(st: &HostState, key: &str) -> Option<PathBuf> {
    // 目录级覆盖(§4-2):优先在"提供当前插件的那个根"内解析
    let pref = current_load_root(st);
    resolve_in_pref(plugin_roots(st), key, pref.as_deref())
}

/// 终端实例注册表(pty_id → (view_id, cmd);`term_kill(pty_id)` 清理、`term_list` 查询)。
/// 1b:存进宿主字段(这张表的键是 pty id,但状态本就属于某个宿主)。
///
/// 非 unix 下没有 pty ⇒ 无人调用(但函数本身是跨平台注册表的一部分,不整个 cfg 掉)
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn register_term(st: &HostState, pty_id: u64, view_id: u64, cmd: String) {
    st.open_terms.borrow_mut().insert(pty_id, (view_id, cmd));
}

pub(crate) fn unregister_term(st: &HostState, pty_id: u64) {
    st.open_terms.borrow_mut().remove(&pty_id);
}

/// 当前打开的终端列表（view_id, cmd）。键是 pty_id：term_kill(pty_id) 能删对。
pub(crate) fn list_terms(st: &HostState) -> Vec<(u64, String)> {
    st.open_terms
        .borrow()
        .values()
        .map(|(view_id, cmd)| (*view_id, cmd.clone()))
        .collect()
}
// 事件通道与 pty 表存 `HostState`（按会话隔离）；worker 线程只持有 Send 发送端。
// 原 thread_local 在并发测试/多会话下会串或丢；迁入会话后主线程 drain 自己那份。

/// 访问 TERM_CALLBACKS：同上（内容泄漏）
pub(crate) fn with_terms<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<u64, TermCallbacks>) -> T,
) -> T {
    f(&mut st.terms.borrow_mut())
}

/// 访问 TERM_PROMISES（run_async 的 promise 解析函数注册表）：同上（内容泄漏）
pub(crate) fn with_term_promises<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<u64, ResolvingFunctions>) -> T,
) -> T {
    f(&mut st.term_promises.borrow_mut())
}

/// 访问 ASYNC_PROMISES（异步 fs 的 promise 解析函数注册表）：同上（内容泄漏）
/// 异步 Promise 表访问器。**显式**取态(L3)
pub(crate) fn with_async_promises<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<u64, ResolvingFunctions>) -> T,
) -> T {
    f(&mut st.async_promises.borrow_mut())
}

/// 访问 LSP_PROMISES（helix.lsp.* 的 promise 解析函数注册表）：同上（内容泄漏）
pub(crate) fn with_lsp_promises<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<u64, ResolvingFunctions>) -> T,
) -> T {
    f(&mut st.lsp_promises.borrow_mut())
}

/// 取走并清空 echo 消息队列
/// 显式宿主版（**与弹层/回调同一份宿主**；隐式解析在多宿主下会拿到另一条队列 ——
/// 实测：核心弹窗的 `on_cancel` echo 了，状态栏却是空的）。
pub fn take_messages_in(st: &HostState) -> Vec<String> {
    let _ = st;
    crate::host::with_messages_for(st, std::mem::take)
}

#[cfg(test)]
pub fn take_messages() -> Vec<String> {
    // 取走:队列按宿主隔离(T1 步骤 2);无宿主 ⇒ 空(**不得** init —— 那会建整个引擎)
    crate::host::try_with_messages(std::mem::take).unwrap_or_default()
}

/// 设置布局目录(同上:进宿主字段)。同宿主重复设置 = 覆盖(T5-a 的"首设生效"曾导致并行串台)。
pub fn set_layouts_dir(st: &HostState, dir: PathBuf) {
    let leaked: &'static PathBuf = Box::leak(Box::new(dir));
    *st.layouts_dir.borrow_mut() = Some(leaked);
}

/// 当前宿主的布局目录;未设置 ⇒ `None`
pub(crate) fn layouts_dir(st: &HostState) -> Option<&'static PathBuf> {
    *st.layouts_dir.borrow()
}

/// 设置用户配置目录(进宿主字段;同宿主重复设置 = 覆盖)。
pub fn set_config_dir(st: &HostState, dir: PathBuf) {
    let leaked: &'static PathBuf = Box::leak(Box::new(dir));
    *st.config_dir.borrow_mut() = Some(leaked);
}

/// 当前宿主的用户配置目录;未设置 ⇒ `None`
pub(crate) fn config_dir(st: &HostState) -> Option<&'static PathBuf> {
    *st.config_dir.borrow()
}

/// 宿主用户配置目录快照（用于给协议 worker 注入同一套 config dir）。
pub fn config_dir_snapshot_in(st: &HostState) -> Option<PathBuf> {
    config_dir(st).cloned()
}

/// 显式会话版本：读当前布局 dump(还没缓存过 → 空串)
pub(crate) fn layout_json_in(st: &HostState) -> String {
    st.layout.borrow().clone()
}

pub fn cache_layout(st: &HostState, json: &str) {
    *st.layout.borrow_mut() = json.to_string();
    bump_session_revision(st);
}

/// 会话级修订号递增（任意快照/布局发布后调用）。
pub(crate) fn bump_session_revision(st: &HostState) {
    st.session_revision
        .set(st.session_revision.get().wrapping_add(1));
}

/// 主题/图标修订号递增（主题切换或图标表变更后调用）。
pub fn bump_theme_revision_in(st: &HostState) {
    st.theme_revision
        .set(st.theme_revision.get().wrapping_add(1));
}

/// 按键频率修订号递增（成功记录一条键序列后调用）。
pub fn bump_frecency_revision_in(st: &HostState) {
    st.frecency_revision
        .set(st.frecency_revision.get().wrapping_add(1));
}

pub fn config_revision_in(st: &HostState) -> u64 {
    st.config_revision.get()
}

pub fn theme_revision_in(st: &HostState) -> u64 {
    st.theme_revision.get()
}

pub fn frecency_revision_in(st: &HostState) -> u64 {
    st.frecency_revision.get()
}

pub fn panes_revision_in(st: &HostState) -> u64 {
    st.panes_revision.get()
}

/// 读取某类快照上次发布的修订号。
pub fn snapshot_published_revision_in(st: &HostState, kind: SnapshotKind) -> Option<u64> {
    st.snapshot_published.get()[kind.index()]
}

/// 记录某类快照已发布到指定修订号。
pub fn set_snapshot_published_in(st: &HostState, kind: SnapshotKind, revision: u64) {
    let mut published = st.snapshot_published.get();
    published[kind.index()] = Some(revision);
    st.snapshot_published.set(published);
    bump_session_revision(st);
}

/// 写入打开文档序列化缓存(helix-term 每帧更新;buffers/current_buffer 读取)
/// 打开文档快照(**宿主字段**;1b:原是一张 `HashMap<宿主key, String>` 的进程级键表)。
/// 每帧写 ⇒ 存宿主里、读时 clone;**不做 `Box::leak`**(那会无限增长)。
/// 历史:键表时代并行跑会读到别人的快照(实测 `buffer_traversal_and_focus` 拿到 z.txt)。
pub fn cache_buffers(st: &HostState, json: &str) {
    *st.buffers.borrow_mut() = json.to_string();
    bump_snapshot_epoch(st);
    let (b, d) = st.serialized.get();
    st.serialized.set((b + 1, d));
}

/// 标记 buffers/windows/panes 快照已变化。对象注册表在 JS 读取时按这个版本惰性对账。
pub(crate) fn bump_snapshot_epoch(st: &HostState) {
    st.snapshot_epoch
        .set(st.snapshot_epoch.get().wrapping_add(1));
}

/// 写入窗口（View）快照；`helix.window.*` 与对象关系查询读取。
pub fn cache_windows(st: &HostState, json: &str) {
    *st.windows.borrow_mut() = json.to_string();
    bump_snapshot_epoch(st);
    bump_session_revision(st);
}

/// 显式会话版本：窗口快照（并标记有人读取）。
pub(crate) fn windows_json_in(st: &HostState) -> String {
    note_snapshot_read(st, SnapshotKind::Windows);
    st.windows.borrow().clone()
}

/// 写入原生命令元数据（启动时一次；静态数据，不参与 snapshot epoch）。
pub(crate) fn cache_native_commands(st: &HostState, json: &str) {
    *st.native_commands.borrow_mut() = json.to_string();
}

/// 写入核心 keymap 展开快照（启动 / config reload / MapKey 后刷新；静态数据，不参与 epoch）。
pub(crate) fn cache_keymaps(st: &HostState, json: &str) {
    *st.keymaps.borrow_mut() = json.to_string();
}

/// 写入"布局用的折叠快照"(`{"<绝对路径>": [[start,end],...]}`;helix-term 每帧更新)。
/// `helix.layout.get()` / `save()` 会把它并进布局 JSON —— 这样命名布局能带上折叠态。
pub fn cache_layout_folds(st: &HostState, json: &str) {
    *st.layout_folds.borrow_mut() = json.to_string();
    bump_session_revision(st);
}

/// 显式会话版本：布局用的折叠快照(还没缓存过 → 空串；并标记有人读取)
pub(crate) fn layout_folds_json_in(st: &HostState) -> String {
    note_snapshot_read(st, SnapshotKind::LayoutFolds);
    st.layout_folds.borrow().clone()
}

/// 显式会话版本：pane 清单快照(还没缓存过 → 空串)。
pub(crate) fn panes_json_in(st: &HostState) -> String {
    note_snapshot_read(st, SnapshotKind::Panes);
    st.panes.borrow().clone()
}

/// 显式会话版本：平级模式快照(还没缓存过 → 空串)。
pub(crate) fn pane_mode_json_in(st: &HostState) -> String {
    st.pane_mode.borrow().clone()
}

/// 当前宿主的打开文档快照(还没缓存过 → 空串)。
/// `helix.buffer.list()` / `helix.buffer.current()` 的**唯一读取口** ⇒ 分桶时只改这里。
/// 写入折叠快照(helix-term 每帧更新;`helix.fold.list()` 读取)
pub fn cache_folds(st: &HostState, json: &str) {
    *st.folds.borrow_mut() = json.to_string();
    bump_session_revision(st);
}

/// 显式会话版本：折叠快照(还没缓存过 → 空串；并标记有人读取)
pub(crate) fn folds_json_in(st: &HostState) -> String {
    note_snapshot_read(st, SnapshotKind::Folds);
    st.folds.borrow().clone()
}

/// 显式会话版本：打开文档快照（并标记有人读取）。
pub(crate) fn buffers_json_in(st: &HostState) -> String {
    note_snapshot_read(st, SnapshotKind::Buffers);
    st.buffers.borrow().clone()
}

/// 写入平级模式快照(模式切换时由 helix-term 调用)
/// 写入 pane 清单快照(布局变更时由 helix-term 调用)
/// pane 清单快照(宿主字段;1b 同上)。布局变更时写,`helix.pane.list()` 读。
pub fn cache_panes(st: &HostState, json: &str) {
    let mut slot = st.panes.borrow_mut();
    if slot.as_str() != json {
        *slot = json.to_string();
        st.panes_revision
            .set(st.panes_revision.get().wrapping_add(1));
    }
    drop(slot);
    bump_snapshot_epoch(st);
    bump_session_revision(st);
}

/// 写输入层徽标串（`DEBUG│PANE`）。只在变化时写（compositor 每帧调）。
pub fn cache_input_badges(st: &HostState, badges: &str) {
    let mut slot = st.input_badges.borrow_mut();
    if slot.as_str() != badges {
        *slot = badges.to_string();
    }
}

/// 缓存"当前插件层的作用域"（compositor 每帧推；空串 = 不在插件层）
pub fn cache_active_scope(st: &HostState, scope: &str) {
    let mut slot = st.active_scope.borrow_mut();
    if slot.as_str() != scope {
        *slot = scope.to_string();
    }
}

/// `helix.keymap.active_scope()`：当前占着键盘的插件作用域名（`null` = 不在插件层）。
pub(crate) fn js_active_scope(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = crate::host::host_state(ctx);
    let name = st.active_scope.borrow().clone();
    Ok(if name.is_empty() {
        JsValue::null()
    } else {
        JsValue::from(boa_engine::JsString::from(name))
    })
}

/// `helix.input_badges()`：当前输入层徽标串（`DEBUG│PANE`，空串 = 没有层）。
/// `helix.key_frecency()` 的数据源（由 helix-term 注入：它才知道按键统计）。
///
/// 为什么是**回调**而不是缓存值：统计随每次按键变化，缓存就得每键序列化一遍
/// （512 条约 10KB）；而真正读它的只有 which-key 渲染提示那一瞬间。
/// 回调存 `HostState.key_frecency_source`（按会话隔离；兼容 shim 无宿主时回落默认宿主）。
pub fn set_key_frecency_source_in(st: &HostState, f: Box<dyn Fn() -> String + Send + Sync>) {
    *st.key_frecency_source.borrow_mut() = Some(f);
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn set_key_frecency_source(f: Box<dyn Fn() -> String + Send + Sync>) {
    crate::host::with_host_ref_or_init(|h| set_key_frecency_source_in(h.state(), f));
}

pub(crate) fn js_key_frecency(
    _this: &boa_engine::JsValue,
    _args: &[boa_engine::JsValue],
    ctx: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    let st = crate::host::host_state(ctx);
    let json = st
        .key_frecency_source
        .borrow()
        .as_ref()
        .map(|f| f())
        .unwrap_or_else(|| "{}".to_string());
    // JSON → JS 对象（非法/空都退化成 `{}`，绝不让 which-key 因为统计坏了而崩）
    Ok(crate::layout_api::js_json_parse(json, ctx, "key_frecency")
        .unwrap_or_else(|_| boa_engine::JsValue::undefined()))
}

pub(crate) fn js_input_badges(
    _this: &boa_engine::JsValue,
    _args: &[boa_engine::JsValue],
    ctx: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    Ok(boa_engine::JsValue::from(boa_engine::JsString::from(
        input_badges_str_in(crate::host::host_state(ctx)),
    )))
}

/// 显式会话版本：读输入层徽标串。
pub(crate) fn input_badges_str_in(st: &HostState) -> String {
    st.input_badges.borrow().clone()
}

/// 平级模式快照(宿主字段;1b 同上)。模式切换时写,`helix.pane_mode.current()/keymap()` 读。
/// 历史:值取自它 ⇒ which-key 曾渲染出**别的用例的**键位(实测 2/2 复现)。
pub fn cache_pane_mode(st: &HostState, json: &str) {
    *st.pane_mode.borrow_mut() = json.to_string();
}

/// 写入当前文档诊断序列化缓存(helix-term **有人读时**才更新;diagnostics 读取)
pub fn cache_diagnostics(st: &HostState, json: &str) {
    *st.diagnostics.borrow_mut() = json.to_string();
    let (b, d) = st.serialized.get();
    st.serialized.set((b, d + 1));
    bump_session_revision(st);
}

/// 显式会话版本：诊断快照（并标记有人读取）。
pub(crate) fn diagnostics_json_in(st: &HostState) -> String {
    note_snapshot_read(st, SnapshotKind::Diagnostics);
    st.diagnostics.borrow().clone()
}

/// 快照种类：帧路径上按兴趣位 + 修订号按需重建。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotKind {
    Buffers,
    Windows,
    Folds,
    LayoutFolds,
    Diagnostics,
    Panes,
}

impl SnapshotKind {
    pub const COUNT: usize = 6;

    fn bit(self) -> u8 {
        match self {
            SnapshotKind::Buffers => 1,
            SnapshotKind::Windows => 2,
            SnapshotKind::Folds => 4,
            SnapshotKind::LayoutFolds => 8,
            SnapshotKind::Diagnostics => 16,
            SnapshotKind::Panes => 32,
        }
    }

    pub fn index(self) -> usize {
        match self {
            SnapshotKind::Buffers => 0,
            SnapshotKind::Windows => 1,
            SnapshotKind::Folds => 2,
            SnapshotKind::LayoutFolds => 3,
            SnapshotKind::Diagnostics => 4,
            SnapshotKind::Panes => 5,
        }
    }
}

/// `helix.revision()`：只读暴露当前会话与各类快照已发布的修订号。
pub(crate) fn revision_json_in(st: &HostState) -> String {
    let published = st.snapshot_published.get();
    let get = |kind: SnapshotKind| published[kind.index()].unwrap_or(0);
    serde_json::json!({
        "session": st.session_revision.get(),
        "buffers": get(SnapshotKind::Buffers),
        "windows": get(SnapshotKind::Windows),
        "folds": get(SnapshotKind::Folds),
        "layout_folds": get(SnapshotKind::LayoutFolds),
        "diagnostics": get(SnapshotKind::Diagnostics),
        "panes": st.panes_revision.get(),
        "config": st.config_revision.get(),
        "theme": st.theme_revision.get(),
        "frecency": st.frecency_revision.get(),
    })
    .to_string()
}

pub(crate) fn js_revision(
    _this: &boa_engine::JsValue,
    _args: &[boa_engine::JsValue],
    ctx: &mut boa_engine::Context,
) -> boa_engine::JsResult<boa_engine::JsValue> {
    let json = revision_json_in(crate::host::host_state(ctx));
    crate::layout_api::js_json_parse(json, ctx, "revision")
}

/// 记下"有人读过这类快照"。**读点自己打标** —— 这是唯一不会漂的时刻
/// (靠 helix-term 猜"哪些插件会读"必然漂,见 R3/R4)。
pub(crate) fn note_snapshot_read(st: &HostState, kind: SnapshotKind) {
    st.snapshot_reads.set(st.snapshot_reads.get() | kind.bit());
}

/// 公开标记某类快照被读取（测试/宿主显式订阅用）。
pub fn mark_snapshot_read_in(st: &HostState, kind: SnapshotKind) {
    note_snapshot_read(st, kind);
}

/// 这类快照有人读吗?(帧路径上每帧问一次;没人读 ⇒ 不序列化)
pub fn snapshot_wanted_in(st: &HostState, kind: SnapshotKind) -> bool {
    st.snapshot_reads.get() & kind.bit() != 0
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn snapshot_wanted(kind: SnapshotKind) -> bool {
    crate::host::try_with_host_ref(|h| snapshot_wanted_in(h.state(), kind)).unwrap_or(false)
}

/// 显式会话版本：序列化次数快照 `(buffers, diagnostics)`。
#[doc(hidden)]
pub fn snapshot_stats_in(st: &HostState) -> (u64, u64) {
    st.serialized.get()
}

/// 旧隐式入口（测试用）。
#[doc(hidden)]
#[cfg(test)]
pub fn snapshot_stats() -> (u64, u64) {
    crate::host::try_with_host_ref(|h| snapshot_stats_in(h.state())).unwrap_or((0, 0))
}

/// `helix.fuzzy.session` 的会话表（按宿主隔离；随 `:plugin-reload` 清空）。
pub(crate) fn with_fuzzy_sessions<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<u64, Vec<String>>) -> T,
) -> T {
    f(&mut st.fuzzy_sessions.borrow_mut())
}

/// 取下一个会话 id（单调，避免 drop 之后复用造成"旧句柄命中新数据"）
pub(crate) fn next_fuzzy_session_id(st: &HostState) -> u64 {
    let c = &st.next_fuzzy_session;
    let id = c.get();
    c.set(id + 1);
    id
}

/// 显式会话版本：取走并清空 UI 请求队列
pub fn take_ui_requests_in(st: &HostState) -> Vec<UiRequest> {
    std::mem::take(&mut *st.ui_requests.borrow_mut())
}

/// 取走并清空当前会话的 UI 请求队列
#[cfg(test)]
pub fn take_ui_requests() -> Vec<UiRequest> {
    crate::host::with_host_ref_or_init(|h| take_ui_requests_in(h.state()))
}

#[cfg(test)]
mod entry_key_tests {
    use super::*;

    /// 加载参数 → 候选 key:三种形态各自的分支(约定 §3.3)
    #[test]
    fn entry_keys_follow_layout_convention() {
        // 裸名 → 先插件入口,再回退旧式 .js
        assert_eq!(
            entry_keys("filetree"),
            vec!["filetree/plugin.js".to_string(), "filetree.js".to_string()],
            "裸名:约定优先,旧式回退"
        );
        // 带 .js → 原样(文件路径后门)
        assert_eq!(entry_keys("lib/icons.js"), vec!["lib/icons.js".to_string()]);
        // 含 / 无 .js → 补 .js(旧行为)
        assert_eq!(
            entry_keys("features/terminal"),
            vec!["features/terminal.js".to_string()]
        );
    }

    /// 裸名解析真的落到 `<name>/plugin.js`(且**用户根覆盖内置根**)
    #[test]
    fn bare_name_resolves_to_plugin_entry_with_user_override() {
        let bundled = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let mk = |dir: &std::path::Path, rel: &str, tag: &str| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, tag).unwrap();
        };
        mk(bundled.path(), "filetree/plugin.js", "bundled");
        mk(user.path(), "filetree/plugin.js", "user");
        mk(bundled.path(), "only-bundled/plugin.js", "b");
        let roots = vec![bundled.path().to_path_buf(), user.path().to_path_buf()];

        let key = entry_keys("filetree")[0].clone();
        let got = resolve_in(&roots, &key).unwrap();
        assert_eq!(
            std::fs::read_to_string(&got).unwrap(),
            "user",
            "用户根必须覆盖内置根"
        );

        // 旧式 `<name>.js` 仍可用(只有它存在时回退到它)
        mk(bundled.path(), "legacy.js", "old");
        assert!(resolve_in(&roots, &entry_keys("legacy")[1])
            .unwrap()
            .exists());
        assert!(
            !resolve_in(&roots, &entry_keys("legacy")[0])
                .unwrap()
                .exists(),
            "legacy 没有 <name>/plugin.js,所以候选 0 不存在 → 加载器会回退候选 1"
        );
    }
}

#[cfg(test)]
mod static_manifest_tests {
    use super::*;

    fn mk(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
    }

    fn manifest(name: &str, extra: &str) -> String {
        let schema = if extra.contains("schema_version") {
            ""
        } else {
            r#","schema_version":3"#
        };
        format!(r#"{{"name":"{name}"{schema}{extra}}}"#)
    }

    /// 没有 `plugin.json` ⇒ 完全走旧路径（`entry_keys` 的二选一），不产生新行为。
    #[test]
    fn no_manifest_keeps_legacy_resolution() {
        let root = tempfile::tempdir().unwrap();
        mk(root.path(), "demo/plugin.js", "old");
        let roots = vec![root.path().to_path_buf()];
        assert_eq!(static_manifest_in(&roots, "demo").unwrap(), None);
        assert_eq!(static_entry_in(&roots, "demo").unwrap(), None);
    }

    #[test]
    fn builtin_plugin_manifests_are_present_and_inprocess() {
        let repo_plugins = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("plugins");
        let user = tempfile::tempdir().unwrap();
        let host = crate::host::JsHost::new();
        set_plugin_roots(host.state(), vec![repo_plugins, user.path().to_path_buf()]);
        let infos = scan_static_manifests(host.state());
        let expected = [
            "arsenal",
            "commandline",
            "dashboard",
            "filetree",
            "picker",
            "plugin-manager",
            "statusline",
            "tutor",
            "which-key",
        ];
        for name in expected {
            let info = infos
                .iter()
                .find(|info| info.name == name)
                .unwrap_or_else(|| {
                    panic!(
                        "missing builtin plugin {name}: {:?}",
                        infos.iter().map(|i| &i.name).collect::<Vec<_>>()
                    )
                });
            assert!(
                info.manifest.is_some(),
                "builtin plugin {name} must ship plugin.json"
            );
            assert_eq!(info.error, None, "builtin manifest {name} must be valid");
            assert_eq!(
                info.effective_runtime,
                Some(helix_protocol::RuntimeKind::InProcess),
                "builtin manifest {name} must resolve inprocess"
            );
            let expected_entry = format!("{name}/plugin.js");
            assert_eq!(
                info.entry.as_deref(),
                Some(expected_entry.as_str()),
                "builtin manifest {name} must resolve its default entry"
            );
            let expected_lazy = matches!(name, "arsenal" | "plugin-manager" | "tutor");
            assert_eq!(
                info.lazy, expected_lazy,
                "command-driven manifests are lazy ({name})"
            );
            assert_eq!(
                info.manifest.as_ref().and_then(|m| m.runtime),
                Some(helix_protocol::RuntimeKind::InProcess),
                "builtin manifest {name} must declare runtime=inprocess"
            );
        }
        assert!(
            infos.iter().all(|info| info.error.is_none()),
            "every bundled manifest must parse cleanly"
        );
    }

    #[test]
    fn manifest_runtime_field_parses_inprocess_and_process() {
        let root = tempfile::tempdir().unwrap();
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","runtime":"process""#),
        );
        let roots = vec![root.path().to_path_buf()];
        let (_, parsed) = static_manifest_in(&roots, "demo").unwrap().unwrap();
        assert_eq!(parsed.runtime, Some(helix_protocol::RuntimeKind::Process));

        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","runtime":"inprocess""#),
        );
        let (_, parsed) = static_manifest_in(&roots, "demo").unwrap().unwrap();
        assert_eq!(parsed.runtime, Some(helix_protocol::RuntimeKind::InProcess));

        mk(root.path(), "demo/plugin.json", &manifest("demo", ""));
        let (_, parsed) = static_manifest_in(&roots, "demo").unwrap().unwrap();
        assert_eq!(parsed.runtime, None);
        assert_eq!(
            parsed.effective_runtime(false),
            helix_protocol::RuntimeKind::Process,
            "third-party plugins default to isolated process runtime"
        );
        assert_eq!(
            parsed.effective_runtime(true),
            helix_protocol::RuntimeKind::InProcess,
            "built-in plugins default to in-process runtime"
        );
    }

    #[test]
    fn manifest_json_reports_declared_and_effective_runtime() {
        let root = tempfile::tempdir().unwrap();
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","runtime":"inprocess""#),
        );
        let host = crate::host::JsHost::new();
        set_plugin_roots(host.state(), vec![root.path().to_path_buf()]);
        let infos = scan_static_manifests(host.state());
        let demo = infos.iter().find(|i| i.name == "demo").unwrap();
        let json = demo.to_json();
        assert_eq!(json["runtime"], "inprocess");
        // Temp root is the user root (third-party); explicit inprocess wins.
        assert_eq!(json["effective_runtime"], "inprocess");

        mk(root.path(), "demo/plugin.json", &manifest("demo", ""));
        clear_static_manifests(host.state());
        let infos = scan_static_manifests(host.state());
        let json = infos.iter().find(|i| i.name == "demo").unwrap().to_json();
        assert!(json["runtime"].is_null());
        assert_eq!(json["effective_runtime"], "process");
    }

    /// `main` 缺省 = `plugin.js`；声明后入口以它为准。
    #[test]
    fn main_controls_entry_and_defaults_to_plugin_js() {
        let root = tempfile::tempdir().unwrap();
        mk(root.path(), "demo/plugin.js", "default");
        mk(root.path(), "demo/plugin.json", &manifest("demo", ""));
        let roots = vec![root.path().to_path_buf()];
        let entry = static_entry_in(&roots, "demo").unwrap().unwrap();
        assert_eq!(entry.key, "demo/plugin.js");
        assert_eq!(entry.root, root.path());

        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","main":"src/main.js""#),
        );
        mk(root.path(), "demo/src/main.js", "main");
        let entry = static_entry_in(&roots, "demo").unwrap().unwrap();
        assert_eq!(entry.key, "demo/src/main.js");
        assert_eq!(entry.root, root.path());
    }

    /// 目录级覆盖：用户层同名目录优先；用户目录**没有** `plugin.json` 时
    /// 不回落到内置的 manifest（避免“用户的 plugin.js + 内置的 main”混合体）。
    #[test]
    fn user_dir_overrides_bundled_manifest_without_mixing() {
        let bundled = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        mk(
            bundled.path(),
            "demo/plugin.json",
            &manifest("demo", r#","main":"src/bundled.js""#),
        );
        mk(bundled.path(), "demo/src/bundled.js", "b");
        mk(
            user.path(),
            "demo/plugin.json",
            &manifest("demo", r#","main":"src/user.js""#),
        );
        mk(user.path(), "demo/src/user.js", "u");
        let roots = vec![bundled.path().to_path_buf(), user.path().to_path_buf()];
        let entry = static_entry_in(&roots, "demo").unwrap().unwrap();
        assert_eq!(entry.key, "demo/src/user.js");
        assert_eq!(entry.root, user.path());

        // 用户目录存在但**没有** manifest（只有 plugin.js）⇒ 不继承内置 manifest，回到旧约定。
        let user2 = tempfile::tempdir().unwrap();
        mk(user2.path(), "demo/plugin.js", "u-old");
        let roots = vec![bundled.path().to_path_buf(), user2.path().to_path_buf()];
        assert_eq!(static_entry_in(&roots, "demo").unwrap(), None);

        // 用户目录只有 helper、没有入口 ⇒ **不遮住**内置插件（与加载解析同口径）。
        let user3 = tempfile::tempdir().unwrap();
        mk(user3.path(), "demo/helper.js", "u-helper");
        let roots = vec![bundled.path().to_path_buf(), user3.path().to_path_buf()];
        let entry = static_entry_in(&roots, "demo").unwrap().unwrap();
        assert_eq!(entry.key, "demo/src/bundled.js");
        assert_eq!(entry.root, bundled.path());
    }

    /// `name` 必须等于目录名；`schema_version` 不能高于编辑器支持。
    #[test]
    fn invalid_name_and_schema_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        mk(root.path(), "demo/plugin.js", "x");
        mk(root.path(), "demo/plugin.json", &manifest("other", ""));
        let roots = vec![root.path().to_path_buf()];
        let err = static_manifest_in(&roots, "demo").unwrap_err();
        assert!(err.contains("不一致"), "{err}");

        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","schema_version":9999"#),
        );
        let err = static_manifest_in(&roots, "demo").unwrap_err();
        assert!(err.contains("schema_version"), "{err}");
    }

    /// `main` 只能是插件目录内的相对路径；声明了却不存在 ⇒ 报错，不静默回退。
    #[test]
    fn main_must_stay_inside_and_exist() {
        let root = tempfile::tempdir().unwrap();
        mk(root.path(), "demo/plugin.js", "default");
        let roots = vec![root.path().to_path_buf()];

        for bad in [r#""/abs.js""#, r#""../escape.js""#, r#""./x.js""#] {
            mk(
                root.path(),
                "demo/plugin.json",
                &manifest("demo", &format!(r#","main":{bad}"#)),
            );
            assert!(
                static_entry_in(&roots, "demo").is_err(),
                "main={bad} 应被拒绝"
            );
        }

        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","main":"src/missing.js""#),
        );
        let err = static_entry_in(&roots, "demo").unwrap_err();
        assert!(err.contains("不存在"), "{err}");
    }

    /// 属主反查：`<name>/<main>` ⇒ `<name>`（`:plugin-unload` 靠它回收脚本清单）。
    #[test]
    fn main_entry_key_maps_back_to_plugin_name() {
        let root = tempfile::tempdir().unwrap();
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","main":"src/main.js""#),
        );
        mk(root.path(), "demo/src/main.js", "x");
        let roots = vec![root.path().to_path_buf()];
        assert_eq!(
            plugin_name_for_entry_key_in(&roots, "demo/src/main.js"),
            Some("demo".to_string())
        );
        assert_eq!(plugin_name_for_entry_key_in(&roots, "demo/other.js"), None);
    }

    #[test]
    fn contributes_settings_schema_is_validated_and_seeded() {
        let root = tempfile::tempdir().unwrap();
        mk(root.path(), "demo/plugin.js", "x");
        let roots = vec![root.path().to_path_buf()];
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest(
                "demo",
                r#","contributes":{"settings":{"flag":{"type":"boolean","default":true}}}"#,
            ),
        );
        let (_, parsed) = static_manifest_in(&roots, "demo").unwrap().unwrap();
        let schema = manifest_settings_schema(&parsed).expect("settings schema");
        assert!(schema.contains("\"flag\""));

        mk(
            root.path(),
            "demo/plugin.json",
            &manifest(
                "demo",
                r#","contributes":{"settings":{"flag":{"type":"number","default":"oops"}}}"#,
            ),
        );
        let err = static_manifest_in(&roots, "demo").unwrap_err();
        assert!(err.contains("contributes.settings.flag"), "{err}");

        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","contributes":{"settings":[]}"#),
        );
        let err = static_manifest_in(&roots, "demo").unwrap_err();
        assert!(err.contains("contributes.settings 必须是对象"), "{err}");
    }

    /// 激活事件白名单 + 命令必须有激活路径 + keymap 必须指向已贡献命令。
    #[test]
    fn activation_and_contribution_are_validated() {
        let root = tempfile::tempdir().unwrap();
        mk(root.path(), "demo/plugin.js", "x");
        let roots = vec![root.path().to_path_buf()];

        // 命令没有 onCommand:/onStartup ⇒ 非法
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","contributes":{"commands":["demo-cmd"]}"#),
        );
        let err = static_manifest_in(&roots, "demo").unwrap_err();
        assert!(err.contains("未出现在 activationEvents"), "{err}");

        // 补上 onCommand: ⇒ 合法
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest(
                "demo",
                r#","activationEvents":["onCommand:demo-cmd"],"contributes":{"commands":["demo-cmd"]}"#,
            ),
        );
        assert!(static_manifest_in(&roots, "demo").unwrap().is_some());

        // 未知前缀 ⇒ 非法
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest("demo", r#","activationEvents":["onWhatever:demo"]"#),
        );
        let err = static_manifest_in(&roots, "demo").unwrap_err();
        assert!(err.contains("activationEvents 非法"), "{err}");

        // onEvent 不在事件白名单 ⇒ 非法
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest(
                "demo",
                r#","activationEvents":["onEvent:not-a-real-event"]"#,
            ),
        );
        let err = static_manifest_in(&roots, "demo").unwrap_err();
        assert!(err.contains("不在事件白名单"), "{err}");

        // keymap 指向未贡献的命令 ⇒ 非法
        mk(
            root.path(),
            "demo/plugin.json",
            &manifest(
                "demo",
                r#","activationEvents":["onStartup"],"contributes":{"keymaps":[{"mode":"normal","key":"space e","command":"nope"}]}"#,
            ),
        );
        let err = static_manifest_in(&roots, "demo").unwrap_err();
        assert!(err.contains("未贡献的命令"), "{err}");
    }
}

#[cfg(test)]
mod dir_override_tests {
    // Windows 上本模块的用例都 gate 成 unix ⇒ 这里允许未使用
    #[cfg_attr(not(unix), allow(unused_imports))]
    use super::*;

    /// §4-2 要治的病:**用户的 plugin.js 不能配内置的同名 sibling**
    #[test]
    fn prefer_root_keeps_plugin_files_together() {
        let bundled = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let mk = |d: &std::path::Path, rel: &str, tag: &str| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, tag).unwrap();
        };
        // 同一插件在两层的文件
        mk(bundled.path(), "plug/plugin.js", "bundled-main");
        mk(bundled.path(), "plug/helper.js", "bundled-helper");
        mk(user.path(), "plug/plugin.js", "user-main");
        let roots = vec![bundled.path().to_path_buf(), user.path().to_path_buf()];

        // 入口:用户层胜(后加的根覆盖)
        let (entry, root) = resolve_in_with_root(&roots, "plug/plugin.js").unwrap();
        assert_eq!(std::fs::read_to_string(&entry).unwrap(), "user-main");
        assert_eq!(root, user.path(), "提供根 = 用户层");

        // 关键:该插件的**其它文件**也必须来自同一个根 —— 而不是回落到内置的 bundled-helper
        // (没有 §4-2 时,helper.js 只在内置层存在 → 会被解析成 bundled-helper,
        //  于是造出"用户的 main + 内置的 helper"这种版本不匹配的混合体)
        let helper = resolve_in_pref(&roots, "plug/helper.js", Some(user.path())).unwrap();
        assert_eq!(
            std::fs::read_to_string(&helper).unwrap(),
            "bundled-helper",
            "用户层没有 helper → prefer 语义下回落到内置(共享/缺省可回落)"
        );
        // 而**用户层有**该文件时,prefer 必须保住同一层
        mk(user.path(), "plug/helper.js", "user-helper");
        let helper = resolve_in_pref(&roots, "plug/helper.js", Some(user.path())).unwrap();
        assert_eq!(
            std::fs::read_to_string(&helper).unwrap(),
            "user-helper",
            "两层都有时,prefer 必须选与入口同层的那份"
        );
    }

    /// 无提供根 / 绝对路径时退回正常顺序
    // Windows:断言把 POSIX 路径语义写死了（`/tmp/...` 在 Windows 上是 drive-relative 绝对路径、
    // `/abs/x` 也算绝对 ⇒ 越界/回退判定不触发）。修法要统一"路径比较"口径（平台感知），
    // 属产品级决定，先按平台跳过。
    #[cfg(unix)]
    #[test]
    fn prefer_falls_back_without_root() {
        let bundled = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(bundled.path().join("plug")).unwrap();
        std::fs::write(bundled.path().join("plug/x.js"), "b").unwrap();
        let roots = vec![bundled.path().to_path_buf(), user.path().to_path_buf()];
        let got = resolve_in_pref(&roots, "plug/x.js", None).unwrap();
        assert_eq!(std::fs::read_to_string(&got).unwrap(), "b");
        // 绝对路径:提供根为空 → 不参与 prefer
        let (p, r) = resolve_in_with_root(&roots, "/tmp/abs.js").unwrap();
        assert_eq!(p, PathBuf::from("/tmp/abs.js"));
        assert!(r.as_os_str().is_empty(), "绝对路径没有提供根");
    }
}

#[cfg(test)]
mod runtime_path_tests {
    use super::*;

    /// 按序取第一个存在的;都不存在 → None;绝对路径按存在性判定
    #[test]
    fn runtime_file_resolution() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        std::fs::write(b.path().join("tutor"), "T").unwrap();
        std::fs::write(a.path().join("only-a"), "A").unwrap();
        let dirs = vec![a.path().to_path_buf(), b.path().to_path_buf()];

        // 只有后者有 → 仍能解析到(按序但不要求必须在第一个)
        let got = runtime_file_in(&dirs, "tutor").unwrap();
        assert_eq!(std::fs::read_to_string(&got).unwrap(), "T");
        assert_eq!(
            runtime_file_in(&dirs, "only-a").unwrap(),
            a.path().join("only-a")
        );
        assert!(runtime_file_in(&dirs, "nope").is_none(), "都不存在 → None");
        // 绝对路径:存在 → 原样;不存在 → None
        let abs = b.path().join("tutor");
        assert_eq!(runtime_file_in(&dirs, abs.to_str().unwrap()).unwrap(), abs);
        assert!(runtime_file_in(&dirs, "/definitely/not/here").is_none());
        // 空目录列表 → None(不会 panic)
        assert!(runtime_file_in(&[], "tutor").is_none());
    }
}

#[cfg(test)]
mod command_args_tests {
    use super::*;

    /// 设 → 读 → **清空后必须为空**(防"粘到下一个命令")
    #[test]
    fn command_args_roundtrip_and_clear() {
        // L3:`command_args` 现在显式要 `&HostState`;测试跑在默认宿主上 ⇒ 用过渡入口取态
        let args = || crate::host::with_state_or_init(command_args);
        crate::host::with_state_or_init(clear_command_args);
        assert!(args().is_empty(), "初始为空");
        crate::host::with_state_or_init(|st| {
            set_command_args(st, vec!["save".into(), "dev".into()])
        });
        assert_eq!(args(), vec!["save".to_string(), "dev".to_string()]);
        // 再设会整体替换(不是累加)
        crate::host::with_state_or_init(|st| set_command_args(st, vec!["list".into()]));
        assert_eq!(args(), vec!["list".to_string()]);
        crate::host::with_state_or_init(clear_command_args);
        assert!(args().is_empty(), "清空后为空 —— 否则会粘到下一个命令");
    }
}

#[cfg(test)]
mod remove_plugin_file_tests {
    use super::*;

    /// 限域删除的三条硬要求:**只相对路径** · **拒 `..`** · **只动插件根内**
    #[test]
    fn scoped_removal_rejects_escapes() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("precious.txt");
        std::fs::write(&victim, "x").unwrap();
        std::fs::create_dir_all(root.path().join("plug")).unwrap();
        std::fs::write(root.path().join("plug/plugin.js"), "// x").unwrap();
        let roots = vec![root.path().to_path_buf()];

        // 绝对路径 → 拒
        assert!(remove_plugin_file_in(&roots, victim.to_str().unwrap()).is_err());
        assert!(victim.is_file(), "绝对路径必须被拒,且不动文件");
        // 含 `..` → 拒(即便它算出来真的指向外面)
        for rel in ["../precious.txt", "plug/../../precious.txt", "a/../b"] {
            assert!(remove_plugin_file_in(&roots, rel).is_err(), "应拒: {rel}");
        }
        assert!(victim.is_file(), "穿越尝试不得动到根外的文件");
        // 空路径 → 拒
        assert!(remove_plugin_file_in(&roots, "").is_err());

        // 合法:删根内的文件 → true;再删 → false(幂等)
        assert!(remove_plugin_file_in(&roots, "plug/plugin.js").unwrap());
        assert!(!root.path().join("plug/plugin.js").exists());
        assert!(!remove_plugin_file_in(&roots, "plug/plugin.js").unwrap());
        // 目录也能删(remove_orphan 要删整棵插件目录)
        std::fs::create_dir_all(root.path().join("plug2/sub")).unwrap();
        std::fs::write(root.path().join("plug2/sub/a.js"), "x").unwrap();
        assert!(remove_plugin_file_in(&roots, "plug2").unwrap());
        assert!(!root.path().join("plug2").exists());
    }
}

#[cfg(test)]
mod write_plugin_file_tests {
    // Windows 上本模块的用例都 gate 成 unix ⇒ 这里允许未使用
    #[cfg_attr(not(unix), allow(unused_imports))]
    use super::*;

    /// 限域写入的三条硬要求:**只相对路径** · **拒 `..`** · **只落用户层(最后一个根)**
    /// 以及**父目录按需创建**(这是它存在的原因:`install` 要往还不存在的目录里写)
    // Windows:断言把 POSIX 路径语义写死了（`/tmp/...` 在 Windows 上是 drive-relative 绝对路径、
    // `/abs/x` 也算绝对 ⇒ 越界/回退判定不触发）。修法要统一"路径比较"口径（平台感知），
    // 属产品级决定，先按平台跳过。
    #[cfg(unix)]
    #[test]
    fn scoped_write_rejects_escapes_and_creates_parents() {
        let bundled = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let roots = vec![bundled.path().to_path_buf(), user.path().to_path_buf()];

        // 拒绝 + **拒绝时两个根都不得被写入**
        for rel in ["/abs/x.js", "../x.js", "a/../../x.js", ""] {
            assert!(
                write_plugin_file_in(&roots, rel, "x").is_err(),
                "应拒: {rel:?}"
            );
        }
        assert!(!bundled.path().join("x.js").exists() && !user.path().join("x.js").exists());

        // 合法:父目录按需创建;落**用户层**
        let p = write_plugin_file_in(&roots, "my/plug/plugin.js", "// hi").unwrap();
        assert!(
            p.starts_with(user.path()),
            "应写入用户层(最后一个根),实得 {p:?}"
        );
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "// hi");
        assert!(!bundled.path().join("my").exists(), "不得写进内置层");

        // 空根列表 → 报错而非 panic
        assert!(write_plugin_file_in(&[], "x.js", "x").is_err());
    }

    /// 字节级复制：非 UTF-8 内容不能像 `read_file` 那样被 lossy 破坏。
    #[cfg(unix)]
    #[test]
    fn copy_plugin_file_preserves_bytes_and_scope() {
        let bundled = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        let roots = vec![bundled.path().to_path_buf(), user.path().to_path_buf()];
        let src_dir = tempfile::tempdir().unwrap();
        let src = src_dir.path().join("icon.bin");
        let bytes = [0xff, 0x00, 0x89, b'P', b'N', b'G'];
        std::fs::write(&src, bytes).unwrap();

        for rel in ["/abs/x.bin", "../x.bin", "a/../../x.bin", ""] {
            assert!(
                copy_plugin_file_in(&roots, src.to_str().unwrap(), rel).is_err(),
                "应拒: {rel:?}"
            );
        }

        let p =
            copy_plugin_file_in(&roots, src.to_str().unwrap(), "my/plug/assets/icon.bin").unwrap();
        assert!(p.starts_with(user.path()), "应写入用户层,实得 {p:?}");
        assert_eq!(std::fs::read(&p).unwrap(), bytes);
        assert!(!bundled.path().join("my").exists(), "不得写进内置层");
        assert!(copy_plugin_file_in(&[], src.to_str().unwrap(), "x.bin").is_err());
    }
}

// 引擎所有权/借出/重入的测试随实现搬进 `helix-js/src/host.rs`

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    /// 兴趣标记:没人读 ⇒ 不要;读过一次 ⇒ 之后都要(粘性)。
    /// 帧路径每帧只查这一位。
    #[test]
    fn snapshot_interest_is_lazy_then_sticky() {
        crate::init();
        // 别的用例可能先读过 ⇒ 先清干净(宿主级状态,本模块独占锁不需要:标记只会被置位)
        crate::host::with_host_ref_or_init(|h| h.snapshot_reads.set(0));
        assert!(!snapshot_wanted(SnapshotKind::Buffers));
        assert!(!snapshot_wanted(SnapshotKind::Diagnostics));
        let _ = crate::host::with_state_or_init(buffers_json_in);
        assert!(snapshot_wanted(SnapshotKind::Buffers), "读过一次就该被标记");
        assert!(!snapshot_wanted(SnapshotKind::Diagnostics), "两类互不影响");
        let _ = crate::host::with_state_or_init(diagnostics_json_in);
        assert!(snapshot_wanted(SnapshotKind::Diagnostics));
    }

    #[test]
    fn revision_api_exposes_published_revisions() {
        let host = crate::host::JsHost::new();
        let st = host.state();
        let before: serde_json::Value =
            serde_json::from_str(&revision_json_in(st)).expect("revision json");
        for key in [
            "session",
            "buffers",
            "windows",
            "folds",
            "layout_folds",
            "diagnostics",
            "panes",
            "config",
            "theme",
            "frecency",
        ] {
            assert_eq!(before.get(key).and_then(|v| v.as_u64()), Some(0), "{key}");
        }
        set_snapshot_published_in(st, SnapshotKind::Buffers, 7);
        let after: serde_json::Value =
            serde_json::from_str(&revision_json_in(st)).expect("revision json");
        assert_eq!(after["buffers"], 7);
        assert!(after["session"].as_u64().unwrap() > before["session"].as_u64().unwrap());
        // 读取各新增快照访问器会打兴趣位
        let _ = folds_json_in(st);
        let _ = layout_folds_json_in(st);
        let _ = windows_json_in(st);
        assert!(snapshot_wanted_in(st, SnapshotKind::Folds));
        assert!(snapshot_wanted_in(st, SnapshotKind::LayoutFolds));
        assert!(snapshot_wanted_in(st, SnapshotKind::Windows));
    }

    /// 版本化缓存事实：config / theme / frecency / panes 只在内容变化时递增，
    /// 并进入 `helix.revision()`。
    #[test]
    fn snapshot_revisions_track_versioned_facts() {
        let host = crate::host::JsHost::new();
        let st = host.state();
        cache_configs(st, r#"{"a":1}"#);
        cache_configs(st, r#"{"a":1}"#);
        assert_eq!(config_revision_in(st), 1, "相同配置内容不递增");
        cache_configs(st, r#"{"a":2}"#);
        assert_eq!(config_revision_in(st), 2);
        bump_theme_revision_in(st);
        bump_theme_revision_in(st);
        assert_eq!(theme_revision_in(st), 2);
        bump_frecency_revision_in(st);
        assert_eq!(frecency_revision_in(st), 1);
        cache_panes(st, r#"{"panes":[]}"#);
        cache_panes(st, r#"{"panes":[]}"#);
        assert_eq!(panes_revision_in(st), 1, "相同 pane 快照不递增");
        cache_panes(st, r#"{"panes":[{"id":1}]}"#);
        assert_eq!(panes_revision_in(st), 2);
        let revision: serde_json::Value =
            serde_json::from_str(&revision_json_in(st)).expect("revision json");
        assert_eq!(revision["config"], 2);
        assert_eq!(revision["theme"], 2);
        assert_eq!(revision["frecency"], 1);
        assert_eq!(revision["panes"], 2);
    }

    /// 序列化计数只在 cache_* 里加(证明"没人读 ⇒ 一次都不做"可观测)
    #[test]
    fn serialize_counter_tracks_cache_writes() {
        crate::init();
        let (b0, d0) = snapshot_stats();
        crate::host::with_state_or_init(|st| cache_buffers(st, "{}"));
        crate::host::with_state_or_init(|st| cache_diagnostics(st, "[]"));
        let (b1, d1) = snapshot_stats();
        assert_eq!(b1, b0 + 1);
        assert_eq!(d1, d0 + 1);
    }
}

// ── 测试兜底旧入口：这些 `*_current` 是对应显式访问器的隐式版本，仅保留给
//    尚未按宿主拆分的既有单元测试；生产路径一律走显式 `*_in` / `&HostState` API。
#[cfg(test)]
pub fn unregister_component_state_current(id: u64) {
    {
        crate::host::with_host_ref_or_init(|h| {
            h.component_states.borrow_mut().remove(&id);
        });
    }
}

#[cfg(test)]
pub fn register_component_state_current(id: u64, f: impl Fn(u64) -> String + 'static) {
    {
        crate::host::with_host_ref_or_init(|h| {
            h.component_states.borrow_mut().insert(id, Box::new(f));
        });
    }
}

#[cfg(test)]
pub fn set_plugin_roots_current(roots: Vec<PathBuf>) {
    crate::host::with_host_ref_or_init(|h| {
        let leaked: &'static [PathBuf] = Box::leak(roots.into_boxed_slice());
        *h.plugin_roots.borrow_mut() = leaked;
        clear_static_manifests(h.state());
        clear_lazy_state(h.state());
    });
}

#[cfg(test)]
pub fn set_runtime_dirs_current(dirs: Vec<PathBuf>) {
    crate::host::with_host_ref_or_init(|h| {
        let leaked: &'static [PathBuf] = Box::leak(dirs.into_boxed_slice());
        *h.runtime_dirs.borrow_mut() = leaked;
    });
}

#[cfg(test)]
pub fn set_layouts_dir_current(dir: PathBuf) {
    crate::host::with_host_ref_or_init(|h| {
        let leaked: &'static PathBuf = Box::leak(Box::new(dir));
        *h.layouts_dir.borrow_mut() = Some(leaked);
    });
}

#[cfg(test)]
pub fn cache_buffers_current(json: &str) {
    crate::host::with_host_ref_or_init(|h| {
        *h.buffers.borrow_mut() = json.to_string();
        let (b, d) = h.serialized.get();
        h.serialized.set((b + 1, d));
    });
}

#[cfg(test)]
pub fn cache_diagnostics_current(json: &str) {
    crate::host::with_host_ref_or_init(|h| {
        *h.diagnostics.borrow_mut() = json.to_string();
        let (b, d) = h.serialized.get();
        h.serialized.set((b, d + 1));
    });
}
