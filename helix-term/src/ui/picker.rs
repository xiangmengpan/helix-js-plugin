mod handlers;
mod query;

use crate::{
    alt,
    compositor::{self, Component, Compositor, Context, Event, EventResult},
    ctrl, key,
    ui::{
        self,
        document::{render_document, LinePos, TextRenderer},
        picker::query::PickerQuery,
        text_decorations::DecorationManager,
        EditorView,
    },
};
use futures_util::future::BoxFuture;
use helix_event::AsyncHook;
use helix_view::input::MouseEventKind;
use nucleo::pattern::{CaseMatching, Normalization};
use nucleo::{Config, Nucleo};
use thiserror::Error;
use tokio::sync::mpsc::Sender;
use tui::{
    buffer::Buffer as Surface,
    layout::Constraint,
    text::{Span, Spans},
    widgets::{Block, BorderType, Cell, Row, Table},
};

use tui::widgets::Widget;

use std::{
    borrow::Cow,
    cell::{Ref, RefCell, RefMut},
    collections::{HashMap, VecDeque},
    io::Read,
    path::Path,
    rc::Rc,
    sync::{
        atomic::{self, AtomicUsize},
        Arc,
    },
};

use crate::ui::{Prompt, PromptEvent};
use helix_core::{
    char_idx_at_visual_offset,
    fuzzy::MATCHER,
    movement::Direction,
    text_annotations::TextAnnotations,
    unicode::{segmentation::UnicodeSegmentation, width::UnicodeWidthStr},
    Position,
};
use helix_view::{
    editor::Action,
    graphics::{CursorKind, Margin, Modifier, Rect},
    theme::Style,
    view::ViewPosition,
    Document, DocumentId, Editor,
};

use self::handlers::{DynamicQueryChange, DynamicQueryHandler, PreviewHighlightHandler};

pub const ID: &str = "picker";

pub const MIN_AREA_WIDTH_FOR_PREVIEW: u16 = 72;
/// Biggest file size to preview in bytes
pub const MAX_FILE_SIZE_FOR_PREVIEW: u64 = 10 * 1024 * 1024;

#[derive(PartialEq, Eq, Hash)]
pub enum PathOrId<'a> {
    Id(DocumentId),
    Path(&'a Path),
}

impl<'a> From<&'a Path> for PathOrId<'a> {
    fn from(path: &'a Path) -> Self {
        Self::Path(path)
    }
}

impl From<DocumentId> for PathOrId<'_> {
    fn from(v: DocumentId) -> Self {
        Self::Id(v)
    }
}

/// 预览回调(D-2:契约里**多给一个宿主**)。
///
/// 契约形状是试出来的,记在这里免得下次再走一遍:
/// * 原来只给 `&'a Editor`(预览是核心功能,与 JS 无关);
/// * 为了 JS preview 钩子(`helix.define({ preview })`)能走**宿主显式**的泵入口,得把
///   宿主传进来。先试过 `&mut Context` —— 不行:`get_preview` 的返回值借编辑器
///   (`Preview::EditorDocument`),于是调用方拿着它就不能再用 `cx`(共享借用也冲突,
///   因为那份共享借用是从 `&mut cx` 派生出来的);
/// * 现在是**拆开的两个入参**:`&Editor` + `Option<&mut JsHost>`。调用方按字段借:
///   `cx.editor` 共享 + `cx.js` 独占 ✓。
///
/// `'a` 仍然**同时**管编辑器与行数据(与原契约一致):有的回调(dap 的 stack frame)
/// 返回的是**编辑器**里的路径,有的返回**行数据**里的路径;只有宿主那个引用是独立的
/// 生命周期 `'h`。
type FileCallback<T> = Box<
    dyn for<'a, 'h> Fn(
        &'a Editor,
        Option<&'h mut helix_js::host::JsHost>,
        &'a T,
    ) -> Option<FileLocation<'a>>,
>;

/// File path and range of lines (used to align and highlight lines)
pub type FileLocation<'a> = (PathOrId<'a>, Option<(usize, usize)>);

pub enum CachedPreview {
    Document(Box<Document>),
    Directory(Vec<(String, bool)>),
    Binary,
    LargeFile,
    NotFound,
}

// We don't store this enum in the cache so as to avoid lifetime constraints
// from borrowing a document already opened in the editor.
pub enum Preview<'picker, 'editor> {
    Cached(Ref<'picker, CachedPreview>),
    EditorDocument(&'editor Document),
}

impl Preview<'_, '_> {
    fn document(&self) -> Option<&Document> {
        match self {
            Preview::EditorDocument(doc) => Some(doc),
            Preview::Cached(preview) => match &**preview {
                CachedPreview::Document(doc) => Some(doc),
                _ => None,
            },
        }
    }

    fn dir_content(&self) -> Option<&Vec<(String, bool)>> {
        match self {
            Preview::Cached(preview) => match &**preview {
                CachedPreview::Directory(dir_content) => Some(dir_content),
                _ => None,
            },
            _ => None,
        }
    }

    /// Alternate text to show for the preview.
    fn placeholder(&self) -> &str {
        match self {
            Self::EditorDocument(_) => "<Invalid file location>",
            Self::Cached(preview) => match &**preview {
                CachedPreview::Document(_) => "<Invalid file location>",
                CachedPreview::Directory(_) => "<Invalid directory location>",
                CachedPreview::Binary => "<Binary file>",
                CachedPreview::LargeFile => "<File too large to preview>",
                CachedPreview::NotFound => "<File not found>",
            },
        }
    }
}

fn inject_nucleo_item<T, D>(
    injector: &nucleo::Injector<T>,
    columns: &[Column<T, D>],
    item: T,
    editor_data: &D,
) {
    injector.push(item, |item, dst| {
        for (column, text) in columns.iter().filter(|column| column.filter).zip(dst) {
            *text = column.format_text(item, editor_data).into()
        }
    });
}

pub struct Injector<T, D> {
    dst: nucleo::Injector<T>,
    columns: Arc<[Column<T, D>]>,
    editor_data: Arc<D>,
    version: usize,
    picker_version: Arc<AtomicUsize>,
    /// A marker that requests a redraw when the injector drops.
    /// This marker causes the "running" indicator to disappear when a background job
    /// providing items is finished and drops. This could be wrapped in an [Arc] to ensure
    /// that the redraw is only requested when all Injectors drop for a Picker (which removes
    /// the "running" indicator) but the redraw handle is debounced so this is unnecessary.
    _redraw: helix_event::RequestRedrawOnDrop,
}

impl<I, D> Clone for Injector<I, D> {
    fn clone(&self) -> Self {
        Injector {
            dst: self.dst.clone(),
            columns: self.columns.clone(),
            editor_data: self.editor_data.clone(),
            version: self.version,
            picker_version: self.picker_version.clone(),
            _redraw: helix_event::RequestRedrawOnDrop,
        }
    }
}

#[derive(Error, Debug)]
#[error("picker has been shut down")]
pub struct InjectorShutdown;

impl<T, D> Injector<T, D> {
    pub fn push(&self, item: T) -> Result<(), InjectorShutdown> {
        if self.version != self.picker_version.load(atomic::Ordering::Relaxed) {
            return Err(InjectorShutdown);
        }

        inject_nucleo_item(&self.dst, &self.columns, item, &self.editor_data);
        Ok(())
    }
}

// 列格式 fn 指针别名（crate 内共享:js_picker 的列格式同型）
pub(crate) type ColumnFormatFn<T, D> = for<'a> fn(&'a T, &'a D) -> Cell<'a>;

pub struct Column<T, D> {
    name: Arc<str>,
    format: ColumnFormatFn<T, D>,
    /// 过滤文本；`None` ⇒ 用 `format`（保持既有行为）。
    /// 用于“显示文件名优先、过滤仍按完整路径”。
    filter_text: Option<ColumnFormatFn<T, D>>,
    /// Whether the column should be passed to nucleo for matching and filtering.
    /// `DynamicPicker` uses this so that the dynamic column (for example regex in
    /// global search) is not used for filtering twice.
    filter: bool,
    hidden: bool,
}

impl<T, D> Column<T, D> {
    pub fn new(name: impl Into<Arc<str>>, format: ColumnFormatFn<T, D>) -> Self {
        Self {
            name: name.into(),
            format,
            filter_text: None,
            filter: true,
            hidden: false,
        }
    }

    /// 让 nucleo 用另一段文本匹配（显示与过滤分离）。
    pub fn with_filter_text(mut self, format: ColumnFormatFn<T, D>) -> Self {
        self.filter_text = Some(format);
        self
    }

    /// A column which does not display any contents
    pub fn hidden(name: impl Into<Arc<str>>) -> Self {
        let format = |_: &T, _: &D| unreachable!();

        Self {
            name: name.into(),
            format,
            filter_text: None,
            filter: false,
            hidden: true,
        }
    }

    pub fn without_filtering(mut self) -> Self {
        self.filter = false;
        self
    }

    // pub(crate)：js_picker 测试断言列内容用（crate 内共享）
    pub(crate) fn format<'a>(&self, item: &'a T, data: &'a D) -> Cell<'a> {
        (self.format)(item, data)
    }

    /// 该列是否参与过滤（js_picker 测试断言用）
    #[cfg(test)]
    pub(crate) fn filter_enabled(&self) -> bool {
        self.filter
    }

    fn format_text<'a>(&self, item: &'a T, data: &'a D) -> Cow<'a, str> {
        let text: String = (self.filter_text.unwrap_or(self.format))(item, data)
            .content
            .into();
        text.into()
    }
}

/// Returns a new list of options to replace the contents of the picker
/// when called with the current picker query,
type DynQueryCallback<T, D> =
    fn(&str, &mut Editor, Arc<D>, &Injector<T, D>) -> BoxFuture<'static, anyhow::Result<()>>;

/// 会话级 Picker 列宽派生缓存：挂在 `Editor` 扩展槽里；按 picker 实例 id 以
/// 有界 LRU（16 项）保存单调增长的表格列宽约束，组件只持 id，不保存布局结果。
#[derive(Default)]
pub(crate) struct PickerWidthCache {
    next_id: u64,
    entries: HashMap<u64, Vec<Constraint>>,
    order: VecDeque<u64>,
}

const MAX_CACHED_PICKERS: usize = 16;

impl PickerWidthCache {
    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.saturating_add(1).max(1);
        self.next_id
    }

    /// 刷新 id 的最近使用位置；新 id 入队并按上限淘汰最旧项。
    fn touch(&mut self, id: u64) {
        if let Some(pos) = self.order.iter().position(|&old| old == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id);
        while self.order.len() > MAX_CACHED_PICKERS {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }

    fn get_or_init(&mut self, id: u64, init: impl FnOnce() -> Vec<Constraint>) -> Vec<Constraint> {
        if let Some(widths) = self.entries.get(&id).cloned() {
            self.touch(id);
            return widths;
        }
        let widths = init();
        self.touch(id);
        self.entries.insert(id, widths.clone());
        widths
    }

    fn put(&mut self, id: u64, widths: Vec<Constraint>) {
        self.touch(id);
        self.entries.insert(id, widths);
    }
}

/// 会话级 Picker 预览派生缓存：挂在 `Editor` 扩展槽里；按 picker 实例 id 以
/// 有界 LRU（16 项）保存已解析的路径预览与二进制嗅探读缓冲，组件只持 id 与
/// 共享句柄，不保存预览内容或读缓冲。
#[derive(Clone, Default)]
pub(crate) struct PickerPreviewCache {
    inner: Rc<RefCell<PickerPreviewCacheInner>>,
}

#[derive(Default)]
struct PickerPreviewCacheInner {
    next_id: u64,
    entries: HashMap<u64, PreviewCacheState>,
    order: VecDeque<u64>,
}

struct PreviewCacheState {
    previews: HashMap<Arc<Path>, CachedPreview>,
    read_buffer: Vec<u8>,
}

impl Default for PreviewCacheState {
    fn default() -> Self {
        Self {
            previews: HashMap::new(),
            read_buffer: Vec::with_capacity(1024),
        }
    }
}

const MAX_CACHED_PREVIEW_PICKERS: usize = 16;

impl PickerPreviewCache {
    fn alloc_id(&self) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.next_id = inner.next_id.saturating_add(1).max(1);
        let id = inner.next_id;
        Self::touch_inner(&mut inner, id);
        id
    }

    fn touch(&self, id: u64) {
        let mut inner = self.inner.borrow_mut();
        Self::touch_inner(&mut inner, id);
    }

    /// 刷新 id 的最近使用位置；新 id 入队并按上限淘汰最旧项。
    fn touch_inner(inner: &mut PickerPreviewCacheInner, id: u64) {
        if let Some(pos) = inner.order.iter().position(|&old| old == id) {
            inner.order.remove(pos);
        }
        inner.order.push_back(id);
        while inner.order.len() > MAX_CACHED_PREVIEW_PICKERS {
            if let Some(old) = inner.order.pop_front() {
                inner.entries.remove(&old);
            }
        }
        inner.entries.entry(id).or_default();
    }

    fn remove(&self, id: u64) {
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.entries.remove(&id);
            if let Some(pos) = inner.order.iter().position(|&old| old == id) {
                inner.order.remove(pos);
            }
        }
    }
}

