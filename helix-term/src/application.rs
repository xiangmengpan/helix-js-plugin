use arc_swap::{access::Map, ArcSwap};
use futures_util::Stream;
use helix_core::{
    diagnostic::Severity, pos_at_coords, syntax, Change, Range, Rope, Selection, Transaction,
};
use helix_lsp::{
    lsp::{self, notification::Notification},
    util::lsp_range_to_range,
    LanguageServerId, LspProgressMap, OffsetEncoding,
};
use helix_stdx::path::get_relative_path;
use helix_view::{
    align_view,
    document::{DocumentOpenError, DocumentSavedEventResult},
    editor::{ConfigEvent, EditorEvent},
    graphics::Rect,
    theme,
    tree::Layout,
    Align, Editor,
};
use serde_json::json;
use tui::backend::Backend;

use crate::{
    args::Args,
    compositor::{Compositor, Event},
    config::Config,
    handlers,
    job::Jobs,
    keymap::Keymaps,
    ui::{self, overlay::overlaid},
};

use log::{debug, error, info, warn};
use std::{
    future::Future,
    io::{stdin, IsTerminal},
    path::Path,
    pin::Pin,
    sync::Arc,
};

#[cfg_attr(windows, allow(unused_imports))]
use anyhow::{Context, Error};

/// 每个文档上次看到的 revision（挂在 `Editor` 扩展槽里；idle 的 doc-change 防抖）。
#[derive(Clone, Default)]
struct LastRevisions(
    Arc<std::sync::Mutex<std::collections::HashMap<helix_view::DocumentId, usize>>>,
);

#[cfg(not(windows))]
use {signal_hook::consts::signal, signal_hook_tokio::Signals};
#[cfg(windows)]
type Signals = futures_util::stream::Empty<()>;

#[cfg(all(not(windows), not(feature = "integration")))]
use tui::backend::TerminaBackend;

#[cfg(all(windows, not(feature = "integration")))]
use tui::backend::CrosstermBackend;

#[cfg(feature = "integration")]
use tui::backend::TestBackend;

#[cfg(all(not(windows), not(feature = "integration")))]
type TerminalBackend = TerminaBackend;
#[cfg(all(windows, not(feature = "integration")))]
type TerminalBackend = CrosstermBackend<std::io::Stdout>;
#[cfg(feature = "integration")]
type TerminalBackend = TestBackend;

#[cfg(not(windows))]
type TerminalEvent = termina::Event;
#[cfg(windows)]
type TerminalEvent = crossterm::event::Event;

type Terminal = tui::terminal::Terminal<TerminalBackend>;

pub struct Application {
    pub compositor: Compositor,
    terminal: Terminal,
    /// Explicit owner for this editor session (editor + JS host).
    pub session: helix_view::session::Session<Option<Box<helix_js::host::JsHost>>>,

    config: Arc<ArcSwap<Config>>,

    signals: Signals,
    jobs: Jobs,
    lsp_progress: LspProgressMap,

    theme_mode: Option<theme::Mode>,

    /// 光标检测上次位置(cursor-move 帧级节流)
    last_cursor: Option<(u64, usize, usize)>,
    /// 首帧是否已把布局快照推给 JS：`helix.layout.get()` / `:layout save` 在**没改过布局**
    /// 的新会话里也要有数据（此前只有布局变更后才写缓存 ⇒ 刚启动时 `:layout save` 报
    /// "还没有布局快照"）。这里只写缓存、不发 `layout-change` 事件。
    layout_cache_primed: bool,
    /// 已合并进当前 `syntax::Loader` 的**插件注册** LSP server 名（注册/注销/重载后做差集）。
    applied_lsp_servers: std::collections::HashSet<String>,
    /// 方案 B：`languages.toml` + init.js setup 的**原始**语言配置（不含受管/插件挂接）。
    /// 每次 reconcile 都从它重建，卸载/禁用天然正确。
    base_lang_config: helix_core::syntax::config::Configuration,
    /// 已生效的受管挂接（LSP/DAP/formatter），用于与期望集合做差集。
    applied_managed: Vec<helix_servers::resolve::Attachment>,
    /// 会话级 server service（阶段 4）：持有快照与环境，写操作走后台 actor。
    server_service: Option<std::sync::Arc<crate::server_service::ServerService>>,
    /// Last `ServerService` revision reflected into runtime language config.
    last_server_revision: u64,
    /// 选区数上次值(selection-change 变化检测)
    last_selection_count: usize,
}

#[cfg(feature = "integration")]
fn setup_integration_logging() {
    let level = std::env::var("HELIX_LOG_LEVEL")
        .map(|lvl| lvl.parse().unwrap())
        .unwrap_or(log::LevelFilter::Info);

    crate::logging::init_stdout(level);
}

#[cfg(test)]
mod snapshot_gate_tests {
    use super::should_sync_snapshot;
    use helix_js::SnapshotKind;

    #[test]
    fn snapshot_gate_respects_revision_and_read_interest() {
        let host = helix_js::host::JsHost::new();
        let st = host.state();
        assert!(
            should_sync_snapshot(st, SnapshotKind::Buffers, 42),
            "首帧/尚未发布必须同步"
        );
        helix_js::set_snapshot_published_in(st, SnapshotKind::Buffers, 42);
        assert!(
            !should_sync_snapshot(st, SnapshotKind::Buffers, 42),
            "修订号未变不重建"
        );
        assert!(
            should_sync_snapshot(st, SnapshotKind::Buffers, 43),
            "修订号变化即重建（首次读取不能读到旧快照）"
        );
        helix_js::set_snapshot_published_in(st, SnapshotKind::Diagnostics, 1);
        assert!(
            !should_sync_snapshot(st, SnapshotKind::Diagnostics, 2),
            "诊断快照仍由读取兴趣门控"
        );
        helix_js::mark_snapshot_read_in(st, SnapshotKind::Diagnostics);
        assert!(
            should_sync_snapshot(st, SnapshotKind::Diagnostics, 2),
            "读过诊断快照后修订变化才重建"
        );
    }
}

#[cfg(test)]
mod startup_open_paths_tests {
    use super::{startup_open_paths, CliStartupFacts};

    fn f(files: usize, load_tutor: bool, stdin_is_tty: bool) -> CliStartupFacts {
        CliStartupFacts {
            files,
            load_tutor,
            stdin_is_tty,
        }
    }

    /// 只有「真的空启动」是 0 —— 其它都算「用户已指定要打开什么」。
    #[test]
    fn counts_every_way_of_asking_for_something() {
        assert_eq!(startup_open_paths(&f(0, false, true)), 0, "`hx`");
        assert_eq!(
            startup_open_paths(&f(1, false, true)),
            1,
            "`hx file` / `hx <目录>`"
        );
        assert_eq!(startup_open_paths(&f(3, false, true)), 3, "`hx a b c`");
        assert_eq!(startup_open_paths(&f(0, true, true)), 1, "`hx --tutor`");
        assert_eq!(startup_open_paths(&f(0, false, false)), 1, "`cat x | hx`");
    }
}

/// 启动时命令行"要打开的东西"(只保留判定所需的三个事实)。
struct CliStartupFacts {
    files: usize,
    load_tutor: bool,
    stdin_is_tty: bool,
}

/// `startup` payload 里的 `open_paths`:**命令行让打开了几样东西**。
///
/// 三种来源相加:文件/目录参数、`--tutor`、非 tty stdin(管道内容)。
/// 这个数字是「用户已经指定了要打开什么」的**事实**,而不是"当前 buffer 有没有路径"
/// —— 后者在 `hx <目录>` / `--tutor` / 管道三种情况下都会漏判。
fn startup_open_paths(f: &CliStartupFacts) -> usize {
    f.files + usize::from(f.load_tutor) + usize::from(!f.stdin_is_tty)
}

/// 某个 server 名当前挂在哪些语言上（注销前收集，用于只刷新受影响文档）。
fn languages_with_server(loader: &helix_core::syntax::Loader, name: &str) -> Vec<String> {
    loader
        .language_configs()
        .filter(|cfg| cfg.language_servers.iter().any(|s| s.name == name))
        .map(|cfg| cfg.language_id.clone())
        .collect()
}

/// 从已编译的 `Loader` 反推 `Configuration`（方案 B 的 base 快照）。
fn loader_to_configuration(
    loader: &helix_core::syntax::Loader,
) -> helix_core::syntax::config::Configuration {
    helix_core::syntax::config::Configuration {
        language: loader.language_configs().cloned().collect(),
        language_server: loader.language_server_configs().clone(),
    }
}

/// 快照是否需要在当前帧重建：修订号变化 +（尚未发布/首帧 或 有读取兴趣）。
/// 快照是否需要在当前帧重建：修订号变化即重建（状态未变的帧不做 JSON 序列化）；
/// 诊断快照较贵，保留既有读取兴趣门控。
fn should_sync_snapshot(
    st: &helix_js::host::HostState,
    kind: helix_js::SnapshotKind,
    revision: u64,
) -> bool {
    let published = helix_js::snapshot_published_revision_in(st, kind);
    published != Some(revision)
        && (kind != helix_js::SnapshotKind::Diagnostics || helix_js::snapshot_wanted_in(st, kind))
}

fn snapshot_revision_buffers(editor: &helix_view::Editor) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let current = editor.views.try_get(editor.views.focus).map(|v| v.doc);
    current.map(|d| d.as_u64()).hash(&mut h);
    for (id, doc) in &editor.documents {
        id.as_u64().hash(&mut h);
        doc.path()
            .map(|p| p.to_string_lossy().into_owned())
            .hash(&mut h);
        doc.is_modified().hash(&mut h);
        (doc.readonly || doc.readonly_forced).hash(&mut h);
        doc.language_name().hash(&mut h);
    }
    h.finish()
}

fn snapshot_revision_windows(
    editor: &helix_view::Editor,
    layout: &crate::ui::layout::LayoutTree,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for leaf in layout.leaf_ids() {
        leaf.hash(&mut h);
        layout.view_id_of(leaf).map(|v| v.as_u64()).hash(&mut h);
    }
    for float in layout.floats() {
        float.id.hash(&mut h);
        layout.view_id_of(float.id).map(|v| v.as_u64()).hash(&mut h);
    }
    editor
        .views
        .try_get(editor.views.focus)
        .map(|v| v.id.as_u64())
        .hash(&mut h);
    for (view, focused) in editor.views.views() {
        view.id.as_u64().hash(&mut h);
        view.doc.as_u64().hash(&mut h);
        focused.hash(&mut h);
        view.area.x.hash(&mut h);
        view.area.y.hash(&mut h);
        view.area.width.hash(&mut h);
        view.area.height.hash(&mut h);
        if let Some(doc) = editor.documents.get(&view.doc) {
            if let Some(sel) = doc.selections().get(&view.id) {
                sel.primary_index().hash(&mut h);
                sel.ranges().len().hash(&mut h);
                for range in sel.ranges() {
                    range.anchor.hash(&mut h);
                    range.head.hash(&mut h);
                }
            }
            let offset = doc.view_offset(view.id);
            offset.anchor.hash(&mut h);
            offset.horizontal_offset.hash(&mut h);
            offset.vertical_offset.hash(&mut h);
        }
    }
    h.finish()
}

fn snapshot_revision_folds(editor: &helix_view::Editor) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let doc_id = editor.views.try_get(editor.views.focus).map(|v| v.doc);
    doc_id.map(|d| d.as_u64()).hash(&mut h);
    if let Some(doc) = doc_id.and_then(|id| editor.document(id)) {
        doc.version().hash(&mut h);
        let text = doc.text();
        text.len_chars().hash(&mut h);
        text.len_lines().hash(&mut h);
        for fold in doc.folds.all() {
            text.char_to_line(fold.start).hash(&mut h);
            text.char_to_line(fold.end).hash(&mut h);
        }
    }
    h.finish()
}

fn snapshot_revision_layout_folds(editor: &helix_view::Editor) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for doc in editor.documents() {
        let Some(path) = doc.path() else {
            continue;
        };
        path.to_string_lossy().hash(&mut h);
        doc.version().hash(&mut h);
        let text = doc.text();
        text.len_chars().hash(&mut h);
        for fold in doc.folds.all() {
            text.char_to_line(fold.start).hash(&mut h);
            text.char_to_line(fold.end).hash(&mut h);
        }
    }
    h.finish()
}

fn snapshot_revision_diagnostics(editor: &helix_view::Editor) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let doc_id = editor.views.try_get(editor.views.focus).map(|v| v.doc);
    doc_id.map(|d| d.as_u64()).hash(&mut h);
    if let Some(doc) = doc_id.and_then(|id| editor.document(id)) {
        for d in doc.diagnostics() {
            d.line.hash(&mut h);
            d.message.hash(&mut h);
            format!("{:?}", d.severity()).hash(&mut h);
            format!("{:?}", d.code).hash(&mut h);
            d.source.hash(&mut h);
        }
    }
    h.finish()
}

