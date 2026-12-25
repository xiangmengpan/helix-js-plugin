//! JavaScript plugin runtime for the Helix editor (PoC).

/// Declarative contract-v2 SDK prelude prepended to worker/contract plugin scripts.
pub const DECLARATIVE_SDK_PRELUDE: &str = include_str!("sdk_prelude.js");

pub mod api;
mod command_api;
mod commands;
pub mod content_api;
mod defer;
mod fuzzy;
pub mod host;
mod icons;
mod input;
mod keymap_api;
pub mod keymap_scope;
mod layout_api;
pub use layout_api::{layout_delete_with, layout_list_with, layout_load_with, layout_save_with};
mod lsp;
mod objects;
mod objects_api;
mod pane_shared_api;
pub mod picker;
pub mod picker_template;
mod popup;
pub mod proc_stats;
pub mod prompt_template;
mod register;
mod var_api;
// pty.rs 是纯 POSIX 实现(openpt / ioctl / winsize + 裸 fd):只在 unix 编译。
// 调用点(shell.rs / popup.rs)各自已有 cfg(unix) / cfg(not(unix)) 分支 ✓
mod permissions;
// 平台门面:shell 形态(`sh -c` / `cmd /C`)与 argv 命令构造的唯一出口。
mod platform;
mod pty;
pub mod session_runtime;
mod shell;
mod state;
// 快照按需序列化的门控(helix-term 的帧路径用):`snapshot_wanted` 问"有人读吗",
// `SnapshotKind` 是位标记的种类,`snapshot_stats` 是"做了几次"的可观测计数。
pub use state::SnapshotKind;
mod theme;
mod types;

pub mod advice;
pub mod options;
pub mod settings;

pub mod config;
pub mod cursor;
pub mod dap;
pub mod diagnostics;
pub mod dialog;
pub mod log;
pub mod server_rows;
pub mod server_tasks;
pub mod setup;
mod text;
pub mod watch;

pub use commands::*;
pub use dialog::{
    is_native_dialog_in, native_dialog_content, native_dialog_ids, native_dialog_input_outcome_in,
    native_dialog_key, DialogKey,
};
pub use icons::*;
pub use input::{
    dispatch_input_key, dispatch_input_paste, input_edit, with_input_states, InputState,
};
pub use input::{input_has_state_in, input_is_multiline_in};
pub use lsp::*;
pub use permissions::with_popup_owner;
pub use popup::*;
pub use shell::*;
// G3:`state` 的导出面**显式列出**(原来是 `pub use state::*`)。
//
// 为什么不 glob:glob 让「进程级状态访问器」和「业务 API」在 `helix_js::` 顶层平铺,
// 外部无法分辨边界,而且新增一个内部访问器就会自动变成公共 API。
// 现在新增导出必须在这里加一行 —— 边界是可见的。
pub use state::{
    bump_frecency_revision_in, bump_theme_revision_in, cache_active_scope, cache_buffers,
    cache_configs, cache_diagnostics, cache_input_badges, cache_layout, cache_pane_mode,
    cache_panes, cache_plugin_overrides, cache_windows, clear_command_args, config_revision_in,
    config_schemas, configs_json, frecency_revision_in, mark_snapshot_read_in, panes_revision_in,
    plugin_overrides_json, push_ui_request_in, register_component_state, seed_config_schema,
    set_command_args, set_key_frecency_source_in, set_layouts_dir, set_picker_state_in,
    set_plugin_roots, set_remote_terminal_in, set_runtime_dirs, set_snapshot_published_in,
    set_term_wake_in, set_viewport_in, snapshot_published_revision_in, snapshot_stats_in,
    snapshot_wanted_in, statusline_replaces, statusline_zones, take_messages_in,
    take_ui_requests_in, theme_revision_in, unregister_component_state,
};
// 插件配置合并(纯函数):schema 注册表 + 已缓存用户覆盖 → 合并 JSON。
// 插件 load/reload 之后必须重建一次(见 helix-term `refresh_plugin_configs`)。
pub use config::rebuild_configs;