/// Resolve and cache the preview for a path that is not open in the editor.
fn load_cached_preview(
    path: &Arc<Path>,
    editor: &Editor,
    preview_highlight_handler: &Sender<Arc<Path>>,
    state: &mut PreviewCacheState,
) -> CachedPreview {
    std::fs::metadata(path)
        .and_then(|metadata| {
            if metadata.is_dir() {
                let files = super::directory_content(path, editor)?;
                let file_names: Vec<_> = files
                    .iter()
                    .filter_map(|(file_path, is_dir)| {
                        let name = file_path
                            .strip_prefix(path)
                            .map(|p| Some(p.as_os_str()))
                            .unwrap_or_else(|_| file_path.file_name())?
                            .to_string_lossy();
                        if *is_dir {
                            Some((format!("{}/", name), true))
                        } else {
                            Some((name.into_owned(), false))
                        }
                    })
                    .collect();
                Ok(CachedPreview::Directory(file_names))
            } else if metadata.is_file() {
                if metadata.len() > MAX_FILE_SIZE_FOR_PREVIEW {
                    return Ok(CachedPreview::LargeFile);
                }
                let is_binary = std::fs::File::open(path).and_then(|file| {
                    // Read up to 1kb to detect the content type
                    let n = file.take(1024).read_to_end(&mut state.read_buffer)?;
                    let is_binary = crate::is_binary(&state.read_buffer[..n]);
                    state.read_buffer.clear();
                    Ok(is_binary)
                })?;
                if is_binary {
                    return Ok(CachedPreview::Binary);
                }
                let mut doc = Document::open(
                    path,
                    None,
                    false,
                    editor.config.clone(),
                    editor.syn_loader.clone(),
                )
                .or(Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Cannot open document",
                )))?;
                let loader = editor.syn_loader.load();
                if let Some(language_config) = doc.detect_language_config(&loader) {
                    doc.language = Some(language_config);
                    // Asynchronously highlight the new document
                    helix_event::send_blocking(preview_highlight_handler, Arc::clone(path));
                }
                Ok(CachedPreview::Document(Box::new(doc)))
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Neither a dir, nor a file",
                ))
            }
        })
        .unwrap_or(CachedPreview::NotFound)
}

#[derive(Clone, Copy, Debug)]
struct ListWindow {
    rect: Rect,
    offset: u32,
}

pub struct Picker<T: 'static + Send + Sync, D: 'static> {
    columns: Arc<[Column<T, D>]>,
    primary_column: usize,
    editor_data: Arc<D>,
    version: Arc<AtomicUsize>,
    matcher: Nucleo<T>,

    cursor: u32,
    prompt: Prompt,
    query: PickerQuery,

    /// Whether to show the preview panel (default false; `C-t` toggles)
    show_preview: bool,
    /// 预览滚动偏移（行）：相对“居中到匹配行”的位移，0 = 跟随匹配。
    preview_scroll: isize,
    /// 最近一帧列表行的屏幕区域与起始条目（鼠标点击命中用）。
    list_window: Option<ListWindow>,
    /// picker 名称（`files` / `buffers` …）；JS 整块渲染器用它画标题
    title: Option<String>,
    /// 上一帧是否真的由整块 JS 渲染器画成功；失败回退 Rust 时不能隐藏终端光标。
    js_render_ok: std::cell::Cell<bool>,
    /// 会话级列宽缓存 id（见 `PickerWidthCache`）；组件不保存宽度约束本身。
    widths_cache_id: std::cell::Cell<u64>,

    callback_fn: PickerCallback<T>,
    delete_callback: Option<PickerCallback<T>>,
    default_action: Action,

    pub truncate_start: bool,
    /// **JS 渲染委托 id**(为"UI 归 JS"铺路 ✓);未设(默认)⇒ 原渲染路径一字不改 ✓
    /// 本片只加字段与构建器,**无任何读取者** ⇒ **零行为变化** ✓
    js_render_id: Option<u64>,
    /// S4:插件源名(有则核心不认识的键先问其 onKey);None 则完全不影响
    js_key_source: Option<String>,
    /// 会话级预览缓存句柄（`Editor` 扩展槽持有同一份；见 `PickerPreviewCache`）
    /// 与本 picker 条目 id（0 = 尚未绑定）；组件不保存缓存内容或读缓冲。
    preview_cache: PickerPreviewCache,
    preview_cache_id: std::cell::Cell<u64>,
    /// Given an item in the picker, return the file path and line number to display.
    file_fn: Option<FileCallback<T>>,
    /// An event handler for syntax highlighting the currently previewed file.
    preview_highlight_handler: Sender<Arc<Path>>,
    dynamic_query_handler: Option<Sender<DynamicQueryChange>>,
}

impl<T: 'static + Send + Sync, D: 'static + Send + Sync> Picker<T, D> {
    pub fn stream(
        columns: impl IntoIterator<Item = Column<T, D>>,
        editor_data: D,
    ) -> (Nucleo<T>, Injector<T, D>) {
        let columns: Arc<[_]> = columns.into_iter().collect();
        let matcher_columns = columns.iter().filter(|col| col.filter).count() as u32;
        assert!(matcher_columns > 0);
        let matcher = Nucleo::new(
            Config::DEFAULT,
            Arc::new(helix_event::request_redraw),
            None,
            matcher_columns,
        );
        let streamer = Injector {
            dst: matcher.injector(),
            columns,
            editor_data: Arc::new(editor_data),
            version: 0,
            picker_version: Arc::new(AtomicUsize::new(0)),
            _redraw: helix_event::RequestRedrawOnDrop,
        };
        (matcher, streamer)
    }