impl Application {
    pub fn new(
        args: Args,
        config: Config,
        lang_loader: syntax::Loader,
        workspace_trust: helix_loader::workspace_trust::WorkspaceTrust,
    ) -> Result<Self, Error> {
        #[cfg(feature = "integration")]
        setup_integration_logging();

        // `startup` 事件要告诉插件「命令行让打开了几样东西」—— 必须在 `args` 被消费前取。
        // 为什么不能只看当前 buffer 的 path:`hx <目录>` 先弹选择器再建无名 buffer、
        // `--tutor` 的 buffer 被刻意 set_path(None)、管道 stdin 也没有路径 —— 这三类
        // 都会让内建 dashboard 误判成"空启动"而弹在选择器/content 上面(实测 bug)。
        let cli_facts = CliStartupFacts {
            files: args.files.len(),
            load_tutor: args.load_tutor,
            stdin_is_tty: stdin().is_terminal(),
        };

        use helix_view::editor::Action;

        let mut theme_parent_dirs = vec![helix_loader::config_dir()];
        theme_parent_dirs.extend(helix_loader::runtime_dirs().iter().cloned());
        let theme_loader = theme::Loader::new(&theme_parent_dirs);

        #[cfg(all(not(windows), not(feature = "integration")))]
        let backend = TerminaBackend::new((&config.editor).into())
            .context("failed to create terminal backend")?;
        #[cfg(all(windows, not(feature = "integration")))]
        let backend = CrosstermBackend::new(std::io::stdout(), (&config.editor).into());

        #[cfg(feature = "integration")]
        let backend = TestBackend::new(120, 150);

        let theme_mode = backend.get_theme_mode();
        let mut terminal = Terminal::new(backend)?;
        let area = terminal.size();
        let mut compositor = Compositor::new(area);
        let config = Arc::new(ArcSwap::from_pointee(config));
        let handlers = handlers::setup(config.clone());
        let mut editor = Editor::new(
            Arc::new(theme_loader),
            Arc::new(ArcSwap::from_pointee(lang_loader)),
            Arc::new(Map::new(Arc::clone(&config), |config: &Config| {
                &config.editor
            })),
            handlers,
            workspace_trust,
        );
        // overlay 层栈由 session 扩展槽持有；compositor 只保留同一 handle 的克隆。
        compositor.bind_session_layers(&mut editor);

        // 方案 B：受管工具的运行时挂接。必须在 `load_configured_theme`（它会给
        // 当前 loader 设置主题 scopes）与打开 `args.files`（会立刻起 LSP）之前完成。
        let server_service = crate::server_service::from_loader().ok();
        editor.server_service = server_service.clone();
        let base_lang_config = loader_to_configuration(&editor.syn_loader.load());
        let mut applied_managed = Vec::new();
        if let Some(service) = server_service.as_ref() {
            let effective = service.effective();
            let atts = crate::server_projection::attachments(&effective);
            let mut conf = base_lang_config.clone();
            let report = crate::server_projection::apply(&mut conf, &atts);
            match syntax::Loader::new(conf) {
                Ok(loader) => {
                    editor.syn_loader.store(Arc::new(loader));
                    applied_managed = report.attached;
                }
                Err(err) => log::warn!("server-manager projection: {err}"),
            }
        }

        Self::load_configured_theme(&mut editor, &config.load(), &mut terminal, theme_mode);

        // 启动时也把"可忽略但要说一声"的配置问题显示出来（如写错的键位段名）——
        // 早先这类段名会让整份 config 解析失败；现在降级成一条可见警告。
        if let Some(first) = config.load().warnings.first().cloned() {
            editor.set_warning(first);
        }

        // 每个 app 从自己的 config.keys（已含默认+用户合并）建键位槽：进程内多个 app
        // （集成测试并行构造）互不污染，插件 helix.map 绑定经 job 通道写入同一槽。
        // ponytail: 启动快照——config-reload 不再热更新键位（需重启才能重载插件绑定）。
        // `:keys` 需要"用户覆盖后的表"：存一份全局快照（与 普通模式键表同一套做法）
        crate::keymap::set_runtime_keymaps(&config.load().keys);
        let editor_view = Box::new(ui::EditorView::new(Keymaps::new(
            config.load().keys.clone(),
        )));
        // 编辑器成为布局树的主叶子（id=0）
        compositor.set_main_editor(editor_view);

        // which-key 的候选排序数据（按键频率）：启动读一次，之后按需增量落盘
        crate::frecency::load(&editor);
        let jobs = Jobs::new();

        // 统一入口：启动只加载 plugins/init.js（其余脚本经 init.js 的 helix.load 导入）。
        // MapKey/OpenPopup 经 apply_ui_requests 走 job 通道（JOB_QUEUE 已由 Jobs::new 建立，
        // EditorView 已入 compositor，事件循环启动后生效）。
        // 集成测试跳过：不能加载开发机的 ~/.config/helix/plugins（会污染测试的
        // 全局 JS 运行时——注册的命令/事件处理器/键位绑定跨测试残留）。
        // JS 宿主(显式 Session 所有权):引擎由本 Application 独占持有。
        let mut js_host = Box::new(helix_js::host::JsHost::new());
        // which-key 通过 `helix.key_frecency()` 读它（回调式：只在渲染提示时取一次）
        helix_js::set_key_frecency_source_in(
            js_host.state(),
            crate::frecency::snapshot_source(&editor),
        );
        crate::session_host::set(&mut editor, Some(js_host.state_rc().clone()));
        helix_js::set_viewport_in(js_host.state(), area.width, area.height);
        crate::logging::install_js_log_sink(js_host.state());
        // 原生命令元数据是静态的：启动时注入一次，`helix.command.*` 直接读缓存。
        js_host.cache_native_commands(&crate::commands::serialize_native_commands());
        // 核心 keymap 快照：启动时一次；config reload / 插件 MapKey 后刷新。
        js_host.cache_keymaps(&crate::keymap::serialize_keymaps());
        // `helix.get_option` 的快照要在 init.js 之前就有（加载期查询/写入都不该拿到空表）。
        js_host.cache_config(&serde_json::to_string(&config.load().editor)?);
        js_host.cache_option_sources(&config.load().option_sources_json());
        js_host.cache_option_schemas(&config.load().option_schemas_json());

        #[cfg(not(feature = "integration"))]
        {
            let plugin_dir = helix_loader::config_dir().join("plugins");
            // 相对名解析用**有序多根**(对齐 Neovim 的 runtimepath):
            // **自带 runtime 在前、用户目录在后** → 同名相对名取最后一个存在的,
            // 即"用户可覆盖内置插件"。runtime_dirs() 是 helix 既有的自带 runtime
            // 有序列表(HELIX_RUNTIME + exe 相对 + 系统路径),在此挂 plugins/ 子目录。
            // 这一步是"把功能拆成随软件分发的内置插件"的前置:内置放在自带 runtime 里,
            // 用户仍可用同名文件覆盖它。
            js_host.set_plugin_roots(plugin_roots_for(
                helix_loader::runtime_dirs(),
                &helix_loader::config_dir(),
            ));

            // 布局文件目录(`:layout save/load` 与 helix.layout.save/load 用)
            js_host.set_layouts_dir(helix_loader::config_dir().join("layouts"));
            js_host.set_config_dir(helix_loader::config_dir());
            helix_js::load_permissions(js_host.state());
            // manifest 的 `min_editor` 要跟**真实版本**比才有意义(helix-js 是库,不知道宿主版本)
            js_host.set_editor_version(helix_loader::VERSION_AND_GIT_HASH);
            // 自带 runtime 目录(`helix.runtime_path(name)` 用;让内置"内容型插件"能打开
            // 随软件分发的内容,如 tutor)
            js_host.set_runtime_dirs(helix_loader::runtime_dirs().to_vec());
            // 图标主题目录（与 themes 同一套 runtime 层；顺序 = 高 → 低优先级）
            helix_js::set_icons_dirs_in(
                js_host.state(),
                helix_loader::runtime_dirs()
                    .iter()
                    .map(|d| d.join("icons"))
                    .collect(),
            );
            if let Err(err) =
                helix_js::apply_setup_in(js_host.state(), config.load().init_setup.as_ref())
            {
                log::warn!("icons: {err}");
            }
            // 跨线程唤醒：worker 发事件 → request_redraw → 事件循环 33ms 内重绘。
            // 这是终端/异步输出即时上屏的关键（chunk 到达不等 idle）。
            helix_js::set_term_wake_in(js_host.state(), Box::new(helix_event::request_redraw));
            // 入口 init.js 位于配置根（~/.config/helix/init.js）；
            // 回退兼容旧位置 plugins/init.js
            // 入口 init.js 的查找顺序:**用户优先** ——
            // ~/.config/helix/init.js → 用户 plugins/init.js → 自带 runtime 的
            // plugins/init.js(内置插件的入口,将来放这里;用户写了自己的就覆盖它)
            let mut candidates = vec![
                helix_loader::config_dir().join("init.js"),
                plugin_dir.join("init.js"),
            ];
            candidates.extend(
                helix_loader::runtime_dirs()
                    .iter()
                    .map(|d| d.join("plugins").join("init.js")),
            );
            let init_path = candidates
                .into_iter()
                .find(|p| p.is_file())
                .unwrap_or_else(|| plugin_dir.join("init.js"));
            if init_path.is_file() {
                match std::fs::read_to_string(&init_path).and_then(|src| {
                    js_host
                        .load_script_named(&init_path.display().to_string(), &src)
                        .map_err(|e| std::io::Error::other(e.to_string()))
                }) {
                    Ok(()) => {
                        for msg in helix_js::take_messages_in(js_host.state()) {
                            editor.set_status(msg);
                        }
                        let reqs = helix_js::take_ui_requests_in(js_host.state());
                        if let Err(err) =
                            crate::commands::typed::apply_ui_requests(Some(&mut js_host), reqs)
                        {
                            editor.set_error(format!("plugin '{}': {err}", init_path.display()));
                        }
                    }
                    Err(err) => {
                        editor.set_error(format!("plugin '{}' failed: {err}", init_path.display()))
                    }
                }
            }
        }

        // 插件已 load(define_config 注册)→ 构建插件配置合并缓存(按宿主,只有本 app 看得见)
        for e in crate::commands::typed::build_plugin_configs(Some(&js_host), &config.load()) {
            editor.set_error(e);
        }

        // `[keys.<作用域>]`：插件作用域键位覆盖。**必须在插件加载之后** ——
        // 这一步要判"这个名字有没有插件认领"，插件没加载完就判，正常配置也会被当成拼错。
        for e in crate::commands::typed::apply_key_scope_overrides(Some(&js_host), &config.load()) {
            editor.set_error(e);
        }

        // `helix.get_option` 的同步数据源：`editor` 段 JSON 快照与来源表。
        js_host.cache_config(&serde_json::to_string(&config.load().editor)?);
        js_host.cache_option_sources(&config.load().option_sources_json());
        js_host.cache_option_schemas(&config.load().option_schemas_json());

        // 跨重启隐藏恢复已删除：旧描述符文件只做一次改名，后续启动不再读取。
        // integration 构建跳过：不能碰开发机的真实 data dir。
        #[cfg(not(feature = "integration"))]
        {
            let legacy = helix_loader::data_dir().join("hidden-content.json");
            if legacy.exists() {
                let backup = legacy.with_extension("json.bak");
                if let Err(err) = std::fs::rename(&legacy, &backup) {
                    log::warn!(
                        "hidden-content: 旧文件改名失败 {} -> {}: {err}",
                        legacy.display(),
                        backup.display()
                    );
                }
            }
        }

        if args.load_tutor {
            let path = helix_loader::runtime_file(Path::new("tutor"));
            editor.open(&path, Action::VerticalSplit)?;
            // Unset path to prevent accidentally saving to the original tutor file.
            doc_mut!(editor).set_path(None);
        } else if !args.files.is_empty() {
            let mut files_it = args.files.into_iter().peekable();

            // If the first file is a directory, skip it and open a picker
            if let Some((first, _)) = files_it.next_if(|(p, _)| p.is_dir()) {
                let picker = ui::file_picker(&editor, first);
                compositor.push(Box::new(overlaid(picker)));
            }

            // If there are any more files specified, open them
            if files_it.peek().is_some() {
                let mut nr_of_files = 0;
                for (file, pos) in files_it {
                    nr_of_files += 1;
                    if file.is_dir() {
                        return Err(anyhow::anyhow!(
                            "expected a path to file, but found a directory: {file:?}. (to open a directory pass it as first argument)"
                        ));
                    } else {
                        // If the user passes in either `--vsplit` or
                        // `--hsplit` as a command line argument, all the given
                        // files will be opened according to the selected
                        // option. If neither of those two arguments are passed
                        // in, just load the files normally.
                        let action = match args.split {
                            _ if nr_of_files == 1 => Action::VerticalSplit,
                            Some(Layout::Vertical) => Action::VerticalSplit,
                            Some(Layout::Horizontal) => Action::HorizontalSplit,
                            None => Action::Load,
                        };
                        let old_id = editor.document_id_by_path(&file);
                        let doc_id = match editor.open(&file, action) {
                            // Ignore irregular files during application init.
                            Err(DocumentOpenError::IrregularFile) => {
                                nr_of_files -= 1;
                                continue;
                            }
                            Err(err) => return Err(anyhow::anyhow!(err)),
                            // We can't open more than 1 buffer for 1 file, in this case we already have opened this file previously
                            Ok(doc_id) if old_id == Some(doc_id) => {
                                nr_of_files -= 1;
                                doc_id
                            }
                            Ok(doc_id) => doc_id,
                        };
                        // with Action::Load all documents have the same view
                        // NOTE: this isn't necessarily true anymore. If
                        // `--vsplit` or `--hsplit` are used, the file which is
                        // opened last is focused on.
                        let view_id = editor.views.focus;
                        let doc = doc_mut!(editor, &doc_id);
                        let selection = pos
                            .into_iter()
                            .map(|coords| {
                                Range::point(pos_at_coords(doc.text().slice(..), coords, true))
                            })
                            .collect();
                        doc.set_selection(view_id, selection);
                    }
                }

                // if all files were invalid, replace with empty buffer
                if nr_of_files == 0 {
                    editor.new_file(Action::VerticalSplit);
                } else {
                    editor.set_status(format!(
                        "Loaded {} file{}.",
                        nr_of_files,
                        if nr_of_files == 1 { "" } else { "s" } // avoid "Loaded 1 files." grammo
                    ));
                    // 启动期 view.area 在首帧由 LayoutTree 叶子赋值；先登记居中，
                    // 首帧拿到真实视口后再执行（否则零高度视口会把光标顶到顶部）。
                    let view_id = editor.views.focus;
                    ui::editor::defer_startup_center(&editor, view_id);
                }
            } else {
                editor.new_file(Action::VerticalSplit);
            }
        } else if stdin().is_terminal() || cfg!(feature = "integration") {
            editor.new_file(Action::VerticalSplit);
        } else {
            editor
                .new_file_from_stdin(Action::VerticalSplit)
                .unwrap_or_else(|_| editor.new_file(Action::VerticalSplit));
        }

        // ── `startup` 事件 ──
        // 发在初始文件处理**之后**（开屏/无文件的分支有好几处 ✗，所以只在这里发一次 ✓）。
        // “要不要显示启动屏”由**插件**判断 —— 但它得先**看得见事实**:这里把**当前 buffer**
        // 一并交出去(`doc.path` 为空 = 启动时没打开文件)。早先 payload 是写死的空 ctx ⇒
        // 处理器无从判断,内建 dashboard 因此**带文件也弹**(与文件选择器叠在一起的实测 bug)。
        // D-2:startup 是事件发射 ⇒ 走 `&mut JsHost` 泵入口(独占借用);
        // 弹窗/面板/命令的快照都在宿主里,与 legacy 路径同一份状态。
        // 没有订阅者就不构造(ctx 会克隆所有 buffer 全文,别给没人听的事件付这个钱)。
        if helix_js::has_handlers_in(js_host.state(), "startup") {
            let ctx = crate::commands::typed::command_context(&mut editor);
            let open_paths = startup_open_paths(&cli_facts);
            if let Err(e) = js_host.emit_startup(&ctx, open_paths) {
                log::warn!("startup event failed: {e}");
            }
            // 配置里的"可忽略但要说一声"的问题（写错的段名会警告并忽略）
            // 要在 startup 事件**之后**再设一次：dashboard 之类会往同一行写消息，早设会被盖掉。
            if let Some(first) = config.load().warnings.first().cloned() {
                editor.set_warning(first);
            }
        }

        // 叶=窗口:收编启动期遗留的 view-tree 分裂(启动多文件/空文件路径仍走 core split)
        // 为 BufferLeaf 叶——之后全部窗口均可被 window mode 控制。
        compositor.adopt_orphan_views(&mut editor, None);

        #[cfg(windows)]
        let signals = futures_util::stream::empty();
        #[cfg(not(windows))]
        let signals = Signals::new([
            signal::SIGTSTP,
            signal::SIGCONT,
            signal::SIGUSR1,
            signal::SIGTERM,
            signal::SIGINT,
        ])
        .context("build signal handler")?;

        let mut app = Self {
            compositor,
            terminal,
            session: helix_view::session::Session::new(editor, Some(js_host)),
            config,
            signals,
            jobs,
            lsp_progress: LspProgressMap::new(),
            theme_mode,
            last_cursor: None,
            last_selection_count: 0,
            layout_cache_primed: false,
            applied_lsp_servers: std::collections::HashSet::new(),
            base_lang_config,
            applied_managed,
            server_service,
            last_server_revision: 0,
        };

        // 首帧前重放 init.js 注册的运行时 server（受管挂接已在上面应用过）。
        app.reconcile_language_overlays(true);

        Ok(app)
    }