// 卸载:命令/事件/键位/主题/弹窗/钩子按属主回收
// (`unload_plugin` 单个、`unload_all` 全部属主、`unload_orphans` 无主兜底)——
// 都在 `commands` 里,经上面 `pub use commands::*` 导出,这里不重复列。

/// Drain manifest-declared process plugins queued by `helix.load(name)`.
pub fn take_protocol_loads_in(st: &host::HostState) -> Vec<types::ProtocolLoadRequest> {
    st.pending_protocol_loads.borrow_mut().drain(..).collect()
}

/// 是否有排队等待启动的协议插件（lazy 激活或新加载）；Application 泵前判断用。
pub fn has_pending_protocol_loads_in(st: &host::HostState) -> bool {
    !st.pending_protocol_loads.borrow().is_empty()
}

/// 显式宿主：重建插件配置合并缓存并返回校验/告警。
pub fn refresh_plugin_configs_in(st: &host::HostState) -> Vec<String> {
    config::rebuild_and_cache(st)
}

/// Replace user `[plugins]` overrides for an explicit host and rebuild merged
/// plugin configs. Used by the protocol runtime when Config snapshots arrive.
pub fn apply_plugin_overrides_in(st: &host::HostState, json: &str) -> Vec<String> {
    state::cache_plugin_overrides(st, json);
    config::rebuild_and_cache(st)
}

/// Snapshot the host's plugin roots for seeding a protocol worker.
pub fn plugin_roots_snapshot_in(st: &host::HostState) -> Vec<std::path::PathBuf> {
    state::plugin_roots_snapshot_in(st)
}

/// Snapshot the host's runtime dirs for seeding a protocol worker.
pub fn runtime_dirs_snapshot_in(st: &host::HostState) -> Vec<std::path::PathBuf> {
    state::runtime_dirs_snapshot_in(st)
}

/// Snapshot the host's config dir for seeding a protocol worker.
pub fn config_dir_snapshot_in(st: &host::HostState) -> Option<std::path::PathBuf> {
    state::config_dir_snapshot_in(st)
}

/// Snapshot the host viewport `(width, height)` for seeding a protocol worker.
pub fn viewport_snapshot_in(st: &host::HostState) -> (u16, u16) {
    state::viewport_in(st)
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn refresh_plugin_configs_or_init() -> Vec<String> {
    let st = host::state_handle_or_init();
    refresh_plugin_configs_in(&st)
}
// `:layout` 类型化命令用的 Rust 层入口(与 helix.layout.* 共用内核与目录)
// `pub use state::*` 换成本文件里的显式清单后,原先被 glob 顺带带出的 `pub(crate)`
// 项(如 `state::with_terms` / `host::with_engine`)不再出现在 crate 根,单元测试改成
// 从各自模块导入(`src/tests/mod.rs`)。
//
// ⚠ 不要在本行以上写 `#[cfg(test)] pub(crate) use ...`:`cargo xtask api-check` 的解析器
// 把 lib.rs 从**第一个** `#[cfg(test)]` 处截断来跳过测试代码,这里放一个就等于把注册表清零
// (本轮亲手踩过:members=0,报成"d.ts 多出一堆")。
pub use permissions::{
    decide as decide_permission, decisions as permission_decisions, load_permissions,
    manifests as plugin_manifests, pending as pending_permissions, with_user_context,
};

/// Host-authoritative permission seed for isolated plugin workers.
pub fn seed_host_permissions_in(st: &host::HostState, name: &str, perms: PluginPermissions) {
    permissions::seed_host_permissions(st, name, perms);
}

/// Mark a protocol worker's plugin as built-in (trusted runtime root).
pub fn mark_builtin_in(st: &host::HostState, name: &str, builtin: bool) {
    permissions::mark_builtin(st, name, builtin);
}
pub use theme::*;
pub use types::DocChange;
pub use types::*;

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsObject, JsString, JsValue};