    pub fn new<C, O, F>(
        columns: C,
        primary_column: usize,
        options: O,
        editor_data: D,
        callback_fn: F,
    ) -> Self
    where
        C: IntoIterator<Item = Column<T, D>>,
        O: IntoIterator<Item = T>,
        F: Fn(&mut Context, &T, Action) + 'static,
    {
        let columns: Arc<[_]> = columns.into_iter().collect();
        let matcher_columns = columns
            .iter()
            .filter(|col: &&Column<T, D>| col.filter)
            .count() as u32;
        assert!(matcher_columns > 0);
        let matcher = Nucleo::new(
            Config::DEFAULT,
            Arc::new(helix_event::request_redraw),
            None,
            matcher_columns,
        );
        let injector = matcher.injector();
        for item in options {
            inject_nucleo_item(&injector, &columns, item, &editor_data);
        }
        Self::with(
            matcher,
            columns,
            primary_column,
            Arc::new(editor_data),
            Arc::new(AtomicUsize::new(0)),
            callback_fn,
        )
    }

    pub fn with_stream(
        matcher: Nucleo<T>,
        primary_column: usize,
        injector: Injector<T, D>,
        callback_fn: impl Fn(&mut Context, &T, Action) + 'static,
    ) -> Self {
        Self::with(
            matcher,
            injector.columns,
            primary_column,
            injector.editor_data,
            injector.picker_version,
            callback_fn,
        )
    }

    fn with(
        matcher: Nucleo<T>,
        columns: Arc<[Column<T, D>]>,
        default_column: usize,
        editor_data: Arc<D>,
        version: Arc<AtomicUsize>,
        callback_fn: impl Fn(&mut Context, &T, Action) + 'static,
    ) -> Self {
        assert!(!columns.is_empty());

        let prompt = Prompt::new(
            "".into(),
            None,
            ui::completers::none,
            |_editor: &mut Context, _pattern: &str, _event: PromptEvent| {},
        );

        let query = PickerQuery::new(columns.iter().map(|col| &col.name).cloned(), default_column);

        Self {
            js_render_id: None,
            js_key_source: None,
            columns,
            primary_column: default_column,
            matcher,
            editor_data,
            version,
            cursor: 0,
            prompt,
            query,
            truncate_start: true,
            show_preview: false,
            preview_scroll: 0,
            list_window: None,
            title: None,
            js_render_ok: std::cell::Cell::new(false),
            widths_cache_id: std::cell::Cell::new(0),
            callback_fn: Box::new(callback_fn),
            delete_callback: None,
            default_action: Action::Replace,
            preview_cache: PickerPreviewCache::default(),
            preview_cache_id: std::cell::Cell::new(0),
            file_fn: None,
            preview_highlight_handler: PreviewHighlightHandler::<T, D>::default().spawn(),
            dynamic_query_handler: None,
        }
    }

    pub fn injector(&self) -> Injector<T, D> {
        Injector {
            dst: self.matcher.injector(),
            columns: self.columns.clone(),
            editor_data: self.editor_data.clone(),
            version: self.version.load(atomic::Ordering::Relaxed),
            picker_version: self.version.clone(),
            _redraw: helix_event::RequestRedrawOnDrop,
        }
    }

    /// 标记"本 picker 的渲染可由 JS 代劳"(默认不设 ⇒ 原路径 ✓)
    pub fn with_js_render_id(mut self, id: u64) -> Self {
        self.js_render_id = Some(id);
        self
    }

    /// S4:绑定插件源名(照 with_js_render_id 同款)
    pub fn with_js_key_source(mut self, src: String) -> Self {
        self.js_key_source = Some(src);
        self
    }

    /// 供后续渲染分支使用(本片暂无读取者 ✓)
    pub fn js_render_id(&self) -> Option<u64> {
        self.js_render_id
    }

    /// 是否有**按实例/默认**注册的旧式列表渲染器（`set_component_render`）。
    /// 这类渲染器只接管列表内容，核心仍画 chrome；优先级高于全局整块渲染器。
    fn has_instance_js_renderer(&self, st: Option<&helix_js::host::HostState>) -> bool {
        let Some(st) = st else {
            return false;
        };
        match self.js_render_id {
            Some(id) => {
                helix_js::has_component_render_in(st, id)
                    || helix_js::has_component_render_in(st, 0)
            }
            None => helix_js::has_component_render_in(st, 0),
        }
    }

    /// 本帧是否走全局整块 JS picker 渲染器。
    fn use_full_picker_renderer(&self, st: Option<&helix_js::host::HostState>) -> bool {
        !self.has_instance_js_renderer(st)
            && st.is_some_and(helix_js::picker_render::has_picker_render_in)
    }

    pub fn truncate_start(mut self, truncate_start: bool) -> Self {
        self.truncate_start = truncate_start;
        self
    }

    /// 设置 picker 名称；JS 整块渲染器用 `picker · <title>` 作为标题。
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_preview(
        mut self,
        preview_fn: impl for<'a, 'h> Fn(
                &'a Editor,
                Option<&'h mut helix_js::host::JsHost>,
                &'a T,
            ) -> Option<FileLocation<'a>>
            + 'static,
    ) -> Self {
        self.file_fn = Some(Box::new(preview_fn));
        // assumption: if we have a preview we are matching paths... If this is ever
        // not true this could be a separate builder function
        self.matcher.update_config(Config::DEFAULT.match_paths());
        self
    }

    pub fn with_history_register(mut self, history_register: Option<char>) -> Self {
        self.prompt.with_history_register(history_register);
        self
    }

    pub fn with_initial_cursor(mut self, cursor: u32) -> Self {
        self.cursor = cursor;
        self
    }

    pub fn with_dynamic_query(
        mut self,
        callback: DynQueryCallback<T, D>,
        debounce_ms: Option<u64>,
    ) -> Self {
        let handler = DynamicQueryHandler::new(callback, debounce_ms).spawn();
        let event = DynamicQueryChange {
            query: self.primary_query(),
            // Treat the initial query as a paste.
            is_paste: true,
        };
        helix_event::send_blocking(&handler, event);
        self.dynamic_query_handler = Some(handler);
        self
    }

    pub fn with_delete_callback(
        mut self,
        callback: impl Fn(&mut Context, &T, Action) + 'static,
    ) -> Self {
        self.delete_callback = Some(Box::new(callback));
        self
    }

    pub fn with_default_action(mut self, action: Action) -> Self {
        self.default_action = action;
        self
    }

    /// Move the cursor by a number of lines, either down (`Forward`) or up (`Backward`)
    pub fn move_by(&mut self, amount: u32, direction: Direction) {
        self.preview_scroll = 0;
        let len = self.matcher.snapshot().matched_item_count();

        if len == 0 {
            // No results, can't move.
            return;
        }

        match direction {
            Direction::Forward => {
                self.cursor = self.cursor.saturating_add(amount) % len;
            }
            Direction::Backward => {
                self.cursor = self.cursor.saturating_add(len).saturating_sub(amount) % len;
            }
        }
    }

    /// Move the cursor down by exactly one page. After the last page comes the first page.
    pub fn page_up(&mut self, completion_height: u16) {
        self.move_by(completion_height as u32, Direction::Backward);
    }

    /// Move the cursor up by exactly one page. After the first page comes the last page.
    pub fn page_down(&mut self, completion_height: u16) {
        self.move_by(completion_height as u32, Direction::Forward);
    }

    /// Move the cursor to the first entry
    pub fn to_start(&mut self) {
        self.cursor = 0;
        self.preview_scroll = 0;
    }

    /// Move the cursor to the last entry
    pub fn to_end(&mut self) {
        self.cursor = self
            .matcher
            .snapshot()
            .matched_item_count()
            .saturating_sub(1);
        self.preview_scroll = 0;
    }

    pub fn selection(&self) -> Option<&T> {
        self.matcher
            .snapshot()
            .get_matched_item(self.cursor)
            .map(|item| item.data)
    }

    fn primary_query(&self) -> Arc<str> {
        self.query
            .get(&self.columns[self.primary_column].name)
            .cloned()
            .unwrap_or_else(|| "".into())
    }

    fn header_height(&self) -> u16 {
        if self.columns.len() > 1 {
            1
        } else {
            0
        }
    }

    /// 是否真的画预览面板：配置打开 + 有文件回调 + 基础浮层够宽。
    fn wants_preview(&self, area: Rect) -> bool {
        self.show_preview
            && self.file_fn.is_some()
            && Self::popup_area(area, false).width > MIN_AREA_WIDTH_FOR_PREVIEW
    }