    /// 执行 JS 通过 `helix.command.run` / `helix.cmd` / `helix.key` 入队的原生命令。
    ///
    /// **为什么在 Application 而不在 `apply_ui_requests`**：native 命令需要完整的
    /// `commands::Context`（含 `Jobs`），`apply_ui_requests` 拿不到；在这里 `self.session.editor`
    /// / `self.jobs` / `self.compositor` / `self.session.js_host` 同时可用。
    ///
    /// 深度上限 8：防止插件在命令里再触发自身（A→B→A）导致无限循环。
    fn drain_native_commands(&mut self) {
        for _ in 0..8 {
            let mut reqs = match self.session.js_host.as_deref_mut() {
                Some(host) => host.take_native_commands(),
                None => Vec::new(),
            };
            reqs.extend(crate::plugin_protocol::with_protocol_plugins(
                &self.session.editor,
                |plugins| {
                    plugins
                        .runtimes
                        .iter_mut()
                        .flat_map(|runtime| runtime.take_pending_native_commands())
                        .collect::<Vec<_>>()
                },
            ));
            if reqs.is_empty() {
                break;
            }
            let mut protocol_pumped = false;
            let mut protocol_ran = false;
            for req in reqs {
                let native = crate::commands::MappableCommand::resolve_native(
                    &req.name,
                    req.args.as_deref(),
                    req.kind,
                );
                let Some(cmd) = native else {
                    // 懒加载协议插件的命令：JS 命令桩激活后把命令排进这里。
                    // 先泵起排队中的协议运行时（并注入快照），再派发命令。
                    if !protocol_pumped {
                        protocol_pumped = true;
                        let pending = self.session.js_host.as_deref().is_some_and(|host| {
                            helix_js::has_pending_protocol_loads_in(host.state())
                        });
                        if pending {
                            self.pump_protocol_plugins();
                        }
                    }
                    let args: Vec<String> = req
                        .args
                        .as_deref()
                        .map(|args| {
                            args.split_whitespace()
                                .map(str::to_string)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    let context = {
                        let ctx = crate::commands::typed::command_context(&mut self.session.editor);
                        crate::commands::typed::protocol_command_context(&ctx)
                    };
                    let outcome = crate::plugin_protocol::with_protocol_plugins(
                        &self.session.editor,
                        |plugins| {
                            let Some(runtime) = plugins
                                .runtimes
                                .iter_mut()
                                .find(|runtime| runtime.handles_command(&req.name))
                            else {
                                return Ok(None);
                            };
                            runtime
                                .command(
                                    &req.name,
                                    args,
                                    context,
                                    std::time::Duration::from_secs(5),
                                )
                                .map(Some)
                        },
                    );
                    match outcome {
                        Ok(Some(result)) => {
                            if result.get("handled").and_then(serde_json::Value::as_bool)
                                != Some(true)
                            {
                                self.session.editor.set_error(format!(
                                    "helix.command.run: command '{}' was not handled",
                                    req.name
                                ));
                                continue;
                            }
                            let messages = result
                                .get("messages")
                                .and_then(serde_json::Value::as_array)
                                .map(|messages| {
                                    messages
                                        .iter()
                                        .filter_map(serde_json::Value::as_str)
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                })
                                .unwrap_or_default();
                            if !messages.is_empty() {
                                self.session.editor.set_status(messages);
                            }
                            protocol_ran = true;
                        }
                        Ok(None) => {
                            self.session.editor.set_error(format!(
                                "helix.command.run: no such command '{}'",
                                req.name
                            ));
                        }
                        Err(error) => {
                            self.session.editor.set_error(format!(
                                "'{}': {:?}: {}",
                                req.name, error.code, error.message
                            ));
                        }
                    }
                    continue;
                };
                log::debug!("plugin native command: {}", req.name);
                let mut cx = crate::commands::Context {
                    register: None,
                    count: None,
                    editor: &mut self.session.editor,
                    callback: Vec::new(),
                    on_next_key_callback: None,
                    jobs: &mut self.jobs,
                    js: self.session.js_host.as_deref_mut(),
                };
                if req.raw {
                    cx.editor.advice_suppress += 1;
                }
                cmd.execute(&mut cx);
                if req.raw {
                    cx.editor.advice_suppress = cx.editor.advice_suppress.saturating_sub(1);
                }
                let callbacks = std::mem::take(&mut cx.callback);
                drop(cx);
                if !callbacks.is_empty() {
                    let mut comp_cx = crate::compositor::Context {
                        editor: &mut self.session.editor,
                        jobs: &mut self.jobs,
                        scroll: None,
                        js: self.session.js_host.as_deref_mut(),
                    };
                    for cb in callbacks {
                        cb(&mut self.compositor, &mut comp_cx);
                    }
                }
                let reqs =
                    crate::commands::typed::take_ui_requests_for(self.session.js_host.as_deref());
                if let Err(err) = crate::commands::typed::apply_ui_requests(
                    self.session.js_host.as_deref_mut(),
                    reqs,
                ) {
                    self.session.editor.set_error(err.to_string());
                }
            }
            if protocol_ran {
                // 协议命令的界面补丁/动作在 runtime 里排队，这里泵一次落到 compositor。
                self.pump_protocol_plugins();
            }
        }
    }

    /// 应用 `helix.set_option` 入队的运行时配置写入（只改 `editor.*`）。
    fn apply_option_writes(&mut self) {
        let writes = match self.session.js_host.as_deref_mut() {
            Some(host) => host.take_option_writes(),
            None => return,
        };
        for write in writes {
            if let Err(err) = self.apply_option_write(&write) {
                self.session
                    .editor
                    .set_error(format!("set_option '{}': {err}", write.path));
            }
        }
    }

    /// 方案 B：从 base（languages.toml + init.js setup）重新计算语言配置，
    /// 叠加受管挂接与插件运行时 server，再只重挂受影响语言的文档。
    ///
    /// 低频操作：只在受管写操作、插件注册/注销、`:config-reload`（`force`）时跑。
    fn reconcile_language_overlays(&mut self, force: bool) {
        let js_dirty = match self.session.js_host.as_deref_mut() {
            Some(host) => host.take_lsp_servers_dirty(),
            None => false,
        };
        let current_revision = self
            .server_service
            .as_ref()
            .map(|service| service.revision())
            .unwrap_or(0);
        let managed_dirty = self.last_server_revision != current_revision;
        if !force && !js_dirty && !managed_dirty {
            return;
        }
        self.last_server_revision = current_revision;

        let old_loader = self.session.editor.syn_loader.load_full();
        let servers = match self.session.js_host.as_deref() {
            Some(host) => host.runtime_servers(),
            None => Vec::new(),
        };

        use std::collections::HashSet;

        // ① base + ② 受管挂接（纯内存投影）
        let mut conf = self.base_lang_config.clone();
        if let Some(service) = self.server_service.as_ref() {
            let _ = service.reload();
            // `reload()` bumps the actor revision; record the post-reload revision or
            // `managed_dirty` stays true on every frame and rebuilds the syntax loader
            // (and all language configs) on each redraw.
            self.last_server_revision = service.revision();
        }
        let effective = self
            .server_service
            .as_ref()
            .map(|service| service.effective())
            .unwrap_or_default();
        let atts = crate::server_projection::attachments(&effective);
        let applied_next: Vec<helix_servers::resolve::Attachment> =
            crate::server_projection::apply(&mut conf, &atts).attached;
        let mut loader = match syntax::Loader::new(conf) {
            Ok(loader) => loader,
            Err(err) => {
                self.session
                    .editor
                    .set_error(format!("language config: {err} (保留旧配置)"));
                return;
            }
        };
        loader.set_scopes(self.session.editor.theme.scopes().to_vec());

        let mut touched_languages: HashSet<String> = HashSet::new();
        let mut removed_servers: Vec<String> = Vec::new();

        // 受管挂接的差集：新增/变更 ⇒ 重挂语言；消失的 LSP ⇒ 停 client
        for old in &self.applied_managed {
            if !applied_next.iter().any(|new| new == old) {
                touched_languages.insert(old.language.clone());
                if old.kind == helix_servers::manifest::Kind::Lsp {
                    removed_servers.push(old.name.clone());
                }
            }
        }
        for new in &applied_next {
            if !self.applied_managed.iter().any(|old| old == new) {
                touched_languages.insert(new.language.clone());
            }
        }

        // ③ 插件运行时注册：每次都从 base 重放，避免与受管挂接互相踩
        let mut next_applied = HashSet::new();
        for req in &servers {
            if loader.language_server_configs().contains_key(&req.name) {
                // 与 languages.toml / 受管配方同名：不能当成"插件的"，否则注销会误删
                self.session.editor.set_error(format!(
                    "lsp.register_server '{}': a language server with this name already exists (languages.toml or server-manager?)",
                    req.name
                ));
                continue;
            }
            let language = req.language.clone().or_else(|| {
                req.filetypes.iter().find_map(|ft| {
                    loader
                        .language_id_for_extension(ft.trim_start_matches('.'))
                        .map(str::to_string)
                })
            });
            let Some(language) = language else {
                self.session.editor.set_error(format!(
                    "lsp.register_server '{}': no known language for filetypes {:?}",
                    req.name, req.filetypes
                ));
                continue;
            };
            let environment = match serde_json::from_value(req.environment.clone()) {
                Ok(environment) => environment,
                Err(err) => {
                    self.session.editor.set_error(format!(
                        "lsp.register_server '{}': environment must be a string map: {err}",
                        req.name
                    ));
                    continue;
                }
            };
            let required_root_patterns = if req.root_markers.is_empty() {
                None
            } else {
                match serde_json::from_value(serde_json::Value::Array(
                    req.root_markers
                        .iter()
                        .map(|m| serde_json::Value::String(m.clone()))
                        .collect(),
                )) {
                    Ok(patterns) => Some(patterns),
                    Err(err) => {
                        self.session.editor.set_error(format!(
                            "lsp.register_server '{}': bad root_markers: {err}",
                            req.name
                        ));
                        continue;
                    }
                }
            };
            let config = helix_core::syntax::config::LanguageServerConfiguration {
                command: req.command.clone(),
                args: req.args.clone(),
                environment,
                config: req.config.clone(),
                timeout: req.timeout,
                required_root_patterns,
            };
            match loader.with_runtime_server(&language, &req.name, config) {
                Ok(new) => {
                    loader = new;
                    touched_languages.insert(language);
                    next_applied.insert(req.name.clone());
                }
                Err(err) => {
                    self.session.editor.set_error(format!(
                        "lsp.register_server '{}' ({language}): {err}",
                        req.name
                    ));
                }
            }
        }

        // 插件 server 被注销：用**旧** loader 找它挂过的语言
        for name in self
            .applied_lsp_servers
            .iter()
            .filter(|name| !next_applied.contains(*name))
        {
            for language in languages_with_server(&old_loader, name) {
                touched_languages.insert(language);
            }
            removed_servers.push(name.clone());
        }
        removed_servers.sort_unstable();
        removed_servers.dedup();

        let loader = Arc::new(loader);
        self.session.editor.syn_loader.store(loader.clone());

        // 只更新受影响语言的文档；用手动语言配置（不重新按路径检测，避免覆盖 :set-language）
        let ids: Vec<_> = self
            .session
            .editor
            .documents
            .values()
            .map(|d| d.id())
            .collect();
        for id in &ids {
            let language_id = match self.session.editor.documents.get(id) {
                Some(doc) => doc.language_name().map(str::to_string),
                None => continue,
            };
            let Some(language_id) = language_id else {
                continue;
            };
            if !touched_languages.contains(&language_id) {
                continue;
            }
            let config = loader
                .language_configs()
                .find(|c| c.language_id == language_id)
                .cloned()
                .map(Arc::new);
            if let Some(doc) = self.session.editor.documents.get_mut(id) {
                doc.set_language(config, &loader);
            }
        }
        for id in &ids {
            let touched = self
                .session
                .editor
                .documents
                .get(id)
                .and_then(|doc| doc.language_name())
                .is_some_and(|name| touched_languages.contains(name));
            if touched {
                self.session.editor.launch_language_servers(*id);
            }
        }
        for name in removed_servers {
            self.shutdown_language_server(&name);
        }
        self.applied_managed = applied_next;
        self.applied_lsp_servers = next_applied;
    }

    /// 注销后真正停掉 client（只移配置不够；否则进程会挂到编辑器退出）。
    fn shutdown_language_server(&mut self, name: &str) {
        let ids: Vec<_> = self
            .session
            .editor
            .language_servers
            .iter_clients()
            .filter(|client| client.name() == name)
            .map(|client| client.id())
            .collect();
        for id in ids {
            if let Some(client) = self.session.editor.language_servers.get_by_id(id) {
                client.force_shutdown();
            }
            self.session.editor.language_servers.remove_by_id(id);
        }
    }

    fn apply_option_write(&mut self, write: &helix_js::SetOptionReq) -> anyhow::Result<()> {
        let old = self.config.load().editor.clone();
        let mut value = serde_json::to_value(&old)?;
        let new_value: serde_json::Value = serde_json::from_str(&write.value)?;
        helix_js::options::apply_json_path(&mut value, &write.path, new_value)
            .map_err(anyhow::Error::msg)?;
        // deny_unknown_fields 在这里兜底：拼错/类型不符都会反序列化失败
        let new_editor: helix_view::editor::Config = serde_json::from_value(value)?;

        let mut app_config = (*self.config.load().clone()).clone();
        app_config.editor = new_editor;
        self.config.store(Arc::new(app_config));
        self.session.editor.refresh_config(&old);
        if let Err(err) = self
            .terminal
            .reconfigure((&self.config.load().editor).into())
        {
            self.session.editor.set_error(err.to_string());
        }
        if let Some(host) = self.session.js_host.as_deref_mut() {
            host.cache_config(&serde_json::to_string(&self.config.load().editor)?);
            host.mark_runtime_option(&write.path);
        }
        Ok(())
    }

    /// JS 插件异步事件泵：worker 结果 → 主线程 JS 回调 → 应用回调入队的编辑/消息。
    /// 返回 true 表示消费了事件（调用方据此决定是否强制重绘）。
    /// 幂等：drain 到空队列，重复调用为 no-op。
    fn pump_term_events(&mut self) -> bool {
        let st = self
            .session
            .js_host
            .as_deref()
            .map(|h| h.state_rc().clone());
        // 局部键位回收：buffer 关闭后它那层 `buffer:` scope 不能留给下一个同 id 文档。
        // 只在确实有局部 buffer 键位时才做（绝大多数会话没有，省掉每帧遍历）。
        if self
            .compositor
            .find::<ui::EditorView>()
            .is_some_and(|view| view.keymaps.has_local_scopes())
        {
            let open_ids: std::collections::HashSet<u64> = self
                .session
                .editor
                .documents
                .values()
                .map(|d| d.id().as_u64())
                .collect();
            let open_paths: std::collections::HashSet<String> = self
                .session
                .editor
                .documents
                .values()
                .filter_map(|d| d.path().map(|p| p.to_string_lossy().into_owned()))
                .collect();
            if let Some(view) = self.compositor.find::<ui::EditorView>() {
                view.keymaps.prune_buffer_scopes(&open_ids, &open_paths);
            }
        }

        // 插件主题覆盖（独立于 term 事件：set_theme/reset_theme 置位即应用，即使无进程事件）
        let (theme_changed, theme_overrides) = match st.as_deref() {
            Some(st) => {
                let dirty = helix_js::take_theme_dirty_in(st);
                let overrides = dirty.then(|| helix_js::theme_overrides_in(st));
                (dirty, overrides)
            }
            None => (false, None),
        };
        if let Some(overrides) = theme_overrides {
            crate::commands::typed::apply_theme_overrides(
                &mut self.session.editor,
                Some(&overrides),
            );
        }
        // 诊断标记图标（JS set_diagnostic_icons 后同步到 gutter 渲染）
        let diag_icons = st
            .as_deref()
            .map(helix_js::take_diagnostic_icons_in)
            .unwrap_or_default();
        if !diag_icons.is_empty() {
            self.session.editor.diagnostic_icons = diag_icons;
        }
        let (term_events, async_events, lsp_results) = match st.as_deref() {
            Some(st) => (
                helix_js::drain_term_events_in(st),
                helix_js::drain_async_events_in(st),
                helix_js::drain_lsp_results_in(st),
            ),
            None => (Vec::new(), Vec::new(), Vec::new()),
        };
        let lsp_requests = match st.as_deref() {
            Some(st) => helix_js::take_lsp_requests(st),
            None => Vec::new(),
        };
        // DAP：快照每轮刷一次（几十条数据），再取走待派发的 `helix.dap.*` 请求。
        // 快照必须先刷：插件在 `dap-stopped` 事件里读 `sessions()` 要看到新状态。
        crate::commands::dap::refresh_dap_snapshots(
            &self.session.editor,
            self.session.js_host.as_deref_mut(),
        );
        let mut dap_requests = st
            .as_deref()
            .map(helix_js::dap::take_requests)
            .unwrap_or_default();
        // 会话事件（`dap-*`）在这里统一发给插件：`Editor` 不依赖 helix-js，只排队。
        // 构建/调试输出的**流式**通道：worker 线程 push、这里 drain 成事件
        // （空则 no-op；每帧一次，成本是一个空 Vec 的分配）
        let streamed = crate::dap_output::drain(&crate::dap_output::queue(&self.session.editor));
        if !streamed.is_empty() {
            for line in streamed {
                self.session
                    .editor
                    .push_debug_output(0, &line.category, &line.line);
                self.session.editor.emit_dap_event(
                    "dap-output",
                    serde_json::json!({
                        "id": 0,
                        "category": line.category,
                        "output": format!("{}\n", line.line),
                    }),
                );
            }
            let output_open = self
                .session
                .editor
                .debug_views
                .get(crate::debug_ui::OUTPUT_KEY)
                .is_some_and(|id| self.session.editor.documents.contains_key(id));
            if output_open {
                crate::debug_ui::refresh_output(&mut self.session.editor, false);
            }
        }

        // `runInTerminal`：优先走核心内置终端，不可用时回退外部终端。
        let terminal_requests = std::mem::take(&mut self.session.editor.dap_terminal_requests);
        for request in terminal_requests {
            crate::commands::dap::fallback_run_in_terminal(
                &mut self.session.editor,
                st.as_deref(),
                request,
            );
        }

        let dap_events = std::mem::take(&mut self.session.editor.pending_dap_events);
        if !dap_events.is_empty() {
            // **先刷快照再发事件**：`helix.dap.sessions()/list_breakpoints()` 读的是缓存快照，
            // 而快照平时只在"有 DAP 请求完成"时刷新。会话结束时没有任何请求 ⇒ 插件拿到的
            // 还是"会话还在"的旧快照（现象：按 `T` 之后面板收了，状态栏还挂着 `#1 ⏸ t…`）。
            crate::commands::dap::refresh_dap_snapshots(&self.session.editor, None);
        }
        if let Some(st) = st.as_deref() {
            for (name, payload) in &dap_events {
                helix_js::dap::emit_event_in(st, name, payload);
            }
        }
        // 事件回调可能马上调用 `helix.dap.reply_run_in_terminal`（以及别的 DAP API）：
        // 这里再取一次，保证同一帧就能派发，不用等下一次红/事件唤醒。
        let mut event_dap_requests = st
            .as_deref()
            .map(helix_js::dap::take_requests)
            .unwrap_or_default();
        dap_requests.append(&mut event_dap_requests);
        // DAP 动作队列：命令与 Picker 回调只"排队"，这里（唯一同时握有 `&mut Editor` 与
        // `&mut Jobs` 的地方）把它们变成异步任务。
        //
        // **必须放在下面的早退判断之前**：
        // ① 它同时排空"编辑导致的断点行号重映射"队列，而普通编辑不产生 term/LSP 事件
        //    ⇒ 放在早退之后的话，改一行文本永远等不到回放（实测：插行后断点不跟走）；
        // ② 命令里入队的 continue/next 之类也不再依赖"恰好有别的 I/O 事件"才被派发。
        // 也因为它在 `pump_jobs` 之前，同一帧新入队的 job 会被立刻泵到（与注释意图一致）。
        crate::commands::dap::dispatch_dap_intents(
            &mut self.session.editor,
            &mut self.compositor,
            &mut self.jobs,
            self.session.js_host.as_deref_mut(),
        );

        if term_events.is_empty()
            && async_events.is_empty()
            && lsp_results.is_empty()
            && lsp_requests.is_empty()
            && dap_requests.is_empty()
        {
            // 仅 fs-watcher 事件:resolve 内部 drain(空则 no-op);回调可能编辑/echo
            if let Some(st) = st.as_deref() {
                let _ = helix_js::watch::resolve_watch_events_in(st);
                // server 任务事件(worker 回投)与 fs-watcher 同例:单独到达也无其他事件泵,
                // 早退路径 resolve,回调可能 echo/编辑(尾部统一 drain 消息/UI 请求)
                let _ = helix_js::server_tasks::resolve_events_in(st);
                // 早退路径也要泵纯 JS 微任务(Promise.resolve().then(...) 不经过 term/async 事件)
                if let Err(err) = helix_js::pump_jobs_in(st) {
                    log::error!("promise job pump: {err}");
                }
            }
            // 早退路径也须 drain 消息/UI 请求：picker action 等经 compositor 回调的 JS
            // echo/OpenPicker 不经过命令或事件边界，此前滞留到下次全量泵（无事件时永不
            // 发生 → 状态栏不回显、请求不生效）。pump_jobs 的续体可能 push 二者。
            let msgs = crate::commands::typed::take_messages_for(self.session.js_host.as_deref());
            if !msgs.is_empty() {
                self.session.editor.set_status(msgs.join(" "));
            }
            let reqs =
                crate::commands::typed::take_ui_requests_for(self.session.js_host.as_deref());
            if let Err(err) =
                crate::commands::typed::apply_ui_requests(self.session.js_host.as_deref_mut(), reqs)
            {
                self.session.editor.set_error(err.to_string());
            }
            self.drain_native_commands();
            self.apply_option_writes();
            self.reconcile_language_overlays(false);
            return theme_changed;
        }
        let mut error = None;
        let watched = match st.as_deref() {
            Some(st) => helix_js::watch::resolve_watch_events_in(st),
            None => Ok(()),
        };
        if let Err(e) = watched {
            error = Some(e);
        }
        let tasks = match st.as_deref() {
            Some(st) => helix_js::server_tasks::resolve_events_in(st),
            None => Ok(()),
        };
        if let Err(e) = tasks {
            error = Some(e);
        }
        for event in term_events {
            // 进程退出：把退出码记到对应终端组件（选择器显示 exited N）。
            if let helix_js::TermEvent::Exit(pty_id, code, _) = &event {
                self.compositor
                    .layout_tree()
                    .mark_terminal_exited(*pty_id, *code);
            }
            // 事件 id 在变体内部，resolve 前解出
            let id = match &event {
                helix_js::TermEvent::Spawn(id, _)
                | helix_js::TermEvent::Chunk(id, _)
                | helix_js::TermEvent::Exit(id, _, _) => *id,
            };
            // 没有宿主 ⇒ 没有 JS 侧 promise 要兑现(worker 事件本身已消费)
            let resolved = match st.as_deref() {
                Some(st) => helix_js::resolve_term_event(st, id, event),
                None => Ok(()),
            };
            if let Err(err) = resolved {
                error = Some(err);
            }
        }
        for event in async_events {
            // 异步 fs 事件：id 同样在变体内部；回调可能编辑文档/echo，尾部统一 drain
            let id = match &event {
                helix_js::AsyncEvent::FsRead(id, _)
                | helix_js::AsyncEvent::FsWrite(id, _)
                | helix_js::AsyncEvent::FsStat(id, _)
                | helix_js::AsyncEvent::FsGlob(id, _)
                | helix_js::AsyncEvent::FsTree(id, _)
                | helix_js::AsyncEvent::BufferText(id, _) => *id,
            };
            let resolved = match st.as_deref() {
                Some(st) => helix_js::resolve_async_event(st, id, event),
                None => Ok(()),
            };
            if let Err(err) = resolved {
                error = Some(err);
            }
        }
        // 段 A：LSP 响应 → 先应用编辑（编辑生效）再兑现 Promise（须在 pump_jobs 前，.then 才能同帧跑）
        for r in lsp_results {
            let helix_js::LspResult { id, result, apply } = r;
            // 有编辑载荷 → 先应用；成功覆写为摘要 JSON，失败 resolve null（不 panic）
            let result = match apply {
                Some(apply) => match apply_lsp_edits(&mut self.session.editor, apply) {
                    Ok(summary) => Ok(Some(summary)),
                    Err(err) => {
                        log::error!("lsp apply {id}: {err}");
                        Ok(None)
                    }
                },
                None => result,
            };
            let resolved = match st.as_deref() {
                Some(st) => helix_js::resolve_lsp(st, id, result),
                None => Ok(()),
            };
            if let Err(err) = resolved {
                log::error!("lsp result {id}: {err}");
            }
        }
        // 段 B：LSP 请求 → 发往 language server（无 server / 不支持 → 同步 resolve null）
        if let Some(st) = st.as_deref() {
            for req in lsp_requests {
                handle_lsp_request(st, &self.session.editor, req);
            }
        }
        // 段 C：DAP 请求 → 变成"后台任务 + 回主线程兑现"（`dispatch_dap_request` 只入 `jobs`，
        // 不阻塞：真正的请求在 tokio 任务里跑，回主线程后先改状态再兑现 Promise）。
        for req in dap_requests {
            crate::commands::dap::dispatch_dap_request(
                &mut self.session.editor,
                &mut self.jobs,
                req,
            );
        }
        // 泵 promise job 队列（.then/.catch/await 恢复）；空队列即时返回。
        // 放 resolve 之后：promise settle 只是入队，须在 take_messages/take_edits 前泵出，
        // 否则 .then 里 echo/编辑的消息要等下一帧且早退路径不 drain，会滞留。
        if let Some(st) = st.as_deref() {
            if let Err(err) = helix_js::pump_jobs_in(st) {
                log::error!("promise job pump: {err}");
            }
        }
        let cursor_reqs = st
            .as_deref()
            .map(helix_js::take_cursor_requests_in)
            .unwrap_or_default();
        if !cursor_reqs.is_empty() {
            if let Err(err) = crate::commands::typed::apply_cursor_requests(
                &mut self.session.editor,
                &cursor_reqs,
            ) {
                error = error.or(Some(err));
            }
        }
        // 输出立即上屏：处理过事件就请求重绘（约 33ms 内事件循环唤醒再 pump），
        // 替代“等下一次按键或 idle(250ms) 才泵”——终端回显/输出不再滞后。
        helix_event::request_redraw();
        let edits = st
            .as_deref()
            .map(helix_js::take_edits_in)
            .unwrap_or_default();
        if !edits.is_empty() {
            if let Err(err) =
                crate::commands::typed::apply_plugin_edits(&mut self.session.editor, &edits)
            {
                error = error.or(Some(err));
            }
        }
        let decorations = st
            .as_deref()
            .map(helix_js::take_decorations_in)
            .unwrap_or_default();
        if !decorations.is_empty() {
            if let Err(err) = crate::commands::typed::apply_plugin_decorations(
                &mut self.session.editor,
                &decorations,
            ) {
                error = error.or(Some(err));
            }
        }
        let msgs = crate::commands::typed::take_messages_for(self.session.js_host.as_deref());
        match error {
            Some(err) => self.session.editor.set_error(err.to_string()),
            None if !msgs.is_empty() => self.session.editor.set_status(msgs.join(" ")),
            _ => {}
        }
        let reqs = crate::commands::typed::take_ui_requests_for(self.session.js_host.as_deref());
        if let Err(err) =
            crate::commands::typed::apply_ui_requests(self.session.js_host.as_deref_mut(), reqs)
        {
            self.session.editor.set_error(err.to_string());
        }
        self.drain_native_commands();
        self.apply_option_writes();
        self.reconcile_language_overlays(false);
        true
    }

    /// Start an isolated protocol plugin worker/broker owned by this session.
    pub fn start_protocol_plugin(
        &mut self,
        descriptor: helix_protocol::PluginDescriptor,
        config: serde_json::Value,
        timeout: std::time::Duration,
    ) -> Result<(), helix_protocol::RpcError> {
        let runtime =
            crate::plugin_protocol::ProtocolPluginRuntime::start(descriptor, config, timeout)?;
        crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
            plugins.runtimes.push(runtime);
        });
        Ok(())
    }

