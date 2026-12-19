//! 插件 picker 的 term 侧驱动（任务 3）：OpenPicker 请求 → 原生 Picker 层；
//! Enter/选中 经 source 名查 JS 侧 define 的配置回调（action/preview 桥）。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::compositor::Compositor;
use crate::ui::overlay::overlaid;
use crate::ui::picker::{Column, ColumnFormatFn, PathOrId, Picker};
use helix_js::picker::RowSpec;
use tui::widgets::Cell;

/// 插件 picker 的候选行（T = menu 行数据）：cells 各列文本；payload 原样数据
#[derive(Debug, Clone)]
pub struct PickerRow {
    pub cells: Vec<String>,
    pub payload: Vec<String>,
}

/// 列格式：取 `row.cells[I]`（const 泛型把列索引烘进 fn 指针——ColumnFormatFn 是 fn 指针，闭包不能捕获）
fn column_format<const I: usize>() -> ColumnFormatFn<PickerRow, ()> {
    |row: &PickerRow, _: &()| Cell::from(row.cells.get(I).cloned().unwrap_or_default())
}

/// 列构建：第一列参与过滤（filter），其余列仅展示（without_filtering）。
/// format 按列索引取 `row.cells[i]`，越界 → 空串（行间列数不一致不 panic）。
fn build_columns(names: &[String]) -> Vec<Column<PickerRow, ()>> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            // 各臂是同一 fn 指针类型,无需标注 ColumnFormatFn(其为 picker.rs 私有别名)
            let format = match i {
                0 => column_format::<0>(),
                1 => column_format::<1>(),
                2 => column_format::<2>(),
                3 => column_format::<3>(),
                4 => column_format::<4>(),
                5 => column_format::<5>(),
                6 => column_format::<6>(),
                7 => column_format::<7>(),
                // ponytail: 上限 8 列(插件 picker 常见 1-3 列);超列回退空串,需要时改固定上限 + 循环
                _ => column_format::<{ usize::MAX }>(),
            };
            let mut col = Column::new(name.clone(), format);
            if i > 0 {
                col = col.without_filtering();
            }
            col
        })
        .collect()
}

// JS preview 返回的路径是运行时 owned String，而 with_preview 的 file_fn 只给 &'a Path
// （返回数据必须活得比调用长）。方案：把缓存放进本次 picker 的 preview 闭包（闭包持有
// RefCell），Box::leak 出 'static 引用（同路径复用不重复泄漏，泄漏有界：本次 picker
// 会话浏览过的不同文件数）。不再使用进程/线程级全局槽。