    /// 预览时 90% × 90%，否则 80% × 70%；居中，极小终端 clamp 到可用区域。
    fn popup_area(area: Rect, preview: bool) -> Rect {
        let (width_pct, height_pct) = if preview {
            (90u32, 90u32)
        } else {
            (80u32, 70u32)
        };
        let width = ((area.width as u32 * width_pct / 100) as u16)
            .max(40)
            .min(area.width);
        let height = ((area.height as u32 * height_pct / 100) as u16)
            .max(10)
            .min(area.height);
        Rect {
            x: area.x + area.width.saturating_sub(width) / 2,
            y: area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        }
    }

    fn overlay_frame_for(&self, area: Rect) -> helix_view::scene::OverlayFrame {
        let popup = Self::popup_area(area, self.wants_preview(area));
        helix_view::scene::OverlayFrame {
            outer: popup,
            inner: popup,
        }
    }

    /// 左右分栏宽度：预览时 picker 占一半。
    fn picker_width(popup: Rect, preview: bool) -> u16 {
        if preview {
            popup.width / 2
        } else {
            popup.width
        }
    }

    /// 预览是否处于可滚动状态（C-t 打开且有文件预览回调）。
    fn preview_active(&self) -> bool {
        self.show_preview && self.file_fn.is_some()
    }

    fn completion_height_for(&self, area: Rect, st: Option<&helix_js::host::HostState>) -> u16 {
        let popup = Self::popup_area(area, self.wants_preview(area));
        if self.use_full_picker_renderer(st) {
            // border(2) + prompt(1) + separator(1) + footer(1)
            popup.height.saturating_sub(5)
        } else {
            // Rust fallback（含旧式列表渲染器）: border(2) + prompt(1) + separator(1) + header
            popup.height.saturating_sub(4 + self.header_height())
        }
    }

    fn preview_height_for(&self, area: Rect) -> u16 {
        let preview = self.wants_preview(area);
        let popup = Self::popup_area(area, preview);
        let picker_width = Self::picker_width(popup, preview);
        popup.clip_left(picker_width).height.saturating_sub(2)
    }

    fn preview_page(&self, area: Option<Rect>) -> isize {
        area.filter(|area| self.wants_preview(*area))
            .map(|area| self.preview_height_for(area).max(1) as isize)
            .unwrap_or(1)
    }

    fn scroll_preview(&mut self, lines: isize) {
        self.preview_scroll = self.preview_scroll.saturating_add(lines);
    }

    pub fn toggle_preview(&mut self) {
        self.show_preview = !self.show_preview;
        self.preview_scroll = 0;
    }