    pub fn protocol_plugin_count(&self) -> usize {
        crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
            plugins.runtimes.len()
        })
    }

    /// Dispatch a command to an isolated protocol plugin worker and pump any
    /// resulting UI patches into the compositor.
    pub fn run_protocol_plugin_command(
        &mut self,
        plugin: &str,
        command: &str,
        args: Vec<String>,
    ) -> Result<serde_json::Value, String> {
        let result =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                let Some(runtime) = plugins
                    .runtimes
                    .iter_mut()
                    .find(|runtime| runtime.name() == plugin)
                else {
                    return Err(format!("no protocol plugin runtime named '{plugin}'"));
                };
                runtime
                    .command(
                        command,
                        args,
                        serde_json::json!({}),
                        std::time::Duration::from_secs(5),
                    )
                    .map_err(|error| format!("{:?}: {}", error.code, error.message))
            })?;
        self.pump_protocol_plugins();
        Ok(result)
    }

    /// Route a declarative UI input event to a named protocol plugin worker.
    pub fn route_protocol_ui_input(
        &mut self,
        plugin: &str,
        event: helix_protocol::UiInputEvent,
    ) -> Result<serde_json::Value, String> {
        let result =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                let Some(runtime) = plugins
                    .runtimes
                    .iter_mut()
                    .find(|runtime| runtime.name() == plugin)
                else {
                    return Err(format!("no protocol plugin runtime named '{plugin}'"));
                };
                runtime
                    .input_event(event, std::time::Duration::from_secs(5))
                    .map_err(|error| format!("{:?}: {}", error.code, error.message))
            })?;
        self.pump_protocol_plugins();
        Ok(result)
    }

    /// Event-loop boundary: inject real editor snapshots and apply queued UI
    /// patch batches from isolated protocol plugins.
    /// Run callbacks dispatched to the job channel that are already ready.
    pub fn drain_ready_callbacks(&mut self) {
        loop {
            let next = self.jobs.callbacks.try_recv();
            match next {
                Ok(callback) => {
                    if let Some(job) = self.jobs.handle_callback(
                        &mut self.session.editor,
                        &mut self.compositor,
                        self.session.js_host.as_deref_mut(),
                        Ok(Some(callback)),
                    ) {
                        self.jobs.add(job);
                    }
                }
                Err(_) => break,
            }
        }
    }

    /// Evaluate queued core-UI templates and poll async worker template responses.
    /// Returns true while template evaluation work is still pending/in flight.
    pub fn pump_templates(&mut self) -> bool {
        let st = self
            .session
            .js_host
            .as_deref()
            .map(|host| host.state_rc().clone());
        // Session-host surfaces evaluate at state/viewport boundaries; paint reads
        // the cached frame only.
        let surface_refreshed = st
            .as_deref()
            .is_some_and(helix_js::refresh_surface_frames_in);
        let (evaluated, pending) =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                let evaluated = plugins.pump_templates(st.as_deref());
                (evaluated, plugins.has_template_work())
            });
        if evaluated || surface_refreshed {
            // Template hooks may queue host UI actions (e.g. a keymap hint popup).
            let reqs =
                crate::commands::typed::take_ui_requests_for(self.session.js_host.as_deref());
            if !reqs.is_empty() {
                if let Err(err) = crate::commands::typed::apply_ui_requests(
                    self.session.js_host.as_deref_mut(),
                    reqs,
                ) {
                    self.session.editor.set_error(err.to_string());
                }
            }
        }
        evaluated || pending || surface_refreshed
    }

    pub fn pump_protocol_plugins(&mut self) {
        let plugin_overrides = self
            .session
            .js_host
            .as_deref()
            .map(|host| helix_js::plugin_overrides_json(host.state()))
            .unwrap_or_else(|| "{}".to_string());
        let pending_loads = self
            .session
            .js_host
            .as_deref()
            .map(|host| helix_js::take_protocol_loads_in(host.state()))
            .unwrap_or_default();
        for load in pending_loads {
            let descriptor = helix_protocol::PluginDescriptor {
                name: load.name.clone(),
                version: None,
                main: None,
                runtime: Some(load.runtime),
                permissions: helix_protocol::PermissionSet {
                    process: load.permissions.process,
                    fs_read: load.permissions.fs_read,
                    fs_write: load.permissions.fs_write,
                    editor: load.permissions.editor,
                },
            };
            let exists =
                crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                    plugins.runtimes.iter().any(|r| r.name() == load.name)
                });
            if exists {
                continue;
            }
            let init_config = crate::plugin_protocol::init_config_with_host_env(
                serde_json::json!({
                    "script": load.script.clone(),
                    "entry": load.entry_path,
                    "settings_schema": load.settings_schema,
                    "builtin": load.builtin,
                }),
                self.session.js_host.as_deref().map(|host| host.state()),
            );
            match crate::plugin_protocol::ProtocolPluginRuntime::start_with_runtime(
                descriptor,
                init_config,
                load.runtime,
                std::time::Duration::from_secs(5),
            ) {
                Ok(mut runtime) => {
                    // 协议运行时已真正启动 ⇒ 记录入口已加载（manifest 的 lazy/loaded 状态）。
                    if let Some(host) = self.session.js_host.as_deref() {
                        helix_js::record_protocol_loaded_in(host.state(), &load.key, &load.script);
                    }
                    runtime.set_manifest_keymaps(load.keymaps.clone());
                    let mut keymap_reqs = crate::plugin_protocol::manifest_keymap_requests(
                        &load.name,
                        &load.keymaps,
                        runtime.commands(),
                    );
                    keymap_reqs.extend(runtime.take_pending_keymaps());
                    crate::plugin_protocol::with_protocol_plugins(
                        &self.session.editor,
                        |plugins| plugins.runtimes.push(runtime),
                    );
                    if !keymap_reqs.is_empty() {
                        if let Err(error) = crate::commands::typed::apply_ui_requests(
                            self.session.js_host.as_deref_mut(),
                            keymap_reqs,
                        ) {
                            log::warn!(
                                "protocol plugin '{}' keymap bind failed: {error}",
                                load.name
                            );
                        }
                    }
                }
                Err(error) => {
                    log::warn!("protocol plugin '{}' failed to start: {error:?}", load.name);
                }
            }
        }
        self.pump_protocol_buffer_text();
        self.pump_protocol_watches();
        self.pump_protocol_server_bridges();
        let has_plugins =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                !plugins.runtimes.is_empty()
            });
        if !has_plugins {
            return;
        }
        use helix_protocol::SnapshotKind as K;
        let snapshots: Vec<(K, serde_json::Value)> = [
            K::Buffers,
            K::Windows,
            K::Panes,
            K::Layout,
            K::Config,
            K::Diagnostics,
        ]
        .into_iter()
        .map(|kind| {
            let value = if matches!(kind, K::Config) {
                serde_json::from_str(&plugin_overrides).unwrap_or_else(|_| serde_json::json!({}))
            } else {
                self.protocol_snapshot(kind)
            };
            (kind, value)
        })
        .collect();
        let mut snapshot_errors = Vec::new();
        let (mut batches, keymaps, actions, surface_requests) =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                for runtime in &mut plugins.runtimes {
                    runtime.set_snapshots(&snapshots);
                    snapshot_errors.extend(
                        runtime.push_snapshot_deltas(
                            &snapshots,
                            std::time::Duration::from_millis(500),
                        ),
                    );
                }
                let surface_requests = plugins
                    .runtimes
                    .iter_mut()
                    .flat_map(|runtime| {
                        runtime.take_pending_surface_opens(std::time::Duration::from_millis(500))
                    })
                    .collect::<Vec<_>>();
                let mut batches = std::mem::take(&mut plugins.retry_patches);
                batches.extend(plugins.runtimes.iter_mut().flat_map(|runtime| {
                    let batches = runtime.take_pending_patches();
                    for batch in &batches {
                        runtime.claim_surface(batch.surface_id);
                    }
                    batches
                }));
                let keymaps = plugins
                    .runtimes
                    .iter_mut()
                    .flat_map(|runtime| runtime.take_pending_keymaps())
                    .collect::<Vec<_>>();
                let actions = plugins
                    .runtimes
                    .iter_mut()
                    .flat_map(|runtime| runtime.take_pending_requests())
                    .collect::<Vec<_>>();
                (batches, keymaps, actions, surface_requests)
            });
        let pending_scopes =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                plugins
                    .runtimes
                    .iter_mut()
                    .flat_map(|runtime| {
                        let owner = runtime.name().to_string();
                        runtime
                            .take_pending_keymap_scopes()
                            .into_iter()
                            .map(move |(name, scope)| (owner.clone(), name, scope))
                    })
                    .collect::<Vec<_>>()
            });
        if !pending_scopes.is_empty() {
            if let Some(st) = self.session.js_host.as_deref().map(|host| host.state_rc()) {
                for (owner, name, scope) in pending_scopes {
                    if let Err(error) =
                        helix_js::keymap_scope::register_scope_json_in(st, &name, &scope, &owner)
                    {
                        log::warn!(
                            "protocol plugin keymap scope '{name}' registration failed: {error}"
                        );
                    }
                }
            }
        }
        let pending_providers =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                plugins
                    .runtimes
                    .iter_mut()
                    .flat_map(|runtime| runtime.take_pending_providers())
                    .collect::<Vec<_>>()
            });
        if !pending_providers.is_empty() {
            if let Some(st) = self.session.js_host.as_deref().map(|host| host.state_rc()) {
                for provider in pending_providers {
                    if let Err(error) =
                        helix_js::content_api::register_provider_in(st, provider.clone())
                    {
                        log::warn!(
                            "protocol plugin provider '{}' registration failed: {error}",
                            provider.id
                        );
                    }
                }
            }
        }
        for (kind, error) in snapshot_errors {
            log::warn!(
                "protocol plugin snapshot delta failed for {kind:?}: {:?}: {}",
                error.code,
                error.message
            );
        }
        let mut ui_requests = keymaps;
        ui_requests.extend(actions);
        ui_requests.extend(surface_requests);
        if !ui_requests.is_empty() {
            if let Err(error) = crate::commands::typed::apply_ui_requests(
                self.session.js_host.as_deref_mut(),
                ui_requests,
            ) {
                log::warn!("protocol plugin UI request failed: {error}");
            }
        }
        let mut retry = Vec::new();
        for batch in batches.drain(..) {
            match self.compositor.apply_ui_patch_batch(batch.clone()) {
                Ok(true) => {}
                Ok(false) => retry.push(batch),
                Err(error) => log::warn!("protocol ui patch failed: {error}"),
            }
        }
        if !retry.is_empty() {
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                plugins.retry_patches.extend(retry);
            });
            helix_event::request_redraw();
        }
        let closes =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                plugins.take_pending_surface_closes()
            });
        for surface_id in closes {
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                plugins.close_surface(surface_id, std::time::Duration::from_millis(500))
            });
            if !self.compositor.close_popup_by_id(surface_id) {
                self.compositor
                    .close_panel_by_id(surface_id, self.session.js_host.as_deref_mut());
            }
        }
    }

    /// Answer worker `helix.buffer.text` requests from the host editor's Rope
    /// snapshot, then forward the result back to the owning worker.
    fn pump_protocol_buffer_text(&mut self) {
        const MAX_ROUNDS: usize = 32;
        let timeout = std::time::Duration::from_millis(500);
        for _ in 0..MAX_ROUNDS {
            let requests =
                crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                    plugins.take_pending_buffer_text()
                });
            if requests.is_empty() {
                return;
            }
            for (plugin, request) in requests {
                let result = crate::commands::typed::snapshot_buffer_text(
                    &self.session.editor,
                    &helix_js::BufferTextReq {
                        id: request.buffer_id,
                        start: request.start,
                        end: request.end,
                        promise: request.request_id,
                    },
                );
                let outcome = crate::plugin_protocol::with_protocol_plugins(
                    &self.session.editor,
                    |plugins| {
                        plugins.deliver_buffer_text(&plugin, request.request_id, result, timeout)
                    },
                );
                match outcome {
                    Some(Ok(messages)) if !messages.is_empty() => {
                        self.session.editor.set_status(messages.join(" "));
                    }
                    Some(Err(error)) => {
                        log::warn!(
                            "protocol buffer text for '{plugin}' failed: {:?}: {}",
                            error.code,
                            error.message
                        );
                    }
                    _ => {}
                }
            }
        }
        let more = crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
            plugins.has_pending_buffer_text()
        });
        if more {
            // We are inside render before `start_frame()`, which drains redraw
            // notifications; schedule the follow-up pump after this frame.
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async {
                    tokio::task::yield_now().await;
                    helix_event::request_redraw();
                });
            } else {
                helix_event::request_redraw();
            }
        }
    }

    /// Apply worker `helix.watch` / `helix.unwatch` requests and forward
    /// debounced filesystem changes back to the owning worker callbacks.
    fn pump_protocol_watches(&mut self) {
        const MAX_ROUNDS: usize = 32;
        let timeout = std::time::Duration::from_millis(500);
        for _ in 0..MAX_ROUNDS {
            let mut did_work = false;
            let requests =
                crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                    plugins.take_pending_watch_requests()
                });
            for (plugin, request) in requests {
                did_work = true;
                crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                    plugins.apply_pending_watch_request(&plugin, request)
                });
            }
            let events =
                crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                    plugins.drain_protocol_watch_events()
                });
            for (plugin, watch_id, changes) in events {
                did_work = true;
                let outcome = crate::plugin_protocol::with_protocol_plugins(
                    &self.session.editor,
                    |plugins| {
                        plugins.deliver_protocol_watch_event(&plugin, watch_id, changes, timeout)
                    },
                );
                match outcome {
                    Some(Ok(messages)) if !messages.is_empty() => {
                        self.session.editor.set_status(messages.join(" "));
                    }
                    Some(Err(error)) => {
                        log::warn!(
                            "protocol watch event for '{plugin}' failed: {:?}: {}",
                            error.code,
                            error.message
                        );
                    }
                    _ => {}
                }
            }
            if !did_work {
                return;
            }
        }
        let more = crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
            plugins.has_pending_watch_requests()
        });
        if more {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async {
                    tokio::task::yield_now().await;
                    helix_event::request_redraw();
                });
            } else {
                helix_event::request_redraw();
            }
        }
    }

    /// Bridge worker `helix.server.rows/task` requests to the host server manager
    /// and forward background task events back into the owning worker.
    fn pump_protocol_server_bridges(&mut self) {
        let timeout = std::time::Duration::from_millis(500);
        crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
            plugins.drain_server_task_events(timeout)
        });
        let tasks =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                plugins.take_pending_server_tasks()
            });
        if !tasks.is_empty() {
            let host_state = self
                .session
                .js_host
                .as_deref()
                .map(|host| host.state_rc().clone());
            if let Some(st) = host_state {
                for (plugin_name, task) in tasks {
                    let (sender, receiver) = helix_js::server_tasks::open_task_channel_in(&st);
                    crate::plugin_protocol::with_protocol_plugins(
                        &self.session.editor,
                        |plugins| {
                            plugins.register_server_task_receiver(
                                plugin_name.clone(),
                                task.task_id,
                                receiver,
                            );
                        },
                    );
                    let mapped: Vec<(String, String, Option<String>)> = task
                        .items
                        .into_iter()
                        .map(|item| (item.op, item.name, item.version))
                        .collect();
                    crate::commands::server_tasks::submit_with_service(
                        task.task_id,
                        mapped,
                        sender,
                        self.server_service.clone(),
                    );
                }
            }
        }
        let rows_requests =
            crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
                plugins.take_pending_server_rows()
            });
        if !rows_requests.is_empty() {
            let handle = tokio::runtime::Handle::try_current().ok();
            let timeout_copy = timeout;
            match handle {
                Some(handle) => {
                    std::thread::spawn(move || {
                        let rows = crate::server_snapshot::load_rows_with_probes();
                        handle.spawn(async move {
                            let _ = crate::job::dispatch(move |editor, _compositor, _js| {
                                for (plugin_name, request_id) in rows_requests {
                                    let outcome = crate::plugin_protocol::with_protocol_plugins(
                                        editor,
                                        |plugins| {
                                            plugins.deliver_server_rows(
                                                &plugin_name,
                                                request_id,
                                                rows.clone(),
                                                timeout_copy,
                                            )
                                        },
                                    );
                                    if let Some(Err(error)) = outcome {
                                        log::warn!(
                                            "protocol server rows for '{plugin_name}' failed: {:?}: {}",
                                            error.code,
                                            error.message
                                        );
                                    }
                                }
                            })
                            .await;
                        });
                    });
                }
                None => {
                    let rows = crate::server_snapshot::load_rows_with_probes();
                    for (plugin_name, request_id) in rows_requests {
                        let outcome = crate::plugin_protocol::with_protocol_plugins(
                            &self.session.editor,
                            |plugins| {
                                plugins.deliver_server_rows(
                                    &plugin_name,
                                    request_id,
                                    rows.clone(),
                                    timeout,
                                )
                            },
                        );
                        if let Some(Err(error)) = outcome {
                            log::warn!(
                                "protocol server rows for '{plugin_name}' failed: {:?}: {}",
                                error.code,
                                error.message
                            );
                        }
                    }
                }
            }
        }
    }

    /// Associate a host UI surface id with a protocol plugin runtime for input routing.
    pub fn claim_protocol_surface(&mut self, plugin: &str, surface_id: u64) -> bool {
        crate::plugin_protocol::with_protocol_plugins(&self.session.editor, |plugins| {
            let Some(runtime) = plugins
                .runtimes
                .iter_mut()
                .find(|runtime| runtime.name() == plugin)
            else {
                return false;
            };
            runtime.claim_surface(surface_id);
            true
        })
    }

    /// Apply a protocol UI patch batch to the active popup/panel proxy surface.
    pub fn apply_protocol_ui_patch_batch(
        &mut self,
        batch: helix_protocol::UiPatchBatch,
    ) -> Result<bool, String> {
        let applied = self.compositor.apply_ui_patch_batch(batch)?;
        if applied {
            helix_event::request_redraw();
        }
        Ok(applied)
    }

    /// Route a key to a protocol proxy surface (declarative input route).
    pub fn route_protocol_ui_key(
        &mut self,
        surface_id: u64,
        key: &helix_view::input::KeyEvent,
    ) -> Option<crate::ui::ui_proxy::PatchInputRoute> {
        self.compositor.route_ui_key(surface_id, key)
    }

    /// Build a protocol snapshot from live editor/compositor state.
    pub fn protocol_snapshot(&self, kind: helix_protocol::SnapshotKind) -> serde_json::Value {
        self.compositor
            .protocol_snapshot(&self.session.editor, kind)
    }

    async fn render(&mut self) {
        let st = self
            .session
            .js_host
            .as_deref()
            .map(|h| h.state_rc().clone());
        // 泵：worker 结果在每帧绘制前 resolve，回调的编辑/消息同帧上屏
        self.pump_term_events();
        // 核心界面模板只消费已到达/已入队的结果，绘制阶段不再同步进 JS 或 worker。
        self.pump_templates();
        self.pump_protocol_plugins();

        // `helix.run_command` 的核心回退与 `helix.command.run` 共用原生队列；
        // 按键路径已在 handle_terminal_events 末尾 drain，这里兜住启动脚本/异步
        // job 在非按键路径排进来的命令。
        self.drain_native_commands();
        // 队列里可能是 `quit`：最后一个视图已关时立即退出渲染，避免查死视图。
        if self.session.editor.should_close() {
            return;
        }

        // 折叠对账：光标落进折叠块**正文**时按 `[editor] fold-jump` 展开或跳过。
        // 放在渲染前（而不是每个命令里）：键、鼠标、`:goto`、搜索、插件编辑全部覆盖，
        // 且幂等（只在"光标看不见"时才动手，见 `Editor::apply_fold_jump`）。
        let fold_views: Vec<helix_view::ViewId> = self
            .session
            .editor
            .views
            .views()
            .map(|(view, _)| view.id)
            .collect();
        for view_id in fold_views {
            self.session.editor.apply_fold_jump(view_id);
        }

        if self.compositor.full_redraw {
            self.terminal.clear().expect("Cannot clear the terminal");
            self.compositor.full_redraw = false;
        }

        // `:bc` / 任意 Document 关闭路径都只动 `editor.views`；布局树里可能还挂着
        // 指向已删除 View 的 BufferLeaf。渲染前统一回收，避免下一帧 render panic。
        // 这是 O(打开 pane 数) 的 Rust 检查，不经过 JS。
        self.compositor.prune_stale_buffer_contents(
            &mut self.session.editor,
            self.session.js_host.as_deref_mut(),
        );

        // 按需同步会话快照：每类快照带修订号与读取兴趣位，只在变化且（首帧或有读者）
        // 时才序列化；无读者/无变化的帧不付全量 JSON 序列化成本。
        if let Some(st) = st.as_deref() {
            use helix_js::SnapshotKind as K;
            let sync_buffers = should_sync_snapshot(
                st,
                K::Buffers,
                snapshot_revision_buffers(&self.session.editor),
            );
            if sync_buffers {
                let json = crate::commands::typed::serialize_buffers(&self.session.editor);
                if let Some(host) = self.session.js_host.as_deref_mut() {
                    host.cache_buffers(&json);
                }
                helix_js::set_snapshot_published_in(
                    st,
                    K::Buffers,
                    snapshot_revision_buffers(&self.session.editor),
                );
            }
            let windows_rev =
                snapshot_revision_windows(&self.session.editor, self.compositor.layout_tree());
            if should_sync_snapshot(st, K::Windows, windows_rev) {
                let json = crate::commands::typed::serialize_windows(
                    &self.session.editor,
                    self.compositor.layout_tree(),
                );
                if let Some(host) = self.session.js_host.as_deref_mut() {
                    host.cache_windows(&json);
                }
                helix_js::set_snapshot_published_in(st, K::Windows, windows_rev);
            }
            let folds_rev = snapshot_revision_folds(&self.session.editor);
            if should_sync_snapshot(st, K::Folds, folds_rev) {
                let json = crate::commands::typed::serialize_folds(&self.session.editor);
                if let Some(host) = self.session.js_host.as_deref_mut() {
                    host.cache_folds(&json);
                }
                helix_js::set_snapshot_published_in(st, K::Folds, folds_rev);
            }
            let layout_folds_rev = snapshot_revision_layout_folds(&self.session.editor);
            if should_sync_snapshot(st, K::LayoutFolds, layout_folds_rev) {
                let json = crate::commands::typed::serialize_layout_folds(&self.session.editor);
                if let Some(host) = self.session.js_host.as_deref_mut() {
                    host.cache_layout_folds(&json);
                }
                helix_js::set_snapshot_published_in(st, K::LayoutFolds, layout_folds_rev);
            }
            if !self.layout_cache_primed {
                // 新会话第一次渲染就把布局灌进缓存：`:layout save` / `helix.layout.get()`
                // 不必等到"改过一次布局"才有数据（只写缓存，不发事件）。
                self.layout_cache_primed = true;
                let dump = self.compositor.layout_tree().dump();
                if let Ok(json) = serde_json::to_string(&dump) {
                    if let Some(host) = self.session.js_host.as_deref() {
                        helix_js::cache_layout(host.state(), &json);
                    }
                }
            }
            // 诊断快照:贵的那份(每条 message 都要复制+序列化),只有读过 `helix.diagnostics()`
            // 且内容修订变化时才更新；首次读取允许空一帧（与既有按需模型一致）。
            let diag_rev = snapshot_revision_diagnostics(&self.session.editor);
            if should_sync_snapshot(st, K::Diagnostics, diag_rev)
                && helix_js::snapshot_wanted_in(st, K::Diagnostics)
            {
                let json = crate::commands::typed::serialize_diagnostics(&self.session.editor);
                if let Some(host) = self.session.js_host.as_deref_mut() {
                    host.cache_diagnostics(&json);
                }
                helix_js::set_snapshot_published_in(st, K::Diagnostics, diag_rev);
            }
        }
        // `lsp-diagnostics` 事件：诊断变更在 helix-view 侧排队（那里拿不到 JS 宿主），
        // 这里排空成 JS 事件。位置选在 render —— 与 cursor 事件同一类边界
        // （确定不在 JS 调用树内，`with_engine` 才不会撞重入 panic）。
        let pending_diags = self.session.editor.take_pending_diagnostics();
        let has_diag_listener = st
            .as_deref()
            .is_some_and(helix_js::diagnostics::has_diagnostics_listener_in);
        if !pending_diags.is_empty() && has_diag_listener {
            for doc_id in pending_diags {
                let Some(id) =
                    crate::handlers::diagnostics::doc_id_by_u64(&self.session.editor, doc_id)
                else {
                    continue; // 文档已关闭
                };
                let json =
                    crate::handlers::diagnostics::doc_diagnostics_json(&self.session.editor, id);
                if let Some(st) = st.as_deref() {
                    helix_js::diagnostics::emit_lsp_diagnostics_in(st, doc_id, &json);
                }
            }
        }
        // 光标/选区变化检测(帧级节流:变化才 emit)
        let cursor_change =
            crate::plugins_cursor::cursor_change(&self.session.editor, &mut self.last_cursor);
        let count = crate::plugins_cursor::selection_count(&self.session.editor);
        let changed_sel = count != self.last_selection_count;
        if changed_sel {
            self.last_selection_count = count;
        }
        if cursor_change.is_some() || changed_sel {
            let pos = cursor_change
                .or_else(|| crate::plugins_cursor::current_cursor(&self.session.editor));
            if let Some((doc_id, row, col)) = pos {
                let mode = match self.session.editor.mode() {
                    helix_view::document::Mode::Insert => "insert",
                    helix_view::document::Mode::Normal => "normal",
                    helix_view::document::Mode::Select => "select",
                };
                if let Some(st) = st.as_deref() {
                    if cursor_change.is_some() {
                        helix_js::cursor::emit_cursor_move(st, doc_id, row, col, mode);
                    }
                    if changed_sel {
                        helix_js::cursor::emit_selection_change_in(st, doc_id, count, row, col);
                    }
                }
            }
        }

        let mut cx = crate::compositor::Context {
            editor: &mut self.session.editor,
            jobs: &mut self.jobs,
            scroll: None,
            // D-2 收尾:把宿主交给**每帧/每次输入**的 compositor::Context。
            // 这是宿主显式路径能否生效的关键一环 —— 没有它,`Context::js_*` 包装
            // 与 `flush_layout_change` 都会退回 legacy 隐式解析(泵入口等于没接)。
            js: self.session.js_host.as_deref_mut(),
        };

        helix_event::start_frame();
        cx.editor.needs_redraw = false;
        self.compositor.sync_content_focus(&mut cx);

        let area = self
            .terminal
            .autoresize()
            .expect("Unable to determine terminal size");
        if let Some(st) = st.as_deref() {
            helix_js::set_viewport_in(st, area.width, area.height);
        }

        // TODO: need to recalculate view tree if necessary

        let surface = self.terminal.current_buffer_mut();

        self.compositor.render(area, surface, &mut cx);
        let (pos, kind) = self.compositor.cursor(area, &self.session.editor);
        // reset cursor cache
        self.session.editor.cursor_cache.reset();

        let pos = pos.map(|pos| (pos.col as u16, pos.row as u16));
        self.terminal.draw(pos, kind).unwrap();
    }

    pub async fn event_loop<S>(&mut self, input_stream: &mut S)
    where
        S: Stream<Item = std::io::Result<TerminalEvent>> + Unpin,
    {
        self.render().await;

        loop {
            if !self.event_loop_until_idle(input_stream).await {
                break;
            }
        }
    }

    pub async fn event_loop_until_idle<S>(&mut self, input_stream: &mut S) -> bool
    where
        S: Stream<Item = std::io::Result<TerminalEvent>> + Unpin,
    {
        loop {
            if self.session.editor.should_close() {
                return false;
            }

            use futures_util::StreamExt;

            tokio::select! {
                biased;

                Some(signal) = self.signals.next() => {
                    if !self.handle_signals(signal).await {
                        return false;
                    };
                }
                Some(event) = input_stream.next() => {
                    self.handle_terminal_events(event).await;
                }
                Some(callback) = self.jobs.callbacks.recv() => {
                    if let Some(job) = self.jobs.handle_callback(
                        &mut self.session.editor,
                        &mut self.compositor,
                        self.session.js_host.as_deref_mut(),
                        Ok(Some(callback)),
                    ) {
                        self.jobs.add(job);
                    }
                    // 请求处理可能已关掉最后一个视图(如 UiRequest::Quit ✓)⇒ 渲染前先按既有条件早退 ✓
                    // (RUST_BACKTRACE 实得:Tree::get ← active_leaf_info ← render ✓ —— 否则会查死视图 ⇒ panic ✗)
                    if self.session.editor.should_close() {
                        return false;
                    }
                    self.render().await;
                }
                Some(msg) = self.jobs.status_messages.recv() => {
                    let severity = match msg.severity{
                        helix_event::status::Severity::Hint => Severity::Hint,
                        helix_event::status::Severity::Info => Severity::Info,
                        helix_event::status::Severity::Warning => Severity::Warning,
                        helix_event::status::Severity::Error => Severity::Error,
                    };
                    // TODO: show multiple status messages at once to avoid clobbering
                    self.session.editor.status_msg = Some((msg.message, severity));
                    helix_event::request_redraw();
                }
                Some(callback) = self.jobs.wait_futures.next() => {
                    if let Some(job) = self.jobs.handle_callback(
                        &mut self.session.editor,
                        &mut self.compositor,
                        self.session.js_host.as_deref_mut(),
                        callback,
                    ) {
                        self.jobs.add(job);
                    }
                    // 请求处理可能已关掉最后一个视图(如 UiRequest::Quit ✓)⇒ 渲染前先按既有条件早退 ✓
                    // (RUST_BACKTRACE 实得:Tree::get ← active_leaf_info ← render ✓ —— 否则会查死视图 ⇒ panic ✗)
                    if self.session.editor.should_close() {
                        return false;
                    }
                    self.render().await;
                }
                event = self.session.editor.wait_event() => {
                    let _idle_handled = self.handle_editor_event(event).await;

                    #[cfg(feature = "integration")]
                    {
                        // Don't report idle while a save is still in flight, or an assertion on the post-save document state (e.g. its path,
                        // set in `handle_document_write`) can run before the `DocumentSavedEvent` is processed. Slow file I/O on Windows
                        // (atomic_save's rename/fsync dance over the still-open temp file) makes this race observable.
                        // Errors produce an event too, so it cannot hang.
                        if _idle_handled && self.session.editor.write_count == 0 {
                            // 与循环末尾保持一致：early return 也必须重臂 idle timer，
                            // 否则下一次 event_loop_until_idle 会等一个已被 clear 到远期的计时器。
                            self.session.editor.reset_idle_timer();
                            return true;
                        }
                    }
                }
            }

            // for integration tests only, reset the idle timer after every
            // event to signal when test events are done processing
            #[cfg(feature = "integration")]
            {
                self.session.editor.reset_idle_timer();
            }
        }
    }

    pub fn handle_config_events(&mut self, config_event: ConfigEvent) {
        let old_editor_config = self.session.editor.config();

        match config_event {
            ConfigEvent::Refresh => {
                let result = self.refresh_config();
                self.apply_config_refresh_report(result);
            }
            ConfigEvent::RefreshAndReloadPlugins => {
                let result = self.refresh_config();
                let config_error = match &result {
                    Err(err) => Some(err.to_string()),
                    Ok(report) => report.errors.first().cloned(),
                };
                self.apply_config_refresh_report(result);
                if let Err(err) = crate::commands::typed::reload_plugins(
                    self.session.js_host.as_deref_mut(),
                    &mut self.session.editor,
                ) {
                    self.session
                        .editor
                        .set_error(format!("config-reload all: {err}"));
                } else if let Some(error) = config_error {
                    self.session
                        .editor
                        .set_error(format!("config-reload all: config error: {error}"));
                }
            }

            // Since only the Application can make changes to Editor's config,
            // the Editor must send up a new copy of a modified config so that
            // the Application can apply it.
            ConfigEvent::Update(editor_config) => {
                let mut app_config = (*self.config.load().clone()).clone();
                app_config.editor = *editor_config;
                if let Err(err) = self.terminal.reconfigure((&app_config.editor).into()) {
                    self.session.editor.set_error(err.to_string());
                };
                self.config.store(Arc::new(app_config));
            }
            ConfigEvent::ThemeChanged => {
                let _ = self.terminal.backend_mut().set_background_color(
                    self.session
                        .editor
                        .theme
                        .try_get_exact("ui.background")
                        .and_then(|style| style.bg),
                );
                return;
            }
        }

        // Update all the relevant members in the editor after updating
        // the configuration.
        self.session.editor.refresh_config(&old_editor_config);

        // reset view position in case softwrap was enabled/disabled
        let scrolloff = self.session.editor.config().scrolloff;
        for (view, _) in self.session.editor.views.views() {
            let doc = doc_mut!(self.session.editor, &view.doc);
            view.ensure_cursor_in_view(doc, scrolloff);
        }
    }

    fn apply_config_refresh_report(&mut self, result: Result<crate::reload::ReloadReport, Error>) {
        match result {
            Ok(report) => report.apply_to_editor(&mut self.session.editor, "config"),
            Err(err) => {
                self.session.editor.set_error(err.to_string());
            }
        }
    }

    fn refresh_config(&mut self) -> Result<crate::reload::ReloadReport, Error> {
        let mut refresh_config = || -> Result<crate::reload::ReloadReport, Error> {
            let default_config = Config::load_default()
                .map_err(|err| anyhow::anyhow!("Failed to load config: {}", err))?;
            let origin = default_config.origin_label();
            let warnings = default_config.warnings.clone();

            // `[logging] max-size` 跟着 `:config-reload` 一起生效（下次写入就按新上限走）
            crate::logging::set_max_size(default_config.logging.max_size);

            // 图标主题：`setup.icons.theme` 改动后重建 active 主题
            if let Some(st) = self
                .session
                .js_host
                .as_deref()
                .map(|h| h.state_rc().clone())
            {
                if let Err(err) = helix_js::apply_setup_in(&st, default_config.init_setup.as_ref())
                {
                    self.session.editor.set_warning(format!("icons: {err}"));
                }
            }

            // Apply any change to editor.workspace_trust before reading local language config.
            self.session
                .editor
                .workspace_trust
                .set_config((&default_config.editor.workspace_trust).into());

            // Update the syntax language loader before setting the theme. Setting the theme will
            // call `Loader::set_scopes` which must be done before the documents are re-parsed for
            // the sake of locals highlighting.
            // 方案 B：base 只含 languages.toml + init.js setup；受管/插件挂接由
            // `reconcile_language_overlays` 在主题设置之后重建。
            self.base_lang_config = helix_core::config::user_lang_config_with_setup(
                &self.session.editor.workspace_trust,
                default_config.init_language_setup.as_ref(),
            )?;
            let base_loader = syntax::Loader::new(self.base_lang_config.clone())?;
            self.session.editor.syn_loader.store(Arc::new(base_loader));
            Self::load_configured_theme(
                &mut self.session.editor,
                &default_config,
                &mut self.terminal,
                self.theme_mode,
            );
            self.reconcile_language_overlays(true);

            // Re-parse any open documents with the new language config.
            let lang_loader = self.session.editor.syn_loader.load();
            for document in self.session.editor.documents.values_mut() {
                // Re-detect .editorconfig
                document.detect_editor_config();
                document.detect_language(&lang_loader);
                let diagnostics = Editor::doc_diagnostics(
                    &self.session.editor.language_servers,
                    &self.session.editor.diagnostics,
                    document,
                );
                document.replace_diagnostics(diagnostics, &[], None);
            }

            self.terminal.reconfigure((&default_config.editor).into())?;
            // 插件配置:合并 [plugins] 段覆盖 + 校验 → 缓存;错误显示
            let errors = crate::commands::typed::build_plugin_configs(
                self.session.js_host.as_deref(),
                &default_config,
            );
            // `[keys.<作用域>]` 覆盖也要跟着刷新（否则 `:config-reload` 后插件键位改动不生效）
            let mut errors = errors;
            errors.extend(crate::commands::typed::apply_key_scope_overrides(
                self.session.js_host.as_deref(),
                &default_config,
            ));
            // 键位：`:config-reload` 以前**不重建**键位表（启动快照）⇒ 改了 `[keys.*]`
            // 也必须重启才生效。现在重建 + **重放插件绑定**（`helix.map` 记录在宿主里），
            // 两者一起换掉，避免"用户的改动生效了、插件的绑定没了"这种半吊子状态。
            let replayed_bindings = {
                let rebuilt = crate::keymap::Keymaps::new(default_config.keys.clone());
                crate::keymap::set_runtime_keymaps(&default_config.keys);
                let bindings = self
                    .session
                    .js_host
                    .as_deref()
                    .map(|host| helix_js::plugin_key_bindings(host.state()))
                    .unwrap_or_default();
                let mut replayed = 0usize;
                for (scope, mode, key, command, owner, doc) in bindings {
                    match crate::commands::typed::parse_plugin_binding(
                        self.session.js_host.as_deref().map(|h| h.state()),
                        &mode,
                        &key,
                        &command,
                        doc.as_deref(),
                    ) {
                        Ok((m, keys, cmd)) => {
                            if scope.is_empty() {
                                rebuilt.insert_binding_owned(m, &keys, cmd, owner.as_deref());
                            } else {
                                rebuilt.insert_local_binding(
                                    &scope,
                                    m,
                                    &keys,
                                    cmd,
                                    owner.as_deref(),
                                );
                            }
                            replayed += 1;
                        }
                        Err(e) => log::warn!("重放插件键位 {scope} {mode} {key:?} 失败: {e}"),
                    }
                }
                if let Some(view) = self.compositor.find::<ui::EditorView>() {
                    view.keymaps = rebuilt;
                }
                if let Some(host) = self.session.js_host.as_deref_mut() {
                    host.cache_keymaps(&crate::keymap::serialize_keymaps());
                }
                replayed
            };

            // Store new config
            self.config.store(Arc::new(default_config));
            if let Some(host) = self.session.js_host.as_deref_mut() {
                host.cache_config(&serde_json::to_string(&self.config.load().editor)?);
                host.cache_option_sources(&self.config.load().option_sources_json());
                host.cache_option_schemas(&self.config.load().option_schemas_json());
            }
            Ok(crate::reload::ReloadReport::config(
                origin,
                warnings,
                errors,
                replayed_bindings,
            ))
        };

        refresh_config()
    }

    /// Load the theme set in configuration
    fn load_configured_theme(
        editor: &mut Editor,
        config: &Config,
        terminal: &mut Terminal,
        mode: Option<theme::Mode>,
    ) {
        let true_color = terminal.backend().supports_true_color()
            || config.editor.true_color
            || crate::true_color();
        let theme = config
            .theme
            .as_ref()
            .and_then(|theme_config| {
                let theme = theme_config.choose(mode);
                editor
                    .theme_loader
                    .load(theme)
                    .map_err(|e| {
                        log::warn!("failed to load theme `{}` - {}", theme, e);
                        e
                    })
                    .ok()
                    .filter(|theme| {
                        let colors_ok = true_color || theme.is_16_color();
                        if !colors_ok {
                            log::warn!(
                                "loaded theme `{}` but cannot use it because true color \
                                support is not enabled",
                                theme.name()
                            );
                        }
                        colors_ok
                    })
            })
            .unwrap_or_else(|| editor.theme_loader.default_theme(true_color));
        let _ = editor.set_theme(theme);
        crate::commands::typed::sync_theme_snapshot(editor);
    }

    #[cfg(windows)]
    // no signal handling available on windows
    pub async fn handle_signals(&mut self, _signal: ()) -> bool {
        true
    }

    #[cfg(not(windows))]
    pub async fn handle_signals(&mut self, signal: i32) -> bool {
        match signal {
            signal::SIGTSTP => {
                self.restore_term().unwrap();

                // SAFETY:
                //
                // - helix must have permissions to send signals to all processes in its signal
                //   group, either by already having the requisite permission, or by having the
                //   user's UID / EUID / SUID match that of the receiving process(es).
                let res = unsafe {
                    // A pid of 0 sends the signal to the entire process group, allowing the user to
                    // regain control of their terminal if the editor was spawned under another process
                    // (e.g. when running `git commit`).
                    //
                    // We have to send SIGSTOP (not SIGTSTP) to the entire process group, because,
                    // as mentioned above, the terminal will get stuck if `helix` was spawned from
                    // an external process and that process waits for `helix` to complete. This may
                    // be an issue with signal-hook-tokio, but the author of signal-hook believes it
                    // could be a tokio issue instead:
                    // https://github.com/vorner/signal-hook/issues/132
                    libc::kill(0, signal::SIGSTOP)
                };

                if res != 0 {
                    let err = std::io::Error::last_os_error();
                    eprintln!("{}", err);
                    let res = err.raw_os_error().unwrap_or(1);
                    std::process::exit(res);
                }
            }
            signal::SIGCONT => {
                // Copy/Paste from same issue from neovim:
                // https://github.com/neovim/neovim/issues/12322
                // https://github.com/neovim/neovim/pull/13084
                for retries in 1..=10 {
                    match self.terminal.claim() {
                        Ok(()) => break,
                        Err(err) if retries == 10 => panic!("Failed to claim terminal: {}", err),
                        Err(_) => continue,
                    }
                }

                // redraw the terminal
                let area = self.terminal.size();
                self.compositor.resize(area);
                self.terminal.clear().expect("couldn't clear terminal");

                self.render().await;
            }
            signal::SIGUSR1 => {
                let result = self.refresh_config();
                self.apply_config_refresh_report(result);
                self.render().await;
            }
            signal::SIGTERM | signal::SIGINT => {
                self.restore_term().unwrap();
                return false;
            }
            _ => unreachable!(),
        }

        true
    }

    pub async fn handle_idle_timeout(&mut self) {
        // JS 插件 doc-change 钩子：idle 间隔 = 防抖；revision 前进才触发
        if self
            .session
            .js_host
            .as_deref()
            .is_some_and(|h| helix_js::has_handlers_in(h.state(), "doc-change"))
        {
            // 按 DocumentId 记录每个文档上次的 revision（挂在 Editor 扩展槽里；
            // 每个 Application 有自己的 Editor，DocumentId 不会跨会话撞号）。
            let revisions = self
                .session
                .editor
                .with_extension::<LastRevisions, _>(|r| r.clone());
            let mut revision_map = revisions.0.lock().unwrap_or_else(|e| e.into_inner());
            // 阶段①：逐文档比对 revision，把**前进的**文档的 pending changes 取走。
            // 首次见到某文档只登记、不发事件（否则启动后第一轮 idle 会给每个打开的文件发一条）。
            let mut changed: Vec<(u64, Option<String>, String, Vec<helix_js::DocChange>)> =
                Vec::new();
            let mut alive: Vec<helix_view::DocumentId> = Vec::new();
            for (id, doc) in self.session.editor.documents.iter_mut() {
                alive.push(*id);
                // History 非 Copy；沿用 document.rs 的 take/set 模式读 revision
                let history = doc.history.take();
                let rev = history.current_revision();
                doc.history.set(history);
                let advanced = revision_map
                    .insert(*id, rev)
                    .is_some_and(|prev| prev != rev);
                // 两条判据缺一不可：
                // - revision 前进（命令路径：undo/redo 等只动 history 的写）
                // - pending 非空（**插件编辑**这类不 append 到命令历史的写；by_path 改后台
                //   buffer 就落在这里 —— 只看 revision 会漏发）
                if advanced || doc.has_pending_changes() {
                    let changes = doc.take_pending_changes();
                    let path = doc.path().map(|p| p.to_string_lossy().into_owned());
                    let text = doc.text().to_string();
                    changed.push((id.as_u64(), path, text, changes));
                }
            }
            // 关掉的文档不留条目（DocumentId 可能被复用）
            revision_map.retain(|k, _| alive.contains(k));
            drop(revision_map);
            // 当前文档排最后：监听方若只处理最后一条，看到的仍是"用户正在看的那个"
            let current_id = helix_view::current_ref!(self.session.editor)
                .1
                .id()
                .as_u64();
            changed.sort_by_key(|(id, ..)| *id == current_id);
            for (doc_id, path, text, changes) in changed {
                crate::commands::typed::emit_plugin_doc_change_for(
                    self.session.js_host.as_deref_mut(),
                    &mut self.session.editor,
                    doc_id,
                    path,
                    text,
                    &changes,
                );
            }
        }
        let mut cx = crate::compositor::Context {
            editor: &mut self.session.editor,
            jobs: &mut self.jobs,
            scroll: None,
            // D-2 收尾:把宿主交给**每帧/每次输入**的 compositor::Context。
            // 这是宿主显式路径能否生效的关键一环 —— 没有它,`Context::js_*` 包装
            // 与 `flush_layout_change` 都会退回 legacy 隐式解析(泵入口等于没接)。
            js: self.session.js_host.as_deref_mut(),
        };
        let should_render = self.compositor.handle_event(&Event::IdleTimeout, &mut cx);
        // idle 是 worker 完成后的主要唤醒点；泵过事件时必须重绘（仅 idle 本身不触发渲染）。
        //
        // **先无条件泵一次**再判断要不要渲染：`||` 是短路求值，`should_render`/`needs_redraw`
        // 为真时 `pump_term_events()` 根本不会跑 —— 而它里面才有 `pump_jobs()`。
        // 现象：插件在 `.then(...)` 里更新 UI（监视值/变量树刷新）要等用户下一次按键才生效
        // （实测：加监视后 ⌚ 行停在 `…`，按一下 j 才变成 `5 :int`）。
        let pumped = self.pump_term_events();
        if should_render || self.session.editor.needs_redraw || pumped {
            self.render().await;
        }
    }

    pub fn handle_document_write(&mut self, doc_save_event: DocumentSavedEventResult) {
        let doc_save_event = match doc_save_event {
            Ok(event) => event,
            Err(err) => {
                self.session.editor.set_error(err.to_string());
                return;
            }
        };

        let doc = match self.session.editor.document_mut(doc_save_event.doc_id) {
            None => {
                warn!(
                    "received document saved event for non-existent doc id: {}",
                    doc_save_event.doc_id
                );

                return;
            }
            Some(doc) => doc,
        };

        debug!(
            "document {:?} saved with revision {}",
            doc.path(),
            doc_save_event.revision
        );

        doc.set_last_saved_revision(doc_save_event.revision, doc_save_event.save_time);

        let lines = doc_save_event.text.len_lines();
        let size = doc_save_event.text.len_bytes();

        enum Size {
            Bytes(u16),
            HumanReadable(f32, &'static str),
        }

        impl std::fmt::Display for Size {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self {
                    Self::Bytes(bytes) => write!(f, "{bytes}B"),
                    Self::HumanReadable(size, suffix) => write!(f, "{size:.1}{suffix}"),
                }
            }
        }

        let size = if size < 1024 {
            Size::Bytes(size as u16)
        } else {
            const SUFFIX: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
            let mut size = size as f32;
            let mut i = 0;
            while i < SUFFIX.len() - 1 && size >= 1024.0 {
                size /= 1024.0;
                i += 1;
            }
            Size::HumanReadable(size, SUFFIX[i])
        };

        self.session
            .editor
            .set_doc_path(doc_save_event.doc_id, &doc_save_event.path);
        // TODO: fix being overwritten by lsp
        self.session.editor.set_status(format!(
            "'{}' written, {lines}L {size}",
            get_relative_path(&doc_save_event.path).to_string_lossy(),
        ));
    }

    #[inline(always)]
    pub async fn handle_editor_event(&mut self, event: EditorEvent) -> bool {
        log::debug!("received editor event: {:?}", event);

        match event {
            EditorEvent::DocumentSaved(event) => {
                self.handle_document_write(event);
                self.render().await;
            }
            EditorEvent::ConfigEvent(event) => {
                self.handle_config_events(event);
                self.render().await;
            }
            EditorEvent::LanguageServerMessage((id, call)) => {
                self.handle_language_server_message(call, id).await;
                // limit render calls for fast language server messages
                helix_event::request_redraw();
            }
            EditorEvent::DebuggerEvent((id, payload)) => {
                let needs_render = self
                    .session
                    .editor
                    .handle_debugger_message(id, payload)
                    .await;
                if needs_render {
                    self.render().await;
                }
            }
            EditorEvent::Redraw => {
                self.render().await;
            }
            EditorEvent::IdleTimer => {
                self.session.editor.clear_idle_timer();
                self.handle_idle_timeout().await;

                #[cfg(feature = "integration")]
                {
                    return true;
                }
            }
            EditorEvent::SignatureHelpTimeout => {
                self.session.editor.clear_signature_help_timer();
                // 只移除弹层不够：handler 仍是 Open，下一次 DocumentDidChange 的
                // ReTrigger 会立刻把它弹回来。Cancel 把状态置回 Closed，普通输入不再重弹；
                // 新的 trigger 字符 / 手动 :signature-help 仍能重新触发。
                let _ = self
                    .session
                    .editor
                    .handlers
                    .signature_hints
                    .try_send(helix_view::handlers::lsp::SignatureHelpEvent::Cancel);
                self.compositor
                    .remove(crate::ui::lsp::signature_help::SignatureHelp::ID);
                // 这个事件不是输入事件：不主动渲染的话，弹层已经从 compositor 摘掉，
                // 屏幕却会一直留到下一次按键/事件（看起来就是“timeout 没生效”）。
                self.render().await;
            }
        }

        false
    }

    pub async fn handle_terminal_events(&mut self, event: std::io::Result<TerminalEvent>) {
        #[cfg(not(windows))]
        use termina::escape::csi;

        let mut cx = crate::compositor::Context {
            editor: &mut self.session.editor,
            jobs: &mut self.jobs,
            scroll: None,
            // D-2 收尾:把宿主交给**每帧/每次输入**的 compositor::Context。
            // 这是宿主显式路径能否生效的关键一环 —— 没有它,`Context::js_*` 包装
            // 与 `flush_layout_change` 都会退回 legacy 隐式解析(泵入口等于没接)。
            js: self.session.js_host.as_deref_mut(),
        };
        // Handle key events
        let should_redraw = match event.unwrap() {
            #[cfg(not(windows))]
            termina::Event::WindowResized(termina::WindowSize { rows, cols, .. }) => {
                self.terminal
                    .resize(Rect::new(0, 0, cols, rows))
                    .expect("Unable to resize terminal");

                let area = self.terminal.size();

                self.compositor.resize(area);
                if let Some(st) = cx.session_state() {
                    helix_js::set_viewport_in(&st, area.width, area.height);
                }

                self.compositor
                    .handle_event(&Event::Resize(cols, rows), &mut cx)
            }
            #[cfg(not(windows))]
            // Ignore keyboard release events.
            termina::Event::Key(termina::event::KeyEvent {
                kind: termina::event::KeyEventKind::Release,
                ..
            }) => false,
            #[cfg(not(windows))]
            termina::Event::Csi(csi::Csi::Mode(csi::Mode::ReportTheme(mode))) => {
                let config = self.config.load();
                let mode = mode.into();
                let mode_changed = self.theme_mode.as_ref().is_none_or(|m| m != &mode);
                if mode_changed && config.theme.as_ref().is_some_and(|t| t.is_adaptive()) {
                    self.theme_mode = Some(mode);
                    Self::load_configured_theme(
                        &mut self.session.editor,
                        &config,
                        &mut self.terminal,
                        self.theme_mode,
                    );
                    true
                } else {
                    false
                }
            }
            #[cfg(windows)]
            TerminalEvent::Resize(width, height) => {
                self.terminal
                    .resize(Rect::new(0, 0, width, height))
                    .expect("Unable to resize terminal");

                let area = self.terminal.size();

                self.compositor.resize(area);
                if let Some(st) = cx.session_state() {
                    helix_js::set_viewport_in(&st, area.width, area.height);
                }

                self.compositor
                    .handle_event(&Event::Resize(width, height), &mut cx)
            }
            #[cfg(windows)]
            // Ignore keyboard release events.
            crossterm::event::Event::Key(crossterm::event::KeyEvent {
                kind: crossterm::event::KeyEventKind::Release,
                ..
            }) => false,
            #[cfg(not(windows))]
            event if event.is_escape() => false,
            event => self.compositor.handle_event(&event.into(), &mut cx),
        };

        if should_redraw && !self.session.editor.should_close() {
            self.render().await;
        }
    }

    pub async fn handle_language_server_message(
        &mut self,
        call: helix_lsp::Call,
        server_id: LanguageServerId,
    ) {
        use helix_lsp::{Call, MethodCall, Notification};

        macro_rules! language_server {
            () => {
                match self.session.editor.language_server_by_id(server_id) {
                    Some(language_server) => language_server,
                    None => {
                        warn!("can't find language server with id `{}`", server_id);
                        return;
                    }
                }
            };
        }

        match call {
            Call::Notification(helix_lsp::jsonrpc::Notification { method, params, .. }) => {
                let notification = match Notification::parse(&method, params) {
                    Ok(notification) => notification,
                    Err(helix_lsp::Error::Unhandled) => {
                        info!("Ignoring Unhandled notification from Language Server");
                        return;
                    }
                    Err(err) => {
                        error!(
                            "Ignoring unknown notification from Language Server: {}",
                            err
                        );
                        return;
                    }
                };

                match notification {
                    Notification::Initialized => {
                        let language_server = language_server!();

                        // Trigger a workspace/didChangeConfiguration notification after initialization.
                        // This might not be required by the spec but Neovim does this as well, so it's
                        // probably a good idea for compatibility.
                        if let Some(config) = language_server.config() {
                            language_server.did_change_configuration(config.clone());
                        }

                        helix_event::dispatch(helix_view::events::LanguageServerInitialized {
                            editor: &mut self.session.editor,
                            server_id,
                        });
                    }
                    Notification::PublishDiagnostics(params) => {
                        let uri = match helix_core::Uri::try_from(params.uri) {
                            Ok(uri) => uri,
                            Err(err) => {
                                log::error!("{err}");
                                return;
                            }
                        };
                        let language_server = language_server!();
                        if !language_server.is_initialized() {
                            log::error!("Discarding publishDiagnostic notification sent by an uninitialized server: {}", language_server.name());
                            return;
                        }
                        let provider = helix_core::diagnostic::DiagnosticProvider::Lsp {
                            server_id,
                            identifier: None,
                        };
                        self.session.editor.handle_lsp_diagnostics(
                            &provider,
                            uri,
                            params.version,
                            params.diagnostics,
                        );
                    }
                    Notification::ShowMessage(params) => {
                        self.handle_show_message(params.typ, params.message);
                    }
                    Notification::LogMessage(params) => {
                        log::info!("window/logMessage: {:?}", params);
                    }
                    Notification::ProgressMessage(params)
                        if !self
                            .compositor
                            .has_component(std::any::type_name::<ui::Prompt>()) =>
                    {
                        let editor_view = self
                            .compositor
                            .find::<ui::EditorView>()
                            .expect("expected at least one EditorView");
                        let lsp::ProgressParams {
                            token,
                            value: lsp::ProgressParamsValue::WorkDone(work),
                        } = params;
                        let (title, message, percentage) = match &work {
                            lsp::WorkDoneProgress::Begin(lsp::WorkDoneProgressBegin {
                                title,
                                message,
                                percentage,
                                ..
                            }) => (Some(title), message, percentage),
                            lsp::WorkDoneProgress::Report(lsp::WorkDoneProgressReport {
                                message,
                                percentage,
                                ..
                            }) => (None, message, percentage),
                            lsp::WorkDoneProgress::End(lsp::WorkDoneProgressEnd { message }) => {
                                if message.is_some() {
                                    (None, message, &None)
                                } else {
                                    self.lsp_progress.end_progress(server_id, &token);
                                    if !self.lsp_progress.is_progressing(server_id) {
                                        editor_view.spinners_mut().get_or_create(server_id).stop();
                                        handlers::diagnostics::request_all_document_diagnostics_for_language_server(
                                            &mut self.session.editor,
                                            server_id,
                                        );
                                    }
                                    self.session.editor.clear_status();

                                    // we want to render to clear any leftover spinners or messages
                                    return;
                                }
                            }
                        };

                        if self.session.editor.config().lsp.display_progress_messages {
                            let title =
                                title.or_else(|| self.lsp_progress.title(server_id, &token));
                            if title.is_some() || percentage.is_some() || message.is_some() {
                                use std::fmt::Write as _;
                                let mut status = format!("{}: ", language_server!().name());
                                if let Some(percentage) = percentage {
                                    write!(status, "{percentage:>2}% ").unwrap();
                                }
                                if let Some(title) = title {
                                    status.push_str(title);
                                }
                                if title.is_some() && message.is_some() {
                                    status.push_str(" ⋅ ");
                                }
                                if let Some(message) = message {
                                    status.push_str(message);
                                }
                                self.session.editor.set_status(status);
                            }
                        }

                        match work {
                            lsp::WorkDoneProgress::Begin(begin_status) => {
                                self.lsp_progress
                                    .begin(server_id, token.clone(), begin_status);
                            }
                            lsp::WorkDoneProgress::Report(report_status) => {
                                self.lsp_progress
                                    .update(server_id, token.clone(), report_status);
                            }
                            lsp::WorkDoneProgress::End(_) => {
                                self.lsp_progress.end_progress(server_id, &token);
                                if !self.lsp_progress.is_progressing(server_id) {
                                    editor_view.spinners_mut().get_or_create(server_id).stop();
                                    handlers::diagnostics::request_all_document_diagnostics_for_language_server(
                                        &mut self.session.editor,
                                        server_id,
                                    );
                                };
                            }
                        }
                    }
                    Notification::ProgressMessage(_params) => {
                        // do nothing
                    }
                    Notification::Exit => {
                        let status =
                            format!("Language server exited: {}", language_server!().name());
                        self.session.editor.set_status(status);

                        // LSPs may produce diagnostics for files that haven't been opened in helix,
                        // we need to clear those and remove the entries from the list if this leads to
                        // an empty diagnostic list for said files
                        for diags in self.session.editor.diagnostics.values_mut() {
                            diags.retain(|(_, provider)| {
                                provider.language_server_id() != Some(server_id)
                            });
                        }

                        self.session
                            .editor
                            .diagnostics
                            .retain(|_, diags| !diags.is_empty());

                        // Clear any diagnostics for documents with this server open.
                        for doc in self.session.editor.documents_mut() {
                            doc.clear_diagnostics_for_language_server(server_id);
                        }

                        helix_event::dispatch(helix_view::events::LanguageServerExited {
                            editor: &mut self.session.editor,
                            server_id,
                        });

                        // Remove the language server from the registry.
                        self.session.editor.language_servers.remove_by_id(server_id);
                    }
                }
            }
            Call::MethodCall(helix_lsp::jsonrpc::MethodCall {
                method, params, id, ..
            }) => {
                let reply = match MethodCall::parse(&method, params) {
                    Err(helix_lsp::Error::Unhandled) => {
                        error!(
                            "Language Server: Method {} not found in request {}",
                            method, id
                        );
                        Err(helix_lsp::jsonrpc::Error {
                            code: helix_lsp::jsonrpc::ErrorCode::MethodNotFound,
                            message: format!("Method not found: {}", method),
                            data: None,
                        })
                    }
                    Err(err) => {
                        log::error!(
                            "Language Server: Received malformed method call {} in request {}: {}",
                            method,
                            id,
                            err
                        );
                        Err(helix_lsp::jsonrpc::Error {
                            code: helix_lsp::jsonrpc::ErrorCode::ParseError,
                            message: format!("Malformed method call: {}", method),
                            data: None,
                        })
                    }
                    Ok(MethodCall::WorkDoneProgressCreate(params)) => {
                        self.lsp_progress.create(server_id, params.token);

                        let editor_view = self
                            .compositor
                            .find::<ui::EditorView>()
                            .expect("expected at least one EditorView");
                        let spinner = editor_view.spinners_mut().get_or_create(server_id);
                        if spinner.is_stopped() {
                            spinner.start();
                        }

                        Ok(serde_json::Value::Null)
                    }
                    Ok(MethodCall::ApplyWorkspaceEdit(params)) => {
                        let language_server = language_server!();
                        if language_server.is_initialized() {
                            let offset_encoding = language_server.offset_encoding();
                            let res = self
                                .session
                                .editor
                                .apply_workspace_edit(offset_encoding, &params.edit);

                            Ok(json!(lsp::ApplyWorkspaceEditResponse {
                                applied: res.is_ok(),
                                failure_reason: res.as_ref().err().map(|err| err.kind.to_string()),
                                failed_change: res
                                    .as_ref()
                                    .err()
                                    .map(|err| err.failed_change_idx as u32),
                            }))
                        } else {
                            Err(helix_lsp::jsonrpc::Error {
                                code: helix_lsp::jsonrpc::ErrorCode::InvalidRequest,
                                message: "Server must be initialized to request workspace edits"
                                    .to_string(),
                                data: None,
                            })
                        }
                    }
                    Ok(MethodCall::WorkspaceFolders) => {
                        Ok(json!(&*language_server!().workspace_folders().await))
                    }
                    Ok(MethodCall::WorkspaceConfiguration(params)) => {
                        let language_server = language_server!();
                        let result: Vec<_> = params
                            .items
                            .iter()
                            .map(|item| {
                                let mut config = language_server.config()?;
                                if let Some(section) = item.section.as_ref() {
                                    // for some reason some lsps send an empty string (observed in 'vscode-eslint-language-server')
                                    if !section.is_empty() {
                                        for part in section.split('.') {
                                            config = config.get(part)?;
                                        }
                                    }
                                }
                                Some(config)
                            })
                            .collect();
                        Ok(json!(result))
                    }
                    Ok(MethodCall::RegisterCapability(params)) => {
                        if let Some(client) =
                            self.session.editor.language_servers.get_by_id(server_id)
                        {
                            for reg in params.registrations {
                                match reg.method.as_str() {
                                    lsp::notification::DidChangeWatchedFiles::METHOD => {
                                        let Some(options) = reg.register_options else {
                                            continue;
                                        };
                                        let ops: lsp::DidChangeWatchedFilesRegistrationOptions =
                                            match serde_json::from_value(options) {
                                                Ok(ops) => ops,
                                                Err(err) => {
                                                    log::warn!("Failed to deserialize DidChangeWatchedFilesRegistrationOptions: {err}");
                                                    continue;
                                                }
                                            };
                                        self.session
                                            .editor
                                            .language_servers
                                            .file_event_handler
                                            .register(
                                                client.id(),
                                                Arc::downgrade(client),
                                                reg.id,
                                                ops,
                                            )
                                    }
                                    _ => {
                                        // Language Servers based on the `vscode-languageserver-node` library often send
                                        // client/registerCapability even though we do not enable dynamic registration
                                        // for most capabilities. We should send a MethodNotFound JSONRPC error in this
                                        // case but that rejects the registration promise in the server which causes an
                                        // exit. So we work around this by ignoring the request and sending back an OK
                                        // response.
                                        log::warn!("Ignoring a client/registerCapability request because dynamic capability registration is not enabled. Please report this upstream to the language server");
                                    }
                                }
                            }
                        }

                        Ok(serde_json::Value::Null)
                    }
                    Ok(MethodCall::UnregisterCapability(params)) => {
                        for unreg in params.unregisterations {
                            match unreg.method.as_str() {
                                lsp::notification::DidChangeWatchedFiles::METHOD => {
                                    self.session
                                        .editor
                                        .language_servers
                                        .file_event_handler
                                        .unregister(server_id, unreg.id);
                                }
                                _ => {
                                    log::warn!("Received unregistration request for unsupported method: {}", unreg.method);
                                }
                            }
                        }
                        Ok(serde_json::Value::Null)
                    }
                    Ok(MethodCall::ShowDocument(params)) => {
                        let language_server = language_server!();
                        let offset_encoding = language_server.offset_encoding();

                        let result = self.handle_show_document(params, offset_encoding);
                        Ok(json!(result))
                    }
                    Ok(MethodCall::WorkspaceDiagnosticRefresh) => {
                        let server_id = language_server!().id();
                        handlers::diagnostics::request_all_document_diagnostics_for_language_server(
                            &mut self.session.editor,
                            server_id,
                        );

                        Ok(serde_json::Value::Null)
                    }
                    Ok(MethodCall::ShowMessageRequest(params)) => {
                        if let Some(actions) = params.actions.filter(|a| !a.is_empty()) {
                            let id = id.clone();
                            let select = ui::Select::new(
                                params.message,
                                actions,
                                (),
                                move |editor, action, event| {
                                    let reply = match event {
                                        ui::PromptEvent::Update => return,
                                        ui::PromptEvent::Validate => Some(action.clone()),
                                        ui::PromptEvent::Abort => None,
                                    };
                                    if let Some(language_server) =
                                        editor.language_server_by_id(server_id)
                                    {
                                        if let Err(err) =
                                            language_server.reply(id.clone(), Ok(json!(reply)))
                                        {
                                            log::error!(
                                                "Failed to send reply to server '{}' request {id}: {err}",
                                                language_server.name()
                                            );
                                        }
                                    }
                                },
                            )
                            .with_measure_cache(ui::menu::measure_cache(&self.session.editor));
                            self.compositor
                                .replace_or_push("lsp-show-message-request", select);
                            // Avoid sending a reply. The `Select` callback above sends the reply.
                            return;
                        } else {
                            self.handle_show_message(params.typ, params.message);
                            Ok(serde_json::Value::Null)
                        }
                    }
                };

                let language_server = language_server!();
                if let Err(err) = language_server.reply(id.clone(), reply) {
                    log::error!(
                        "Failed to send reply to server '{}' request {id}: {err}",
                        language_server.name()
                    );
                }
            }
            Call::Invalid { id } => log::error!("LSP invalid method call id={:?}", id),
        }
    }

    fn handle_show_message(&mut self, message_type: lsp::MessageType, message: String) {
        if self.config.load().editor.lsp.display_messages {
            match message_type {
                lsp::MessageType::ERROR => self.session.editor.set_error(message),
                lsp::MessageType::WARNING => self.session.editor.set_warning(message),
                _ => self.session.editor.set_status(message),
            }
        }
    }

    fn handle_show_document(
        &mut self,
        params: lsp::ShowDocumentParams,
        offset_encoding: helix_lsp::OffsetEncoding,
    ) -> lsp::ShowDocumentResult {
        if let lsp::ShowDocumentParams {
            external: Some(true),
            uri,
            ..
        } = params
        {
            self.jobs.callback(crate::open_external_url_callback(uri));
            return lsp::ShowDocumentResult { success: true };
        };

        let lsp::ShowDocumentParams {
            uri,
            selection,
            take_focus,
            ..
        } = params;

        let uri = match helix_core::Uri::try_from(uri) {
            Ok(uri) => uri,
            Err(err) => {
                log::error!("{err}");
                return lsp::ShowDocumentResult { success: false };
            }
        };
        // If `Uri` gets another variant other than `Path` this may not be valid.
        let Some(path) = uri.as_path() else {
            log::error!("showDocument URI is not a local path: {uri}");
            return lsp::ShowDocumentResult { success: false };
        };

        // Determine the focus strategy based on the current UI state and LSP request:
        // 1. If there is no pop-up overlay, jump directly (Replace).
        // 2. If there is a pop-up overlay, unless the LSP forces take_focus, only load in the background (Load) to prevent interruption of input.
        // Note: We assume layer_count() == 1 means only the EditorView is present (no popups/overlays).
        let action = if self.compositor.layer_count() == 1 {
            helix_view::editor::Action::Replace
        } else {
            match take_focus {
                Some(true) => helix_view::editor::Action::Replace,
                _ => helix_view::editor::Action::Load,
            }
        };

        let doc_id = match self.session.editor.open(path, action) {
            Ok(id) => id,
            Err(err) => {
                log::error!("failed to open path: {:?}: {:?}", uri, err);
                return lsp::ShowDocumentResult { success: false };
            }
        };

        let doc = doc_mut!(self.session.editor, &doc_id);
        if let Some(range) = selection {
            // TODO: convert inside server
            if let Some(new_range) = lsp_range_to_range(doc.text(), range, offset_encoding) {
                let view = view_mut!(self.session.editor);

                // we flip the range so that the cursor sits on the start of the symbol
                // (for example start of the function).
                doc.set_selection(view.id, Selection::single(new_range.head, new_range.anchor));
                if action.align_view(view, doc.id()) {
                    align_view(doc, view, Align::Center);
                }
            } else {
                log::warn!("lsp position out of bounds - {:?}", range);
            };
        };
        lsp::ShowDocumentResult { success: true }
    }

    fn restore_term(&mut self) -> std::io::Result<()> {
        use helix_view::graphics::CursorKind;
        self.terminal
            .backend_mut()
            .show_cursor(CursorKind::Block)
            .ok();
        self.terminal.restore()
    }

    #[cfg(all(not(feature = "integration"), not(windows)))]
    pub fn event_stream(&self) -> impl Stream<Item = std::io::Result<TerminalEvent>> + Unpin {
        use termina::{escape::csi, Terminal as _};
        let reader = self.terminal.backend().terminal().event_reader();
        termina::EventStream::new(reader, |event| {
            // Accept either non-escape sequences or theme mode updates.
            !event.is_escape()
                || matches!(
                    event,
                    termina::Event::Csi(csi::Csi::Mode(csi::Mode::ReportTheme(_)))
                )
        })
    }

    #[cfg(all(not(feature = "integration"), windows))]
    pub fn event_stream(&self) -> impl Stream<Item = std::io::Result<TerminalEvent>> + Unpin {
        crossterm::event::EventStream::new()
    }

    #[cfg(feature = "integration")]
    pub fn event_stream(&self) -> impl Stream<Item = std::io::Result<TerminalEvent>> + Unpin {
        use std::{
            pin::Pin,
            task::{Context, Poll},
        };

        /// A dummy stream that never polls as ready.
        pub struct DummyEventStream;

        impl Stream for DummyEventStream {
            type Item = std::io::Result<TerminalEvent>;

            fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
                Poll::Pending
            }
        }

        DummyEventStream
    }

    pub async fn run<S>(&mut self, input_stream: &mut S) -> Result<i32, Error>
    where
        S: Stream<Item = std::io::Result<TerminalEvent>> + Unpin,
    {
        self.terminal.claim()?;

        self.event_loop(input_stream).await;

        let close_errs = self.close().await;

        self.restore_term()?;

        for err in close_errs {
            self.session.editor.exit_code = 1;
            eprintln!("Error: {}", err);
        }

        Ok(self.session.editor.exit_code)
    }

    pub async fn close(&mut self) -> Vec<anyhow::Error> {
        // [NOTE] we intentionally do not return early for errors because we
        //        want to try to run as much cleanup as we can, regardless of
        //        errors along the way
        let mut errs = Vec::new();

        if let Err(err) = self
            .jobs
            .finish(&mut self.session.editor, Some(&mut self.compositor))
            .await
        {
            log::error!("Error executing job: {}", err);
            errs.push(err);
        };

        if let Err(err) = self.session.editor.flush_writes().await {
            log::error!("Error writing: {}", err);
            errs.push(err);
        }

        self.session.editor.close_language_servers(None).await;

        errs
    }
}