/// 建引擎并在其中注册 `helix` 全局(逐字搬自 `init()`,仅去掉槽相关的 3 行)。
/// 由 [`crate::host::JsHost::new`] 调用。
/// JS 侧可见的错误:`throw new Error(msg)`(opaque 的 Error 对象)。
///
/// 为什么收成一个函数:这个形状原先在本 crate 出现 **238 次**
/// (`JsError::from_opaque(JsValue::from(JsString::from(msg)))`),占了参数校验代码
/// 一半的宽度,把「校验什么」挤出视线。语义完全不变。
pub(crate) fn js_err(msg: impl Into<String>) -> boa_engine::JsError {
    boa_engine::JsError::from_opaque(boa_engine::JsValue::from(boa_engine::JsString::from(
        msg.into(),
    )))
}

pub(crate) fn build_engine(engine: &mut Context) {
    // 成员与顺序全部来自 `api.rs` 的一张表（`API` + `ATTACH`）。
    // 这里只做三件事：建命名空间对象 → 交给根对象 → 注册全局。
    let attr = Attribute::READONLY | Attribute::NON_ENUMERABLE;

    // 命名空间对象先各自构建（`ObjectInitializer` 独占 `&mut Context`）
    let mut ns_objs: Vec<JsObject> = Vec::new();
    for a in api::ATTACH {
        if let api::Attach::Ns(ns) = a {
            ns_objs.push(api::register_ns(engine, ns));
        }
    }
    let plugin_fn = api::build_plugin(engine);

    let mut builder = ObjectInitializer::new(engine);
    api::register_root(&mut builder);
    // bootstrap 兼容垫片：`helix.setup` 已在建编辑器前由 `setup::load_init_setup`
    // 消费；这里再求值同一份 init.js 时只需不抛错。**不**进公共 API 表：
    // 它没有运行期语义，也避免为一条 no-op 同步 d.ts / docs / 运行时副本。
    builder.function(
        boa_engine::NativeFunction::from_fn_ptr(crate::setup::js_runtime_setup_noop),
        JsString::from("setup"),
        1,
    );

    let mut ns_iter = ns_objs.into_iter();
    for a in api::ATTACH {
        match a {
            api::Attach::Ns(ns) => {
                let obj = ns_iter.next().expect("命名空间对象与 ATTACH 顺序一致");
                builder.property(JsString::from(*ns), obj, attr);
            }
            api::Attach::Plugin => {
                builder.property(JsString::from("plugin"), plugin_fn.clone(), attr);
            }
            api::Attach::ApiVersion => {
                builder.property(
                    JsString::from("api_version"),
                    JsValue::from(crate::types::API_VERSION),
                    attr,
                );
            }
        }
    }

    let helix = builder.build();
    engine
        .register_global_property(JsString::from("helix"), helix, attr)
        .expect("register helix object");
    api::register_globals(engine);
    engine
        .eval(boa_engine::Source::from_bytes(
            crate::DECLARATIVE_SDK_PRELUDE,
        ))
        .expect("declarative SDK prelude evaluates");
}

// ── 单元测试兼容重导出（`#[cfg(test)]`；生产 API 不提供隐式宿主入口）────────────────
// 注意：`api-check` 从 lib.rs 的**第一个** `#[cfg(test)]` 处截断；这个块必须留在所有
// 正式 `pub use` 之后，且 `mod tests` 之前。
#[cfg(test)]
pub fn init() {
    if !crate::host::engine_exists() {
        crate::host::install_default(crate::host::JsHost::new());
    }
}
#[cfg(test)]
pub use commands::{load_script, loaded_scripts};
#[cfg(test)]
pub use host::{eval_active, set_editor_version};
#[cfg(test)]
pub use layout_api::{layout_delete, layout_list, layout_load, layout_save};
#[cfg(test)]
pub use state::{
    cache_buffers_current, cache_diagnostics_current, register_component_state_current,
    set_key_frecency_source, set_layouts_dir_current, set_picker_state, set_plugin_roots_current,
    set_runtime_dirs_current, set_term_wake, set_viewport, snapshot_stats, snapshot_wanted,
    take_messages, take_ui_requests, unregister_component_state_current,
};

#[cfg(test)]
pub(crate) mod tests;