    fn prompt_handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        if let EventResult::Consumed(_) = self.prompt.handle_event(event, cx) {
            self.handle_prompt_change(matches!(event, Event::Paste(_)));
        }
        EventResult::Consumed(None)
    }

    fn handle_prompt_change(&mut self, is_paste: bool) {
        // TODO: better track how the pattern has changed
        let line = self.prompt.line();
        let old_query = self.query.parse(line);
        if self.query == old_query {
            return;
        }
        // If the query has meaningfully changed, reset the cursor to the top of the results.
        self.cursor = 0;
        self.preview_scroll = 0;
        // Have nucleo reparse each changed column.
        for (i, column) in self
            .columns
            .iter()
            .filter(|column| column.filter)
            .enumerate()
        {
            let pattern = self
                .query
                .get(&column.name)
                .map(|f| &**f)
                .unwrap_or_default();
            let old_pattern = old_query
                .get(&column.name)
                .map(|f| &**f)
                .unwrap_or_default();
            // Fastlane: most columns will remain unchanged after each edit.
            if pattern == old_pattern {
                continue;
            }
            let is_append = pattern.starts_with(old_pattern);
            self.matcher.pattern.reparse(
                i,
                pattern,
                CaseMatching::Smart,
                Normalization::Smart,
                is_append,
            );
        }
        // If this is a dynamic picker, notify the query hook that the primary
        // query might have been updated.
        if let Some(handler) = &self.dynamic_query_handler {
            let event = DynamicQueryChange {
                query: self.primary_query(),
                is_paste,
            };
            helix_event::send_blocking(handler, event);
        }
    }

    fn bind_preview_cache(&mut self, editor: &Editor) {
        if self.preview_cache_id.get() == 0 {
            self.preview_cache =
                editor.with_extension::<PickerPreviewCache, _>(|cache| cache.clone());
            self.preview_cache_id.set(self.preview_cache.alloc_id());
        }
    }

    fn preview_cache_document_mut(&self, path: &Path) -> Option<RefMut<'_, Document>> {
        let id = self.preview_cache_id.get();
        if id == 0 {
            return None;
        }
        let inner = self.preview_cache.inner.borrow_mut();
        let inner = RefMut::filter_map(inner, |inner| inner.entries.get_mut(&id)).ok()?;
        RefMut::filter_map(inner, |state| match state.previews.get_mut(path) {
            Some(CachedPreview::Document(doc)) => Some(doc.as_mut()),
            _ => None,
        })
        .ok()
    }

    /// Get (cached) preview for the currently selected item. If a document corresponding
    /// to the path is already open in the editor, it is used instead.
    fn get_preview<'picker, 'editor>(
        &'picker mut self,
        editor: &'editor Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<(Preview<'picker, 'editor>, Option<(usize, usize)>)> {
        self.bind_preview_cache(editor);
        let current = self.selection()?;
        let (path_or_id, range) = (self.file_fn.as_ref()?)(editor, js, current)?;

        match path_or_id {
            PathOrId::Path(path) => {
                if let Some(doc) = editor.document_by_path(path) {
                    return Some((Preview::EditorDocument(doc), range));
                }

                let id = self.preview_cache_id.get();
                self.preview_cache.touch(id);

                let cached_highlight = {
                    let inner = self.preview_cache.inner.borrow();
                    inner
                        .entries
                        .get(&id)
                        .expect("picker preview cache entry exists")
                        .previews
                        .get_key_value(path)
                        .map(|(cached_path, preview)| {
                            // NOTE: we use `HashMap::get_key_value` here instead of indexing so
                            // we can retrieve the `Arc<Path>` key. The `path` in scope here is a
                            // `&Path` and we can cheaply clone the key for the preview highlight
                            // handler.
                            let needs_highlight = matches!(
                                preview,
                                CachedPreview::Document(doc)
                                    if doc.syntax().is_none() && doc.language_config().is_some()
                            );
                            (needs_highlight, Arc::clone(cached_path))
                        })
                };
                if let Some((needs_highlight, cached_path)) = cached_highlight {
                    if needs_highlight {
                        helix_event::send_blocking(&self.preview_highlight_handler, cached_path);
                    }
                    let inner = self.preview_cache.inner.borrow();
                    return Some((
                        Preview::Cached(Ref::map(inner, |inner| {
                            inner
                                .entries
                                .get(&id)
                                .expect("picker preview cache entry exists")
                                .previews
                                .get(path)
                                .expect("cached picker preview exists")
                        })),
                        range,
                    ));
                }

                let path: Arc<Path> = path.into();
                {
                    let mut inner = self.preview_cache.inner.borrow_mut();
                    let state = inner
                        .entries
                        .get_mut(&id)
                        .expect("picker preview cache entry exists");
                    let preview =
                        load_cached_preview(&path, editor, &self.preview_highlight_handler, state);
                    state.previews.insert(path.clone(), preview);
                }
                let inner = self.preview_cache.inner.borrow();
                Some((
                    Preview::Cached(Ref::map(inner, |inner| {
                        inner
                            .entries
                            .get(&id)
                            .expect("picker preview cache entry exists")
                            .previews
                            .get(&*path)
                            .expect("cached picker preview exists")
                    })),
                    range,
                ))
            }
            PathOrId::Id(id) => {
                let doc = editor.documents.get(&id).unwrap();
                Some((Preview::EditorDocument(doc), range))
            }
        }
    }

    /// **状态快照**(把 picker 的内部状态变成可读字符串)✓
    ///
    /// 为什么先做它:目标是"核心引擎不变、只把绘 UI 交给 JS" ✓
    /// ⇒ 第一步必须先证明**状态可被读出**(query / 命中数 / 总数 / 选中下标)✓
    /// 本方法**不参与渲染**、不影响任何行为 ✓(只读 ✓),故为零风险的第一步 ✓
    ///
    /// 读法**照抄同文件 `render_picker`** ✓(`matcher.tick` → `snapshot()` →
    /// `matched_item_count()` / `item_count()` ✓),不猜 API ✓
    pub fn state_summary(&self) -> String {
        let snapshot = self.matcher.snapshot();
        format!(
            "query={:?} matched={} total={} cursor={}",
            self.prompt.line(),
            snapshot.matched_item_count(),
            snapshot.item_count(),
            self.cursor
        )
    }

    fn picker_widths(&self, editor: &helix_view::Editor) -> Vec<Constraint> {
        let columns = self.columns.clone();
        let mut id = self.widths_cache_id.get();
        let widths = editor.with_extension::<PickerWidthCache, _>(|cache| {
            if id == 0 {
                id = cache.alloc_id();
            }
            cache.get_or_init(id, || {
                columns
                    .iter()
                    .map(|column| Constraint::Length(column.name.chars().count() as u16))
                    .collect()
            })
        });
        self.widths_cache_id.set(id);
        widths
    }

    fn save_picker_widths(&self, editor: &helix_view::Editor, widths: &[Constraint]) {
        let id = self.widths_cache_id.get();
        if id != 0 {
            editor.with_extension::<PickerWidthCache, _>(|cache| cache.put(id, widths.to_vec()));
        }
    }

    fn render_picker(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        let host_state = cx.session_state();
        let status = self.matcher.tick(10);
        let snapshot = self.matcher.snapshot();
        if status.changed {
            self.cursor = self
                .cursor
                .min(snapshot.matched_item_count().saturating_sub(1))
        }

        // ★ 整块声明式 picker 模板：有则画完直接返回。
        // 没有/失败 ⇒ 继续走下面的 Rust 原生路径（fallback）。
        let use_template = !self.has_instance_js_renderer(host_state.as_deref())
            && (self.use_full_picker_renderer(host_state.as_deref())
                || crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
                    plugins.has_picker_render()
                }));
        let template_layout = if use_template {
            const JS_BLOCK: Block<'_> = Block::bordered();
            let js_inner = JS_BLOCK.inner(area);
            // border(2) + prompt(1) + separator(1) + footer(1)
            let js_rows = js_inner.height.saturating_sub(3) as u32;
            let offset = self.cursor - (self.cursor % std::cmp::max(1, js_rows));
            Some((js_inner, js_rows, offset))
        } else {
            None
        };
        let js_content = if let Some((_, js_rows, offset)) = template_layout {
            let end = offset
                .saturating_add(js_rows)
                .min(snapshot.matched_item_count());
            let mut rows: Vec<Vec<String>> = Vec::new();
            for item in snapshot.matched_items(offset..end) {
                let mut cells = Vec::new();
                for column in self.columns.iter().filter(|column| !column.hidden) {
                    let text: String = column.format(item.data, &self.editor_data).content.into();
                    cells.push(text);
                }
                rows.push(cells);
            }
            let prompt_cursor = self.prompt.line()[..self.prompt.position()].width() as u16;
            let state = helix_js::picker_render::PickerRenderState {
                title: self.title.clone().unwrap_or_default(),
                query: self.prompt.line().clone(),
                prompt_cursor,
                matched: snapshot.matched_item_count() as usize,
                total: snapshot.item_count() as usize,
                cursor: self.cursor as usize,
                offset: offset as usize,
                running: status.running || self.matcher.active_injectors() > 0,
                preview: self.file_fn.is_some(),
                rows,
            };
            crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
                plugins.picker_template(
                    host_state.as_deref(),
                    &state,
                    area.width,
                    area.height,
                )
            })
        } else {
            None
        };
        self.js_render_ok.set(js_content.is_some());

        if let Some(content) = js_content {
            self.list_window = template_layout.map(|(js_inner, js_rows, offset)| ListWindow {
                rect: Rect::new(js_inner.x, js_inner.y + 2, js_inner.width, js_rows as u16),
                offset,
            });
            let background = cx.editor.theme.get("ui.background");
            surface.clear_with(area, background);
            let lines = crate::ui::comp_layout::render(content, (area.width, area.height));
            let mut dr = crate::ui::comp_layout::DiffRenderer;
            dr.render(&lines, area, surface, &cx.editor.theme);
            return;
        }
        self.list_window = None;

        let text_style = cx.editor.theme.get("ui.text");
        let selected = cx.editor.theme.get("ui.text.focus");
        let highlight_style = cx.editor.theme.get("special").add_modifier(Modifier::BOLD);

        // -- Render the frame:
        // clear area
        let background = cx.editor.theme.get("ui.background");
        surface.clear_with(area, background);

        const BLOCK: Block<'_> = Block::bordered();

        // calculate the inner area inside the box
        let inner = BLOCK.inner(area);

        BLOCK.render(area, surface);

        // -- Render the input bar:

        let count = format!(
            "{}{}/{}",
            if status.running || self.matcher.active_injectors() > 0 {
                "(running) "
            } else {
                ""
            },
            snapshot.matched_item_count(),
            snapshot.item_count(),
        );

        let area = inner.clip_left(1).with_height(1);
        let line_area = area.clip_right(count.len() as u16 + 1);

        // render the prompt first since it will clear its background
        self.prompt.render(line_area, surface, cx);

        surface.set_stringn(
            (area.x + area.width).saturating_sub(count.len() as u16 + 1),
            area.y,
            &count,
            (count.len()).min(area.width as usize),
            text_style,
        );

        // -- Separator
        let sep_style = cx.editor.theme.get("ui.background.separator");
        let borders = BorderType::line_symbols(BorderType::Plain);
        for x in inner.left()..inner.right() {
            if let Some(cell) = surface.get_mut(x, inner.y + 1) {
                cell.set_symbol(borders.horizontal).set_style(sep_style);
            }
        }

        // -- Render the contents:
        // subtract area of prompt from top
        let inner = inner.clip_top(2);
        let header_height = self.header_height();
        let rows = inner.height.saturating_sub(header_height) as u32;
        let offset = self.cursor - (self.cursor % std::cmp::max(1, rows));
        self.list_window = Some(ListWindow {
            rect: Rect::new(inner.x, inner.y + header_height, inner.width, rows as u16),
            offset,
        });
        let cursor = self.cursor.saturating_sub(offset);
        let end = offset
            .saturating_add(rows)
            .min(snapshot.matched_item_count());
        let mut indices = Vec::new();
        let mut matcher = MATCHER.lock();
        matcher.config = Config::DEFAULT;
        if self.file_fn.is_some() {
            matcher.config.set_match_paths()
        }

        // ★ ④ 把状态喂给 JS:**仅当确有 JS 渲染器注册时** ✓
        //   实测教训:此前**无条件**每帧为可见窗口的每行调用 `column.format(...)` ✗
        //   —— 那是渲染原本不做的额外工作 ⇒ 用户实测"响应慢 10 多秒" ✓
        //   ⇒ 用与 tabbar 同一个**廉价探针**(`has_component_render(id)` ✓ —— 只查注册表、**不调 JS** ✓)先问一句 ✓
        // 有**实例**渲染器或**默认**渲染器(哨兵 0 ✓)其一存在 ⇒ 才构造载荷 ✓(否则零额外开销 ✓)
        // 状态摘要同时充当**输入签名**:`{pure:true}` 的渲染器按它命中缓存、跳过整次 JS 调用 ✓
        let mut js_state_sig: Option<String> = None;
        let js_wants_state = self.has_instance_js_renderer(host_state.as_deref());
        if js_wants_state {
            //   格式(简单、免转义):首行为摘要;其后每个可见项一行,单元格以 \t 分隔 ✓
            // 首行末尾附上**委托 id** ✓(JS 据此调用 set_component_render(id, fn) ✓
            // —— 否则 JS 无法知道该给哪个 id 注册 ✓)
            let mut s = match self.js_render_id {
                Some(id) => format!("{} js_id={id}", self.state_summary()),
                None => self.state_summary(),
            };
            for item in snapshot.matched_items(offset..end) {
                s.push('\n');
                let mut first = true;
                for column in self.columns.iter() {
                    if !first {
                        s.push('\t');
                    }
                    first = false;
                    // 照同文件 `format_text` 的写法:`.content.into()` → String ✓
                    // (编译器实测:`.content` 是 `Text<'_>`,不是 `&str` ✗)
                    let text: String = column.format(item.data, &self.editor_data).content.into();
                    s.push_str(&text);
                }
            }
            if let Some(st) = host_state.as_deref() {
                helix_js::set_picker_state_in(st, &s);
            }
            js_state_sig = Some(s);
        }

        // ★ ③(b) JS 渲染委托:有委托 ⇒ 用 JS 的行来画并返回;**无委托 ⇒ 以下一行不执行,原路径一字不改** ✓
        //   (js_render_id 仅在 js_picker 路径被设置 ⇒ 其余 19 个调用者完全不受影响 ✓)
        // 解析顺序:① 本实例 id 有注册 ⇒ 用它 ✓ ② 否则**默认渲染器**(哨兵 id = 0 ✓)⇒ 用它 ✓
        // ③ 都没有 ⇒ **原路径**(安全网 ✓ + 性能最优路径 ✓)
        // 为什么用哨兵 0:真实组件 id 从 1 起(见 js_picker 的原子计数器 ✓)⇒ 0 空闲 ⇒ **无需新增 API** ✓
        // 有签名 ⇒ 走"可缓存"入口(仅对该 id 声明过 `pure` 且签名命中时才真省掉 JS 调用);
        // 无签名(未构造状态 ⇒ 本来也没有渲染器)⇒ 传空串,等价于逐帧真渲染 ✓
        let sig = js_state_sig.as_deref().unwrap_or("");
        let js_content = match self.js_render_id {
            Some(js_id) => cx
                .js_render_component_cached(js_id, inner.width, inner.height, None, sig)
                .or_else(|_| {
                    cx.js_render_component_cached(0, inner.width, inner.height, None, sig)
                }),
            None => cx.js_render_component_cached(0, inner.width, inner.height, None, sig),
        };
        if let Ok(content) = js_content {
            let lines = crate::ui::comp_layout::layout(&content, (inner.width, inner.height));
            let mut dr = crate::ui::comp_layout::DiffRenderer; // 零字段单元结构体 ⇒ 零成本 ✓
            dr.render(&lines, inner, surface, &cx.editor.theme); // 全量渲染:清空区域 + 写全部行 ✓
            return;
        }
        // 拿不到内容(未注册/失败)⇒ **落回原路径** ✓(正常回退,不是错误 ✓)

        let mut widths = self.picker_widths(cx.editor);
        let options = snapshot.matched_items(offset..end).map(|item| {
            let mut widths = widths.iter_mut();
            let mut matcher_index = 0;

            Row::new(self.columns.iter().map(|column| {
                if column.hidden {
                    return Cell::default();
                }

                let Some(Constraint::Length(max_width)) = widths.next() else {
                    unreachable!();
                };
                let mut cell = column.format(item.data, &self.editor_data);
                let width = if column.filter {
                    snapshot.pattern().column_pattern(matcher_index).indices(
                        item.matcher_columns[matcher_index].slice(..),
                        &mut matcher,
                        &mut indices,
                    );
                    indices.sort_unstable();
                    indices.dedup();
                    let mut indices = indices.drain(..);
                    let mut next_highlight_idx = indices.next().unwrap_or(u32::MAX);
                    let mut span_list = Vec::new();
                    let mut current_span = String::new();
                    let mut current_style = Style::default();
                    let mut grapheme_idx = 0u32;
                    let mut width = 0;

                    let spans: &[Span] =
                        cell.content.lines.first().map_or(&[], |it| it.0.as_slice());
                    for span in spans {
                        // this looks like a bug on first glance, we are iterating
                        // graphemes but treating them as char indices. The reason that
                        // this is correct is that nucleo will only ever consider the first char
                        // of a grapheme (and discard the rest of the grapheme) so the indices
                        // returned by nucleo are essentially grapheme indecies
                        for grapheme in span.content.graphemes(true) {
                            let style = if grapheme_idx == next_highlight_idx {
                                next_highlight_idx = indices.next().unwrap_or(u32::MAX);
                                span.style.patch(highlight_style)
                            } else {
                                span.style
                            };
                            if style != current_style {
                                if !current_span.is_empty() {
                                    span_list.push(Span::styled(current_span, current_style))
                                }
                                current_span = String::new();
                                current_style = style;
                            }
                            current_span.push_str(grapheme);
                            grapheme_idx += 1;
                        }
                        width += span.width();
                    }

                    span_list.push(Span::styled(current_span, current_style));
                    cell = Cell::from(Spans::from(span_list));
                    matcher_index += 1;
                    width
                } else {
                    cell.content
                        .lines
                        .first()
                        .map(|line| line.width())
                        .unwrap_or_default()
                };

                if width as u16 > *max_width {
                    *max_width = width as u16;
                }

                cell
            }))
        });

        let mut table = Table::new(options)
            .style(text_style)
            .highlight_style(selected)
            .highlight_symbol(" > ")
            .column_spacing(1)
            .widths(&widths);
        self.save_picker_widths(cx.editor, &widths);

        // -- Header
        if self.columns.len() > 1 {
            let active_column = self.query.active_column(self.prompt.position());
            let header_style = cx.editor.theme.get("ui.picker.header");
            let header_column_style = cx.editor.theme.get("ui.picker.header.column");

            table = table.header(
                Row::new(self.columns.iter().map(|column| {
                    if column.hidden {
                        Cell::default()
                    } else {
                        let style =
                            if active_column.is_some_and(|name| Arc::ptr_eq(name, &column.name)) {
                                cx.editor.theme.get("ui.picker.header.column.active")
                            } else {
                                header_column_style
                            };

                        Cell::from(Span::styled(Cow::from(&*column.name), style))
                    }
                }))
                .style(header_style),
            );
        }

        use tui::widgets::TableState;

        table.render_table(
            inner,
            surface,
            &mut TableState {
                offset: 0,
                selected: Some(cursor as usize),
            },
            self.truncate_start,
        );
    }

    fn render_preview(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        // -- Render the frame:
        // clear area
        let background = cx.editor.theme.get("ui.background");
        let text = cx.editor.theme.get("ui.text");
        let directory = cx.editor.theme.get("ui.text.directory");
        surface.clear_with(area, background);

        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .title(" preview · C-e/C-y ");

        // calculate the inner area inside the box
        let inner = block.inner(area);
        // 1 column gap on either side
        let margin = Margin::horizontal(1);
        let inner = inner.inner(margin);
        block.render(area, surface);

        // `get_preview` 会可变借用 self（preview_cache），滚动量的回写要等借用结束。
        let preview_scroll = self.preview_scroll;
        let mut scroll_adjust = 0isize;

        // 字段级借用:`cx.editor` 共享、`cx.js` 独占(两者互不相干)
        if let Some((preview, range)) = self.get_preview(cx.editor, cx.js.as_deref_mut()) {
            let doc = match preview.document() {
                Some(doc)
                    if range.is_none_or(|(start, end)| {
                        start <= end && end <= doc.text().len_lines()
                    }) =>
                {
                    doc
                }
                _ => {
                    if let Some(dir_content) = preview.dir_content() {
                        for (i, (path, is_dir)) in
                            dir_content.iter().take(inner.height as usize).enumerate()
                        {
                            let style = if *is_dir { directory } else { text };
                            surface.set_stringn(
                                inner.x,
                                inner.y + i as u16,
                                path,
                                inner.width as usize,
                                style,
                            );
                        }
                        return;
                    }

                    let alt_text = preview.placeholder();
                    let x = inner.x + inner.width.saturating_sub(alt_text.len() as u16) / 2;
                    let y = inner.y + inner.height / 2;
                    surface.set_stringn(x, y, alt_text, inner.width as usize, text);
                    return;
                }
            };

            let mut offset = ViewPosition::default();
            if let Some((start_line, end_line)) = range {
                let height = end_line - start_line;
                let text = doc.text().slice(..);
                let start = text.line_to_char(start_line);
                let middle = text.line_to_char(start_line + height / 2);
                if height < inner.height as usize {
                    let text_fmt = doc.text_format(inner.width, None);
                    let annotations = TextAnnotations::default();
                    (offset.anchor, offset.vertical_offset) = char_idx_at_visual_offset(
                        text,
                        middle,
                        // align to middle
                        -(inner.height as isize / 2),
                        0,
                        &text_fmt,
                        &annotations,
                    );
                    if start < offset.anchor {
                        offset.anchor = start;
                        offset.vertical_offset = 0;
                    }
                } else {
                    offset.anchor = start;
                }
            }

            // 预览滚动：在“居中到匹配行”之后整体平移 preview_scroll 行。
            // 靠到文件头/尾时把溢出的量吸收回 preview_scroll，反向按键立即生效。
            if preview_scroll != 0 {
                let text = doc.text().slice(..);
                let anchor_char = offset.anchor.min(text.len_chars().saturating_sub(1));
                let anchor_line = text.char_to_line(anchor_char) as isize;
                let target = anchor_line + preview_scroll;
                let max_top = (text.len_lines() as isize - inner.height as isize).max(0);
                let clamped = target.clamp(0, max_top);
                // 布局期可能用一个巨大的临时视口预渲染（height > 文件行数）：
                // 那一帧的 max_top=0，不能把有效的滚动量“吸收”掉。
                if inner.height as usize <= text.len_lines() {
                    scroll_adjust = clamped - target;
                }
                offset.anchor = text.line_to_char(clamped as usize);
                offset.vertical_offset = 0;
            }

            let loader = cx.editor.syn_loader.load();
            let config = cx.editor.config();

            let syntax_highlighter =
                EditorView::doc_syntax_highlighter(doc, offset.anchor, area.height, &loader);
            let mut overlay_highlights = Vec::new();
            if doc
                .language_config()
                .and_then(|config| config.rainbow_brackets)
                .unwrap_or(config.rainbow_brackets)
            {
                if let Some(overlay) = EditorView::doc_rainbow_highlights(
                    doc,
                    offset.anchor,
                    area.height,
                    &cx.editor.theme,
                    &loader,
                ) {
                    overlay_highlights.push(overlay);
                }
            }

            EditorView::doc_diagnostics_highlights_into(
                doc,
                &cx.editor.theme,
                &mut overlay_highlights,
            );

            let mut decorations = DecorationManager::default();

            if let Some((start, end)) = range {
                let style = cx
                    .editor
                    .theme
                    .try_get("ui.highlight")
                    .unwrap_or_else(|| cx.editor.theme.get("ui.selection"));
                let draw_highlight = move |renderer: &mut TextRenderer, pos: LinePos| {
                    if (start..=end).contains(&pos.doc_line) {
                        let area = Rect::new(
                            renderer.viewport.x,
                            pos.visual_line,
                            renderer.viewport.width,
                            1,
                        );
                        renderer.set_style(area, style)
                    }
                };
                decorations.add_decoration(draw_highlight);
            }

            render_document(
                surface,
                inner,
                doc,
                offset,
                // TODO: compute text annotations asynchronously here (like inlay hints)
                &TextAnnotations::default(),
                syntax_highlighter,
                overlay_highlights,
                &cx.editor.theme,
                decorations,
            );
        }
        self.preview_scroll += scroll_adjust;
    }
}