impl ui::menu::Item for lsp::MessageActionItem {
    type Data = ();
    fn format(
        &mut self,
        _data: &Self::Data,
        _host_state: Option<&helix_js::host::HostState>,
    ) -> tui::widgets::Row<'static> {
        self.title.clone().into()
    }
}

/// JS LSP 请求种类（映射到 LanguageServerFeature + client 方法）
enum LspReqKind {
    Hover,
    Completion,
    GotoDefinition,
    DocumentSymbols,
}

/// LSP 请求 future 的类型别名(clippy type_complexity)
type LspFuture = Pin<Box<dyn Future<Output = Result<Option<serde_json::Value>, String>> + Send>>;

/// JS LSP 请求泵发：当前文档的 language server 发请求，结果经 LSP_RESULTS 通道回泵
/// （tokio 任务，主线程下一帧 drain_lsp_results 兑现 promise）。
/// 无 server / capabilities 不支持 → 同步 resolve null（promise 不悬空）。
fn handle_lsp_request(st: &helix_js::host::HostState, editor: &Editor, req: helix_js::LspRequest) {
    use helix_core::syntax::config::LanguageServerFeature;

    // 任意 LSP 请求（`helix.lsp.request`）：不走 capabilities/feature 白名单。
    if let helix_js::LspMethod::Custom { method, params } = &req.method {
        let (_, doc) = current_ref!(editor);
        let Some(client) = doc.first_language_server() else {
            let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
            return;
        };
        let method = method.clone();
        let params = params.clone();
        let future: LspFuture = Box::pin(async move {
            match client.raw_request(method, params).await {
                Ok(value) => Ok(Some(value)),
                Err(e) => Err(e.to_string()),
            }
        });
        let id = req.id;
        let tx = helix_js::lsp_result_tx_in(st);
        tokio::spawn(async move {
            let result = match future.await {
                Ok(Some(json)) => Ok(Some(json.to_string())),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            let _ = tx.send(helix_js::LspResult {
                id,
                result,
                apply: None,
            });
        });
        return;
    }

    let (feature, kind) = match req.method {
        helix_js::LspMethod::Hover => (LanguageServerFeature::Hover, LspReqKind::Hover),
        helix_js::LspMethod::Completion => {
            (LanguageServerFeature::Completion, LspReqKind::Completion)
        }
        helix_js::LspMethod::GotoDefinition => (
            LanguageServerFeature::GotoDefinition,
            LspReqKind::GotoDefinition,
        ),
        helix_js::LspMethod::DocumentSymbols => (
            LanguageServerFeature::DocumentSymbols,
            LspReqKind::DocumentSymbols,
        ),
        // 新 4 方法响应形状不同（编辑载荷/列表/无请求），各自独立处理
        helix_js::LspMethod::Format => return handle_lsp_format(st, editor, req),
        helix_js::LspMethod::Rename => return handle_lsp_rename(st, editor, req),
        helix_js::LspMethod::CodeActions => return handle_lsp_code_actions(st, editor, req),
        helix_js::LspMethod::ExecuteCodeAction => {
            return handle_lsp_execute_code_action(st, editor, req);
        }
        // Custom 已在上面单独处理
        helix_js::LspMethod::Custom { .. } => return,
    };

    let (view, doc) = current_ref!(editor);
    let Some(client) = doc.language_servers_with_feature(feature).next() else {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    };
    let offset_encoding = client.offset_encoding();
    let pos = match req.pos {
        // JS 传入的字符坐标（row, col）→ LSP 位置；越界 clamp 到文档末尾，防 ropey panic
        Some((row, col)) => {
            let text = doc.text();
            let line = (row as usize).min(text.len_lines().saturating_sub(1));
            let line_start = text.line_to_char(line);
            let line_end = text.line_to_char(line + 1); // line < len_lines → line+1 ≤ len_lines，合法
            let char_off = line_start + (col as usize).min(line_end.saturating_sub(line_start));
            helix_lsp::util::pos_to_lsp_pos(text, char_off, offset_encoding)
        }
        None => doc.position(view.id, offset_encoding),
    };
    let doc_id = doc.identifier();

    // client 方法返回 Option<impl Future>（capabilities 不支持 → None → resolve null）
    let future: Option<LspFuture> = match kind {
        LspReqKind::Hover => client
            .text_document_hover(doc_id.clone(), pos, None)
            .map(|f| Box::pin(lsp_json(f)) as _),
        LspReqKind::Completion => client
            .completion(
                doc_id.clone(),
                pos,
                None,
                lsp::CompletionContext {
                    trigger_kind: lsp::CompletionTriggerKind::INVOKED,
                    trigger_character: None,
                },
            )
            .map(|f| Box::pin(lsp_json(f)) as _),
        LspReqKind::GotoDefinition => client
            .goto_definition(doc_id.clone(), pos, None)
            .map(|f| Box::pin(lsp_json(f)) as _),
        LspReqKind::DocumentSymbols => client
            .document_symbols(doc_id)
            .map(|f| Box::pin(lsp_json(f)) as _),
    };
    let Some(future) = future else {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    };

    let is_goto = matches!(kind, LspReqKind::GotoDefinition);
    let id = req.id;
    let tx = helix_js::lsp_result_tx_in(st);
    tokio::spawn(async move {
        let result = match future.await {
            Ok(Some(mut json)) => {
                // goto_definition 响应注入 path 便利字段（Location/LocationLink）
                if is_goto {
                    helix_js::inject_location_paths(&mut json);
                }
                Ok(Some(json.to_string()))
            }
            Ok(None) => Ok(None),
            Err(e) => Err(e),
        };
        let _ = tx.send(helix_js::LspResult {
            id,
            result,
            apply: None,
        });
    });
}

/// TextEdit 列表 → Transaction：UTF-16 坐标换算、排序 + 重叠检查（重叠 → Err，不 panic）。
/// 纯函数可单测；与 helix-lsp generate_transaction_from_edits 同逻辑，但重叠编辑报错而非静默丢弃。
fn lsp_text_edits_to_transaction(
    text: &Rope,
    edits: &[lsp::TextEdit],
    offset_encoding: OffsetEncoding,
) -> anyhow::Result<Transaction> {
    let mut changes: Vec<Change> = edits
        .iter()
        .filter_map(|e| {
            lsp_range_to_range(text, e.range, offset_encoding)
                .map(|r| (r.from(), r.to(), Some(e.new_text.clone().into())))
        })
        .collect();
    // 部分 LSP 逆序发送（如 Omnisharp），先排序
    changes.sort_by_key(|c| c.0);
    for w in changes.windows(2) {
        if w[0].1 > w[1].0 {
            anyhow::bail!("overlapping LSP edits");
        }
    }
    Ok(Transaction::change(text, changes.into_iter()))
}

/// format：TextEdit 响应 → apply 载荷（doc_id + 序列化 edits）；主线程段 A 应用后 resolve 摘要。
fn handle_lsp_format(st: &helix_js::host::HostState, editor: &Editor, req: helix_js::LspRequest) {
    use helix_core::syntax::config::LanguageServerFeature;
    let (_, doc) = current_ref!(editor);
    let Some(client) = doc
        .language_servers_with_feature(LanguageServerFeature::Format)
        .next()
    else {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    };
    let Some(future) = client.text_document_formatting(
        doc.identifier(),
        lsp::FormattingOptions {
            tab_size: doc.tab_width() as u32,
            insert_spaces: matches!(doc.indent_style, helix_core::indent::IndentStyle::Spaces(_)),
            ..Default::default()
        },
        None,
    ) else {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    };
    let id = req.id;
    let doc_id = doc.id().as_u64();
    // 请求侧捕获 offset_encoding,随载荷带回——应用侧不再重查(避免 server 集变化导致错位换算)
    let offset_encoding = client.offset_encoding() as u8;
    let tx = helix_js::lsp_result_tx_in(st);
    tokio::spawn(async move {
        // result 传 Ok(None) 占位：应用成功时段 A 覆写为摘要 JSON；失败保留 null
        let payload = match future.await {
            Ok(Some(edits)) => Some(helix_js::LspApply::Format {
                doc_id,
                offset_encoding,
                edits: serde_json::to_value(&edits).unwrap_or(serde_json::Value::Null),
            }),
            _ => None,
        };
        let _ = tx.send(helix_js::LspResult {
            id,
            result: Ok(None),
            apply: payload,
        });
    });
}

/// rename：WorkspaceEdit 响应 → apply 载荷；newName 从 req.params 取（缺失 → null）。
fn handle_lsp_rename(st: &helix_js::host::HostState, editor: &Editor, req: helix_js::LspRequest) {
    use helix_core::syntax::config::LanguageServerFeature;
    let Some(new_name) = req
        .params
        .as_ref()
        .and_then(|p| p.as_str())
        .map(str::to_string)
    else {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    };
    let (view, doc) = current_ref!(editor);
    let Some(client) = doc
        .language_servers_with_feature(LanguageServerFeature::RenameSymbol)
        .next()
    else {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    };
    let offset_encoding = client.offset_encoding();
    let pos = match req.pos {
        // JS 传入的字符坐标（row, col）→ LSP 位置；越界 clamp 到文档末尾，防 ropey panic
        Some((row, col)) => {
            let text = doc.text();
            let line = (row as usize).min(text.len_lines().saturating_sub(1));
            let line_start = text.line_to_char(line);
            let line_end = text.line_to_char(line + 1); // line < len_lines → line+1 ≤ len_lines，合法
            let char_off = line_start + (col as usize).min(line_end.saturating_sub(line_start));
            helix_lsp::util::pos_to_lsp_pos(text, char_off, offset_encoding)
        }
        None => doc.position(view.id, offset_encoding),
    };
    let Some(future) = client.rename_symbol(doc.identifier(), pos, new_name) else {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    };
    let id = req.id;
    let tx = helix_js::lsp_result_tx_in(st);
    tokio::spawn(async move {
        let payload = match future.await {
            Ok(Some(edit)) => Some(helix_js::LspApply::WorkspaceEdit(
                serde_json::to_value(&edit).unwrap_or(serde_json::Value::Null),
            )),
            _ => None,
        };
        let _ = tx.send(helix_js::LspResult {
            id,
            result: Ok(None),
            apply: payload,
        });
    });
}

/// code_actions：复用菜单同源查询（全部 CodeAction server），过滤 disabled 后 resolve 数组（无 apply）。
fn handle_lsp_code_actions(
    st: &helix_js::host::HostState,
    editor: &Editor,
    req: helix_js::LspRequest,
) {
    let (view, doc) = current_ref!(editor);
    let range = match req.pos {
        Some((row, col)) => {
            let text = doc.text();
            let line = (row as usize).min(text.len_lines().saturating_sub(1));
            let line_start = text.line_to_char(line);
            let line_end = text.line_to_char(line + 1);
            Range::point(line_start + (col as usize).min(line_end.saturating_sub(line_start)))
        }
        None => doc.selection(view.id).primary(),
    };
    let futures = crate::commands::lsp::code_actions_for_range(
        doc,
        range,
        None,
        lsp::CodeActionTriggerKind::INVOKED,
    );
    if futures.is_empty() {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    }
    let id = req.id;
    let tx = helix_js::lsp_result_tx_in(st);
    tokio::spawn(async move {
        let mut actions: Vec<serde_json::Value> = Vec::new();
        for (future, ls_id) in futures {
            if let Ok(Some(list)) = future.await {
                // 过滤 disabled（与 code-action 菜单同规则）；注入 _serverId（execute 按它路由回对应 server）
                actions.extend(
                    list.into_iter()
                        .filter(|action| {
                            matches!(
                                action,
                                lsp::CodeActionOrCommand::Command(_)
                                    | lsp::CodeActionOrCommand::CodeAction(lsp::CodeAction {
                                        disabled: None,
                                        ..
                                    })
                            )
                        })
                        .map(|action| {
                            let mut v =
                                serde_json::to_value(&action).unwrap_or(serde_json::Value::Null);
                            v["_serverId"] = serde_json::json!(ls_id.as_u64());
                            v
                        }),
                );
            }
        }
        // 无可用 action（含全部请求失败）→ null
        let result = if actions.is_empty() {
            Ok(None)
        } else {
            serde_json::to_value(&actions)
                .map(|v| Ok(Some(v.to_string())))
                .unwrap_or(Ok(None))
        };
        let _ = tx.send(helix_js::LspResult {
            id,
            result,
            apply: None,
        });
    });
}

/// execute_code_action：无 server 请求——action JSON（插件从列表回传）直接走 apply 载荷，
/// 主线程段 A 解析 _serverId 路由对应 server 后应用。无 CodeAction server → 段 A 报错 resolve null。
fn handle_lsp_execute_code_action(
    st: &helix_js::host::HostState,
    _editor: &Editor,
    req: helix_js::LspRequest,
) {
    let Some(params) = req.params else {
        let _ = helix_js::resolve_lsp(st, req.id, Ok(None));
        return;
    };
    let tx = helix_js::lsp_result_tx_in(st);
    // result 占位：段 A 应用成功后覆写为摘要；失败 resolve null
    let _ = tx.send(helix_js::LspResult {
        id: req.id,
        result: Ok(None),
        apply: Some(helix_js::LspApply::ExecuteAction(params)),
    });
}

/// 主线程应用 LSP 编辑载荷；成功 → 摘要 JSON 字符串（resolve 用），失败 → Err（调用方 resolve null）。
fn apply_lsp_edits(editor: &mut Editor, apply: helix_js::LspApply) -> anyhow::Result<String> {
    use helix_core::syntax::config::LanguageServerFeature;
    match apply {
        helix_js::LspApply::Format {
            doc_id,
            offset_encoding,
            edits,
        } => {
            let Some(did) = editor
                .documents
                .keys()
                .find(|did| did.as_u64() == doc_id)
                .copied()
            else {
                anyhow::bail!("format: doc {doc_id} 已关闭或不存在");
            };
            let edits: Vec<lsp::TextEdit> = serde_json::from_value(edits)?;
            // 后台 doc 需同步视图（批次 2 教训，防 panic）；doc 不存在已在上方拦截
            let view_id = editor.get_synced_view_id(did);
            let doc = editor.documents.get_mut(&did).unwrap();
            // 请求侧捕获的编码,不回查(OffsetEncoding 判别值:0=Utf8,1=Utf32,2=Utf16)
            let offset_encoding = match offset_encoding {
                0 => helix_lsp::OffsetEncoding::Utf8,
                1 => helix_lsp::OffsetEncoding::Utf32,
                _ => helix_lsp::OffsetEncoding::Utf16,
            };
            let txn = lsp_text_edits_to_transaction(doc.text(), &edits, offset_encoding)?;
            doc.apply(&txn, view_id);
            let view = editor.views.get_mut(view_id);
            doc.append_changes_to_history(view);
            Ok(r#"{"applied":true}"#.to_string())
        }
        helix_js::LspApply::WorkspaceEdit(v) => {
            let edit: lsp::WorkspaceEdit = serde_json::from_value(v)?;
            let files = workspace_edit_file_count(&edit);
            // offset_encoding 与请求侧同源（当前 doc RenameSymbol server 第一个）
            let (_, doc) = current_ref!(editor);
            let offset_encoding = doc
                .language_servers_with_feature(LanguageServerFeature::RenameSymbol)
                .next()
                .map(|ls| ls.offset_encoding())
                .unwrap_or_default();
            editor
                .apply_workspace_edit(offset_encoding, &edit)
                .map_err(|e| anyhow::anyhow!("workspace edit: {}", e.kind))?;
            Ok(format!(r#"{{"applied":true,"files":{files}}}"#))
        }
        helix_js::LspApply::ExecuteAction(v) => {
            let mut v = v;
            // _serverId：code_actions 列表注入的内部字段（execute 按它路由对应 server）；
            // 手动构造的 action 无此字段 → 回退当前 buffer 第一个 CodeAction server（兼容单 server）
            // _serverId 经 JS 往返后是 f64(JS 数字无 u64);slotmap key 实际值域 < 2^53,f64 无损
            let server_id = v
                .get("_serverId")
                .and_then(|s| s.as_u64().or_else(|| s.as_f64().map(|f| f as u64)))
                .map(LanguageServerId::from_u64);
            if let Some(obj) = v.as_object_mut() {
                obj.remove("_serverId");
            }
            let action: lsp::CodeActionOrCommand = serde_json::from_value(v)?;
            let (_, doc) = current_ref!(editor);
            let server = match server_id.and_then(|id| editor.language_server_by_id(id)) {
                // 有 _serverId 且存在 → 用对应 server；缺失/查不到 → 回退第一个（兼容手动构造/已消失 server）
                Some(s) => Some(s),
                None => doc
                    .language_servers_with_feature(LanguageServerFeature::CodeAction)
                    .next(),
            };
            let Some(server) = server else {
                anyhow::bail!("execute code action: no code action server");
            };
            let server_id = server.id();
            helix_view::action::Action::lsp(server_id, action).execute(editor);
            Ok(r#"{"applied":true}"#.to_string())
        }
    }
}

/// WorkspaceEdit 涉及的文档/文件数（rename 摘要用）：document_changes 编辑数、operations 编辑数、
/// 或 changes map 的 uri 数；不含 resource 操作（create/delete/rename file 极少出现在 rename 响应）。
fn workspace_edit_file_count(edit: &lsp::WorkspaceEdit) -> usize {
    match &edit.document_changes {
        Some(lsp::DocumentChanges::Edits(edits)) => edits.len(),
        Some(lsp::DocumentChanges::Operations(ops)) => ops
            .iter()
            .filter(|op| matches!(op, lsp::DocumentChangeOperation::Edit(_)))
            .count(),
        None => edit.changes.as_ref().map_or(0, |c| c.len()),
    }
}

/// LSP client 响应 → serde_json::Value（透传原始 JSON 给 JS 侧）
async fn lsp_json<T>(
    f: impl Future<Output = Result<Option<T>, helix_lsp::Error>>,
) -> Result<Option<serde_json::Value>, String>
where
    T: serde::Serialize,
{
    match f.await {
        Ok(Some(v)) => serde_json::to_value(&v)
            .map(Some)
            .map_err(|e| e.to_string()),
        Ok(None) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TextEdit 列表 → Transaction：排序 + UTF-16 坐标换算，应用后文本正确
    #[test]
    fn lsp_text_edits_to_transaction_basic() {
        use helix_core::Rope;
        use helix_lsp::OffsetEncoding;
        let text = Rope::from("one\ntwo\nthree\n");
        let edits = vec![
            lsp::TextEdit {
                range: lsp::Range::new(lsp::Position::new(0, 0), lsp::Position::new(0, 3)),
                new_text: "ONE".into(),
            },
            lsp::TextEdit {
                range: lsp::Range::new(lsp::Position::new(2, 0), lsp::Position::new(2, 5)),
                new_text: "THREE".into(),
            },
        ];
        let txn = lsp_text_edits_to_transaction(&text, &edits, OffsetEncoding::Utf16).unwrap();
        let mut result = text.clone();
        txn.apply(&mut result);
        assert_eq!(result.to_string(), "ONE\ntwo\nTHREE\n");
    }

    /// 重叠编辑 → Err（不 panic；与 generate_transaction_from_edits 的丢弃策略不同）
    #[test]
    fn lsp_text_edits_reversed_overlap_bails() {
        use helix_core::Rope;
        use helix_lsp::OffsetEncoding;
        let text = Rope::from("abcdef");
        let edits = vec![
            lsp::TextEdit {
                range: lsp::Range::new(lsp::Position::new(0, 0), lsp::Position::new(0, 3)),
                new_text: "X".into(),
            },
            lsp::TextEdit {
                range: lsp::Range::new(lsp::Position::new(0, 2), lsp::Position::new(0, 4)),
                new_text: "Y".into(),
            },
        ];
        assert!(lsp_text_edits_to_transaction(&text, &edits, OffsetEncoding::Utf16).is_err());
    }

    /// workspace_edit_file_count 三分支计数(差一高发区)
    #[test]
    fn workspace_edit_file_count_branches() {
        use helix_lsp::lsp;
        // None(document_changes)→ changes map
        let edit = lsp::WorkspaceEdit {
            changes: Some(
                vec![
                    (lsp::Url::parse("file:///a.rs").unwrap(), vec![]),
                    (lsp::Url::parse("file:///b.rs").unwrap(), vec![]),
                ]
                .into_iter()
                .collect(),
            ),
            document_changes: None,
            change_annotations: None,
        };
        assert_eq!(workspace_edit_file_count(&edit), 2);
        // Edits 形态按条目数
        let edit2 = lsp::WorkspaceEdit {
            changes: None,
            document_changes: Some(lsp::DocumentChanges::Edits(vec![
                lsp::TextDocumentEdit {
                    text_document: lsp::OptionalVersionedTextDocumentIdentifier {
                        uri: lsp::Url::parse("file:///a.rs").unwrap(),
                        version: Some(1),
                    },
                    edits: vec![lsp::OneOf::Left(lsp::TextEdit {
                        range: lsp::Range::new(lsp::Position::new(0, 0), lsp::Position::new(0, 1)),
                        new_text: "x".into(),
                    })],
                },
                lsp::TextDocumentEdit {
                    text_document: lsp::OptionalVersionedTextDocumentIdentifier {
                        uri: lsp::Url::parse("file:///b.rs").unwrap(),
                        version: Some(1),
                    },
                    edits: vec![],
                },
            ])),
            change_annotations: None,
        };
        assert_eq!(workspace_edit_file_count(&edit2), 2);
        // Operations 按 Edit 操作数(资源操作不计)
        let edit3 = lsp::WorkspaceEdit {
            changes: None,
            document_changes: Some(lsp::DocumentChanges::Operations(vec![
                lsp::DocumentChangeOperation::Edit(lsp::TextDocumentEdit {
                    text_document: lsp::OptionalVersionedTextDocumentIdentifier {
                        uri: lsp::Url::parse("file:///c.rs").unwrap(),
                        version: Some(1),
                    },
                    edits: vec![lsp::OneOf::Left(lsp::TextEdit {
                        range: lsp::Range::new(lsp::Position::new(0, 0), lsp::Position::new(0, 1)),
                        new_text: "x".into(),
                    })],
                }),
            ])),
            change_annotations: None,
        };
        assert_eq!(workspace_edit_file_count(&edit3), 1);
    }

    /// 装饰二分 slice_range:排序数组上取 [start, end) 子区间(空/边界/跨区间);结果保持有序
    #[test]
    fn slice_range_subset_correctness() {
        use helix_view::view::slice_range;
        let items = [2usize, 5, 8, 13, 21];

        // 空数组快速返回
        let empty: [usize; 0] = [];
        assert!(slice_range(&empty, |x| *x, 0, 100).is_empty());

        // 全区间
        assert_eq!(slice_range(&items, |x| *x, 0, usize::MAX), &items[..]);

        // 内部命中(半开 [start, end),不含 end)
        assert_eq!(slice_range(&items, |x| *x, 5, 14), &[5, 8, 13]);
        assert_eq!(slice_range(&items, |x| *x, 2, 9), &[2, 5, 8]);

        // 跨区间:起止落在元素之间
        assert_eq!(slice_range(&items, |x| *x, 6, 22), &[8, 13, 21]);

        // 完全在区间外(前/后)
        assert!(slice_range(&items, |x| *x, 0, 1).is_empty());
        assert!(slice_range(&items, |x| *x, 30, 40).is_empty());

        // start == end(空区间)
        assert!(slice_range(&items, |x| *x, 5, 5).is_empty());

        // 有序断言:二分结果保持输入升序(渲染端分组合并依赖该不变量)
        let out = slice_range(&items, |x| *x, 0, usize::MAX);
        assert!(out.windows(2).all(|w| w[0] <= w[1]));
    }
}

/// 计算插件根(**有序**)。
///
/// **自带 runtime 在前、用户配置目录殿后** —— `helix_js::state::resolve_in` 是
/// "从后往前找第一个存在的",所以用户目录殿后 ⇒ **用户可覆盖内置插件**
/// (对齐 Neovim 的 runtimepath 语义)。这是"把功能做成随软件分发的内置插件"的前提。
///
/// 为什么抽成纯函数:调用点位于 `#[cfg(not(feature = "integration"))]` 块内
/// (集成测试**故意**不加载开发机的用户插件目录,否则注册的命令/事件跨测试残留),
/// 所以那处接线**集成测试够不到** —— 只能靠这里的单测保证。这曾是覆盖盲区。
// 只在"会调用它的那两种构建"里存在:生产(not integration)与单元测试。
// 否则 `cargo clippy --features integration`(开 feature 但不编测试)会把它判成
// dead_code,D6 就是这么红起来的(门禁当时不带 feature,所以没人发现)。
#[cfg(any(not(feature = "integration"), test))]
fn plugin_roots_for(
    runtime_dirs: &[std::path::PathBuf],
    config_dir: &std::path::Path,
) -> Vec<std::path::PathBuf> {
    let mut roots: Vec<std::path::PathBuf> =
        runtime_dirs.iter().map(|d| d.join("plugins")).collect();
    roots.push(config_dir.join("plugins"));
    roots
}

#[cfg(test)]
mod plugin_roots_tests {
    use super::plugin_roots_for;
    use std::path::{Path, PathBuf};

    /// 用户目录必须**殿后**:`resolve_in` 从后往前找 → 用户覆盖内置。
    #[test]
    fn bundled_first_and_user_last_so_user_overrides() {
        let rt = vec![PathBuf::from("/rt/a"), PathBuf::from("/rt/b")];
        let roots = plugin_roots_for(&rt, Path::new("/cfg"));
        assert_eq!(
            roots,
            vec![
                PathBuf::from("/rt/a/plugins"),
                PathBuf::from("/rt/b/plugins"),
                PathBuf::from("/cfg/plugins"),
            ],
            "自带 runtime 按序在前,用户目录殿后"
        );
        assert_eq!(
            roots.last().unwrap(),
            &PathBuf::from("/cfg/plugins"),
            "最后一个根必须是用户目录 —— 否则用户无法覆盖内置插件"
        );
        assert!(roots.len() >= 2, "至少要有 自带 + 用户 两个根");
    }

    /// 没有自带 runtime 时也不能退化成空(否则相对名全部解析失败)
    #[test]
    fn falls_back_to_user_dir_when_no_runtime() {
        assert_eq!(
            plugin_roots_for(&[], Path::new("/cfg")),
            vec![PathBuf::from("/cfg/plugins")]
        );
    }
}