/// 从 rows + 源名构建原生 Picker 并推入 compositor（overlaid 覆盖层）。
/// action/preview 回调经 source 名查 JS 侧 define 的配置；未定义/抛错 → 回退无操作。
pub(crate) fn open_picker(
    compositor: &mut Compositor,
    host_state: Option<std::rc::Rc<helix_js::host::HostState>>,
    source: &str,
    rows: Vec<RowSpec>,
    columns: Vec<String>,
) {
    // 无列（空 rows 或空 cells 数组）→ 核心 Picker 断言非空列，跳过并提示
    if columns.is_empty() {
        log::warn!("picker '{source}': no columns, skipping");
        return;
    }
    let options: Vec<PickerRow> = rows
        .into_iter()
        .map(|r| PickerRow {
            cells: r.cells,
            payload: r.payload,
        })
        .collect();
    let protocol_source = helix_protocol::unqualify_protocol_picker_source(source)
        .map(|(plugin, raw)| (plugin.to_string(), raw.to_string()));
    let action_protocol = protocol_source.clone();
    let preview_protocol = protocol_source.clone();
    let display_source = protocol_source
        .as_ref()
        .map(|(_, raw)| raw.clone())
        .unwrap_or_else(|| source.to_string());
    let action_src = source.to_string();
    let preview_src = source.to_string();
    // 仅**标记**该 picker 可由 JS 代绘 ✓(本片无读取者 ⇒ 零行为变化 ✓)
    // 本地原子计数器——`helix-js` 的 `state::next_term_id` 在 helix-term 不可达 ✗(跨 crate 私有 ✓)
    // 本片只需一个**稳定的标记 id**(无读取者 ✓)⇒ 自己发号即可 ✓,不引入任何依赖 ✓
    static NEXT_RENDER_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let render_id = NEXT_RENDER_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let picker = Picker::new(
        build_columns(&columns),
        0,
        options,
        (),
        move |cx: &mut crate::compositor::Context, row, _action| {
            // Protocol-owned picker: route Enter to the worker's action callback.
            if let Some((plugin, raw)) = action_protocol.as_ref() {
                match crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
                    plugins.picker_action(plugin, raw, &row.payload, Duration::from_secs(2))
                }) {
                    Ok(requests) if !requests.is_empty() => {
                        if let Err(error) = crate::commands::typed::apply_ui_requests(
                            cx.js.as_deref_mut(),
                            requests,
                        ) {
                            log::warn!("protocol picker action failed: {error}");
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        log::warn!("protocol picker action failed: {error:?}");
                    }
                }
                return;
            }
            // Enter：action 回调（payload 数组）；未定义/抛错 → 忽略
            if let Some(st) = cx.session_state() {
                helix_js::picker::invoke_action_in(&st, &action_src, &row.payload);
            }
        },
    );
    // D-2:preview 钩子执行 JS ⇒ 契约里给了宿主(`js`),有宿主走泵入口(独占借用),
    // 没有宿主(测试/无 JS)退回 legacy 隐式解析。
    let preview_path_cache: RefCell<Option<(String, &'static Path)>> = RefCell::new(None);
    let picker = picker.with_preview(
        move |editor: &helix_view::Editor,
              js: Option<&mut helix_js::host::JsHost>,
              row: &PickerRow| {
            // 选中行：preview 回调 → {path, line}；未定义/返回 null → None（核心不显示预览）
            let invoked = if let Some((plugin, raw)) = preview_protocol.as_ref() {
                crate::plugin_protocol::with_protocol_plugins(editor, |plugins| {
                    plugins.picker_preview(plugin, raw, &row.payload, Duration::from_secs(2))
                })
            } else {
                match js {
                    Some(host) => host.picker_invoke_preview(&preview_src, &row.payload),
                    None => crate::session_host::get(editor).and_then(|st| {
                        helix_js::picker::invoke_preview(&st, &preview_src, &row.payload)
                    }),
                }
            };
            let (path, line) = invoked?;
            let path: &'static Path = {
                let mut slot = preview_path_cache.borrow_mut();
                if slot.as_ref().is_none_or(|(last, _)| last != &path) {
                    *slot = Some((
                        path.clone(),
                        Box::leak(PathBuf::from(&path).into_boxed_path()),
                    ));
                }
                slot.as_ref().unwrap().1
            };
            Some((PathOrId::Path(path), Some((line, 0))))
        },
    );
    // ★ 在**打开那一刻**就把 id 推给 JS ✓ ——
    //   理由(实测):核心 picker 会**接管键盘** ✗,所以"先开 picker 再敲命令去注册"走不通 ✓
    //   ⇒ 先推 id ⇒ 插件可在**同一命令内**完成 set_component_render ✓(无需任何后续敲键 ✓)
    //   此时窗口行尚不存在 ⇒ 只推摘要 + id ✓(渲染开始后由 render_picker 推完整状态 ✓)
    if let Some(st) = host_state.as_deref() {
        helix_js::set_picker_state_in(st, &format!("{} js_id={render_id}", picker.state_summary()));
    }
    compositor.push(Box::new(overlaid(
        picker
            .with_title(display_source)
            .with_js_render_id(render_id)
            .with_js_key_source(source.to_string()),
    )));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui::text::Text;

    #[test]
    fn js_picker_build_columns_and_filter_first() {
        // 列:第一列 filter,其余 without_filtering
        let cols = build_columns(&["name".to_string(), "path".to_string()]);
        assert!(cols[0].filter_enabled());
        assert!(!cols[1].filter_enabled());
        // format 从 cells 取
        let row = PickerRow {
            cells: vec!["a.rs".into(), "src/a.rs".into()],
            payload: vec!["a.rs".into(), "src/a.rs".into()],
        };
        let cell = cols[0].format(&row, &());
        assert_eq!(cell.content, Text::from("a.rs"));
        let cell = cols[1].format(&row, &());
        assert_eq!(cell.content, Text::from("src/a.rs"));
        // 越界列 → 空串(不 panic)
        let empty = PickerRow {
            cells: vec![],
            payload: vec![],
        };
        let cell = cols[0].format(&empty, &());
        assert_eq!(cell.content, Text::from(""));
    }
}