impl<I: 'static + Send + Sync, D: 'static + Send + Sync> Picker<I, D> {
    fn handle_mouse_event(&mut self, mouse: &helix_view::input::MouseEvent) {
        match mouse.kind {
            MouseEventKind::Down(helix_view::input::MouseButton::Left) => {
                let Some(window) = self.list_window else {
                    return;
                };
                let rect = window.rect;
                let (x, y) = (mouse.column, mouse.row);
                if x < rect.x || x >= rect.right() || y < rect.y || y >= rect.bottom() {
                    return;
                }
                let index = window.offset.saturating_add((y - rect.y) as u32);
                let count = self.matcher.snapshot().matched_item_count();
                if index < count {
                    self.cursor = index;
                    self.preview_scroll = 0;
                }
            }
            MouseEventKind::ScrollDown if self.preview_active() => self.scroll_preview(3),
            MouseEventKind::ScrollUp if self.preview_active() => self.scroll_preview(-3),
            _ => {}
        }
    }

    fn close_picker(&mut self) -> EventResult {
        // if the picker is very large don't store it as last_picker to avoid
        // excessive memory consumption
        let callback: compositor::Callback = if self.matcher.snapshot().item_count() > 1_000_000 {
            Box::new(|compositor: &mut Compositor, _ctx| {
                // remove the layer
                compositor.pop();
            })
        } else {
            // stop streaming in new items in the background, really we should
            // be restarting the stream somehow once the picker gets
            // reopened instead (like for an FS crawl) that would also remove the
            // need for the special case above but that is pretty tricky
            self.version.fetch_add(1, atomic::Ordering::Relaxed);
            Box::new(|compositor: &mut Compositor, _ctx| {
                // remove the layer
                compositor.last_picker = compositor.pop();
            })
        };
        EventResult::Consumed(Some(callback))
    }

    fn handle_event_with_area(
        &mut self,
        event: &Event,
        area: Option<Rect>,
        ctx: &mut Context,
    ) -> EventResult {
        if let Some(result) = crate::compositor::dispatch_scene_focus_key(self, event, ctx) {
            return result;
        }
        let key_event = match event {
            Event::Key(event) => *event,
            Event::Paste(..) => return self.prompt_handle_event(event, ctx),
            Event::Resize(..) => return EventResult::Consumed(None),
            // Picker is a modal and should consume mouse events so clicks don't fall
            // through to the editor underneath. 滚轮在预览打开时滚动预览。
            Event::Mouse(mouse) => {
                self.handle_mouse_event(mouse);
                return EventResult::Consumed(None);
            }
            _ => return EventResult::Ignored(None),
        };

        match key_event {
            key!(Up) | ctrl!('p') => {
                self.move_by(1, Direction::Backward);
            }
            key!(Down) | ctrl!('n') => {
                self.move_by(1, Direction::Forward);
            }
            key!(PageDown) | ctrl!('d') => {
                let height = area.map_or(0, |area| {
                    let st = ctx.session_state();
                    self.completion_height_for(area, st.as_deref())
                });
                self.page_down(height);
            }
            key!(PageUp) | ctrl!('u') => {
                let height = area.map_or(0, |area| {
                    let st = ctx.session_state();
                    self.completion_height_for(area, st.as_deref())
                });
                self.page_up(height);
            }
            key!(Home) => {
                self.to_start();
            }
            key!(End) => {
                self.to_end();
            }
            ctrl!('c') => return self.close_picker(),
            key!(Delete) | ctrl!('x') if self.delete_callback.is_some() => {
                let action = self.default_action;
                if let Some(option) = self.selection() {
                    if let Some(callback) = self.delete_callback.as_ref() {
                        (callback)(ctx, option, action);
                    }
                }
                return self.close_picker();
            }
            alt!(Enter) => {
                if let Some(option) = self.selection() {
                    (self.callback_fn)(ctx, option, self.default_action);
                }
            }
            key!(Enter) => {
                // If the prompt has a history completion and is empty, use enter to accept
                // that completion
                if let Some(completion) = self
                    .prompt
                    .first_history_completion(ctx.editor)
                    .filter(|_| self.prompt.line().is_empty())
                {
                    // The percent character is used by the query language and needs to be
                    // escaped with a backslash.
                    let completion = if completion.contains('%') {
                        completion.replace('%', "\\%")
                    } else {
                        completion.into_owned()
                    };
                    self.prompt.set_line(completion, ctx.editor);

                    // Inserting from the history register is a paste.
                    self.handle_prompt_change(true);
                } else {
                    if let Some(option) = self.selection() {
                        (self.callback_fn)(ctx, option, self.default_action);
                    }
                    if let Some(history_register) = self.prompt.history_register() {
                        if let Err(err) = ctx
                            .editor
                            .registers
                            .push(history_register, self.primary_query().to_string())
                        {
                            ctx.editor.set_error(err.to_string());
                        }
                    }
                    return self.close_picker();
                }
            }
            ctrl!('s') => {
                if let Some(option) = self.selection() {
                    (self.callback_fn)(ctx, option, Action::HorizontalSplit);
                }
                return self.close_picker();
            }
            ctrl!('v') => {
                if let Some(option) = self.selection() {
                    (self.callback_fn)(ctx, option, Action::VerticalSplit);
                }
                return self.close_picker();
            }
            ctrl!('t') => {
                self.toggle_preview();
            }
            ctrl!('e') if self.preview_active() => {
                self.scroll_preview(1);
            }
            ctrl!('y') if self.preview_active() => {
                self.scroll_preview(-1);
            }
            ctrl!('f') if self.preview_active() => {
                let page = self.preview_page(area);
                self.scroll_preview(page);
            }
            ctrl!('b') if self.preview_active() => {
                let page = self.preview_page(area);
                self.scroll_preview(-page);
            }
            _ => {
                // S4:核心**不认识的**键 => 先问插件 onKey;插件不认则照旧进查询框
                // D3 打字安全阀:纯字符输入(无 Ctrl/Alt 的 Char)**永不**交给插件
                //   => 契约上杜绝"插件吞掉打字";且 Esc/Enter/Tab/翻页走不到这里 => 不变量留核心
                if let Some(src) = self.js_key_source.as_deref() {
                    if let Event::Key(ke) = event {
                        use helix_view::input::{KeyCode, KeyModifiers};
                        let plain = matches!(ke.code, KeyCode::Char(_))
                            && !ke
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
                        if !plain {
                            let key = match ke.code {
                                KeyCode::Char(c) => c.to_string(),
                                other => format!("{other:?}"),
                            };
                            let m = ke.modifiers;
                            // 参数先落局部:两条路(泵入口 / legacy)共用同一份实参,避免抄两遍抄错
                            let (ctrl, alt, shift) = (
                                m.contains(KeyModifiers::CONTROL),
                                m.contains(KeyModifiers::ALT),
                                m.contains(KeyModifiers::SHIFT),
                            );
                            let (query, selected) = (self.prompt.line(), self.cursor as i64);
                            // D-2:onKey 钩子执行 JS ⇒ 有宿主走泵入口(handle_event 手里有 cx)
                            let handled = match ctx.session_state() {
                                Some(st) => helix_js::picker::picker_key_hook_in(
                                    &st, src, &key, ctrl, alt, shift, query, selected,
                                ),
                                None => false,
                            };
                            if handled {
                                return EventResult::Consumed(None);
                            }
                        }
                    }
                }
                self.prompt_handle_event(event, ctx);
            }
        }

        EventResult::Consumed(None)
    }
}

impl<I: 'static + Send + Sync, D: 'static + Send + Sync> Component for Picker<I, D> {
    fn handle_esc(
        &mut self,
        key: &helix_view::input::KeyEvent,
        _cx: &mut Context,
    ) -> Option<EventResult> {
        if key.modifiers != helix_view::input::KeyModifiers::NONE {
            return None;
        }
        Some(self.close_picker())
    }

    fn handle_tab(
        &mut self,
        key: &helix_view::input::KeyEvent,
        _cx: &mut Context,
    ) -> Option<EventResult> {
        let direction = match key.modifiers {
            helix_view::input::KeyModifiers::NONE => Direction::Forward,
            helix_view::input::KeyModifiers::SHIFT => Direction::Backward,
            _ => return None,
        };
        self.move_by(1, direction);
        Some(EventResult::Consumed(None))
    }

    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        helix_view::scene::EscBehavior::Close
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        helix_view::scene::TabBehavior::Consume
    }

    fn is_bottom_ui(&self) -> bool {
        true
    }

    fn render_overlay(
        &mut self,
        area: Rect,
        surface: &mut Surface,
        cx: &mut Context,
    ) -> Option<helix_view::scene::OverlayFrame> {
        let frame = self.overlay_frame_for(area);
        self.render(area, surface, cx);
        Some(frame)
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        // +---------+ +---------+
        // |prompt   | |preview  |
        // +---------+ |         |
        // |picker   | |         |
        // |         | |         |
        // +---------+ +---------+

        let preview = self.wants_preview(area);
        let popup = Self::popup_area(area, preview);
        let render_preview = preview;

        let picker_width = Self::picker_width(popup, preview);

        let picker_area = popup.with_width(picker_width);
        self.render_picker(picker_area, surface, cx);

        if render_preview {
            let preview_area = popup.clip_left(picker_width);
            self.render_preview(preview_area, surface, cx);
        }
    }

    fn handle_event(&mut self, event: &Event, ctx: &mut Context) -> EventResult {
        self.handle_event_with_area(event, None, ctx)
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, ctx: &mut Context) -> EventResult {
        self.handle_event_with_area(event, Some(area), ctx)
    }

    fn cursor(&self, area: Rect, editor: &Editor) -> (Option<Position>, CursorKind) {
        // 整块 JS 渲染器自己画 `▏`；只有它**真的画成功**时才隐藏终端光标。
        // 渲染器抛错回退 Rust 时仍要显示 prompt 光标，否则输入框没有光标。
        if self.js_render_ok.get() {
            return (None, CursorKind::Hidden);
        }

        let preview = self.wants_preview(area);
        let popup = Self::popup_area(area, preview);
        let picker_width = Self::picker_width(popup, preview);
        let picker_area = popup.with_width(picker_width);

        let block = Block::bordered();
        let inner = block.inner(picker_area);

        // prompt area
        let area = inner.clip_left(1).with_height(1);

        self.prompt.cursor(area, editor)
    }

    fn required_size(&mut self, (width, height): (u16, u16)) -> Option<(u16, u16)> {
        Some((width, height))
    }

    fn id(&self) -> Option<&'static str> {
        Some(ID)
    }
}
impl<T: 'static + Send + Sync, D> Drop for Picker<T, D> {
    fn drop(&mut self) {
        // ensure we cancel any ongoing background threads streaming into the picker
        self.version.fetch_add(1, atomic::Ordering::Relaxed);
        let id = self.preview_cache_id.get();
        if id != 0 {
            self.preview_cache.remove(id);
        }
    }
}

type PickerCallback<T> = Box<dyn Fn(&mut Context, &T, Action)>;

#[cfg(test)]
mod tests {
    use super::*;

    fn display_only<'a>(item: &&'a str, _: &'a ()) -> Cell<'a> {
        Cell::from(*item)
    }

    fn filter_text<'a>(item: &&'a str, _: &'a ()) -> Cell<'a> {
        Cell::from(format!("full:{item}"))
    }

    #[test]
    fn column_filter_text_is_separate_from_display() {
        let column = Column::<&str, ()>::new("path", display_only).with_filter_text(filter_text);
        let item = "short";
        let text: String = column.format(&item, &()).content.into();
        assert_eq!(text, "short");
        assert_eq!(column.format_text(&item, &()), "full:short");
    }

    #[test]
    fn popup_area_is_centered_and_clamped() {
        let area = Rect::new(0, 0, 100, 32);
        let popup = Picker::<(), ()>::popup_area(area, false);
        assert_eq!((popup.width, popup.height), (80, 22));
        assert_eq!((popup.x, popup.y), (10, 5));

        let tiny = Rect::new(0, 0, 30, 8);
        let popup = Picker::<(), ()>::popup_area(tiny, false);
        assert_eq!((popup.width, popup.height), (30, 8));
        assert_eq!((popup.x, popup.y), (0, 0));
    }

    #[test]
    fn popup_area_grows_and_splits_for_preview() {
        let area = Rect::new(0, 0, 100, 32);
        let popup = Picker::<(), ()>::popup_area(area, true);
        assert_eq!((popup.width, popup.height), (90, 28));
        assert_eq!((popup.x, popup.y), (5, 2));

        assert_eq!(Picker::<(), ()>::picker_width(popup, true), 45);
        assert_eq!(Picker::<(), ()>::picker_width(popup, false), 90);
    }

    #[test]
    fn width_cache_refreshes_recency_on_hit_and_put() {
        let mut cache = PickerWidthCache::default();
        let first = cache.alloc_id();
        let _ = cache.get_or_init(first, || vec![Constraint::Length(1)]);
        let others: Vec<u64> = (0..MAX_CACHED_PICKERS - 1)
            .map(|_| {
                let id = cache.alloc_id();
                let _ = cache.get_or_init(id, || vec![Constraint::Length(1)]);
                id
            })
            .collect();
        assert_eq!(cache.order.front(), Some(&first));

        // put 刷新当前最旧（others[0]）→ 顺序最旧变 others[1]；命中 first 再刷新，
        // 新增项淘汰 others[1]，证明 put 与命中都各自刷新了最近使用顺序。
        cache.put(others[0], vec![Constraint::Length(9)]);
        let _ = cache.get_or_init(first, || vec![Constraint::Length(9)]);
        let newest = cache.alloc_id();
        let _ = cache.get_or_init(newest, || vec![Constraint::Length(2)]);
        assert_eq!(cache.entries.len(), MAX_CACHED_PICKERS);
        assert!(cache.entries.contains_key(&first));
        assert!(cache.entries.contains_key(&others[0]));
        assert!(!cache.entries.contains_key(&others[1]));
        assert!(cache.entries.contains_key(&newest));
    }

    #[test]
    fn width_cache_reuses_grows_and_evicts_entries() {
        let mut cache = PickerWidthCache::default();
        let id = cache.alloc_id();
        assert_eq!(
            cache.get_or_init(id, || vec![Constraint::Length(3)]),
            vec![Constraint::Length(3)]
        );
        assert_eq!(
            cache.get_or_init(id, || vec![Constraint::Length(9)]),
            vec![Constraint::Length(3)]
        );
        cache.put(id, vec![Constraint::Length(7)]);
        assert_eq!(
            cache.get_or_init(id, || vec![Constraint::Length(9)]),
            vec![Constraint::Length(7)]
        );

        let others: Vec<u64> = (0..MAX_CACHED_PICKERS)
            .map(|_| {
                let other = cache.alloc_id();
                let _ = cache.get_or_init(other, || vec![Constraint::Length(1)]);
                other
            })
            .collect();
        assert!(!cache.entries.contains_key(&id));
        assert!(cache.entries.contains_key(others.last().unwrap()));
    }

    #[test]
    fn preview_cache_evicts_lru_entries_and_clears_on_remove() {
        let cache = PickerPreviewCache::default();
        let first = cache.alloc_id();
        cache.touch(first);
        let first_path: Arc<Path> = Path::new("/first").into();
        {
            let mut inner = cache.inner.borrow_mut();
            let state = inner.entries.get_mut(&first).unwrap();
            state
                .previews
                .insert(Arc::clone(&first_path), CachedPreview::NotFound);
            state.read_buffer.extend_from_slice(b"bin");
        }

        let others: Vec<u64> = (0..MAX_CACHED_PREVIEW_PICKERS - 1)
            .map(|_| cache.alloc_id())
            .collect();
        // touch 刷新最近使用；新 id 淘汰最旧 others[0]，保留 first 及其预览缓存。
        cache.touch(first);
        let newest = cache.alloc_id();
        let inner = cache.inner.borrow();
        assert_eq!(inner.entries.len(), MAX_CACHED_PREVIEW_PICKERS);
        assert!(inner.entries.contains_key(&first));
        assert!(!inner.entries.contains_key(&others[0]));
        assert!(inner.entries.contains_key(&newest));
        assert!(inner.entries[&first].previews.contains_key(&*first_path));
        drop(inner);

        // remove 清空条目；新分配的 id 从空缓存与 1KB 读缓冲开始。
        cache.remove(first);
        assert!(!cache.inner.borrow().entries.contains_key(&first));
        let fresh = cache.alloc_id();
        let inner = cache.inner.borrow();
        let state = &inner.entries[&fresh];
        assert!(state.previews.is_empty());
        assert_eq!(state.read_buffer.len(), 0);
        assert!(state.read_buffer.capacity() >= 1024);
    }

    #[test]
    fn picker_drop_releases_session_preview_cache_entry() {
        let cache = PickerPreviewCache::default();
        let mut picker = Picker::<(), ()>::new(
            [Column::new("name", |_: &(), _: &()| Cell::from("x"))],
            0,
            [],
            (),
            |_, _, _| {},
        );
        picker.preview_cache = cache.clone();
        let id = picker.preview_cache.alloc_id();
        picker.preview_cache_id.set(id);
        assert!(cache.inner.borrow().entries.contains_key(&id));
        drop(picker);
        assert!(!cache.inner.borrow().entries.contains_key(&id));
    }

    #[test]
    fn page_heights_derive_from_render_area() {
        let picker = Picker::<(), ()>::new(
            [Column::new("name", |_: &(), _: &()| Cell::from("x"))],
            0,
            [],
            (),
            |_, _, _| {},
        );
        let mut picker = picker;
        let area = Rect::new(0, 0, 100, 32);
        assert_eq!(picker.completion_height_for(area, None), 18);
        assert_eq!(picker.preview_height_for(area), 20);
        picker.show_preview = true;
        picker.file_fn = Some(Box::new(|_, _, _| None));
        assert_eq!(picker.preview_page(Some(area)), 26);
        let narrow = Rect::new(0, 0, 40, 24);
        assert!(!picker.wants_preview(narrow));
        assert_eq!(picker.preview_page(Some(narrow)), 1);
        assert_eq!(picker.preview_page(None), 1);

        let frame = picker.overlay_frame_for(area);
        let popup = Picker::<(), ()>::popup_area(area, picker.wants_preview(area));
        assert_eq!((frame.outer, frame.inner), (popup, popup));
    }
}
