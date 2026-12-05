//! Pane 标签聚焦（avy 风格）。
//!
//! 标签只画在**最终 Surface** 上，不新建组件：TUI 没有透明层，弹一个全屏
//! 组件会把底下的 pane 清掉。这里只负责收集可见叶子、分配字母、绘制标签，
//! 以及把按下的字母映射回叶子 id；真正的聚焦仍由 `Compositor` 完成。

use std::collections::HashSet;

use helix_view::graphics::Rect;
use helix_view::input::{KeyCode, KeyEvent, KeyModifiers};
use helix_view::theme::Theme;
use tui::buffer::Buffer as Surface;

use crate::ui::layout::LayoutTree;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneLabel {
    pub key: char,
    pub id: u64,
    pub rect: Rect,
}

#[derive(Clone, Debug, Default)]
pub struct PaneLabels {
    labels: Vec<PaneLabel>,
}

impl PaneLabels {
    /// 收集当前可见、可聚焦的叶子：
    /// - 平铺叶子来自最近一次渲染的几何；固定 rail、最小化叶子和最小化组内的
    ///   叶子都排除；
    /// - zoom 时只显示被 zoom 的叶子/组，其余（含浮窗）都被盖住；
    /// - 浮动叶子参与，使用 `FloatSlot::rect_of` 计算外框；
    /// - 按屏幕阅读顺序（先 y 后 x）分配字母。
    pub fn build(tree: &LayoutTree, tree_area: Rect, alphabet: &[char]) -> Self {
        let mut entries: Vec<(u64, Rect)> = Vec::new();
        let mut seen = HashSet::new();
        let minimized = tree.minimized_ids();
        let zoomed = tree.zoomed();

        for leaf in tree.dump().leafs {
            if leaf.fixed || leaf.rail || !seen.insert(leaf.id) {
                continue;
            }
            // 最小化的叶子（或最小化组内的叶子）不在屏幕上。
            if minimized
                .iter()
                .any(|m| *m == leaf.id || tree.node_contains(*m, leaf.id))
            {
                continue;
            }
            // zoom 时只显示被 zoom 的叶子/组；浮窗也被盖住。
            if let Some(z) = zoomed {
                let visible = z == leaf.id || tree.node_contains(z, leaf.id);
                if !visible {
                    continue;
                }
            }
            if let Some(rect) = tree.leaf_rect(leaf.id) {
                if rect.width > 0 && rect.height > 0 {
                    entries.push((leaf.id, rect));
                }
            }
        }

        // zoom 渲染分支在浮窗之前返回，所以 zoom 期间浮窗不可见。
        if zoomed.is_none() {
            for slot in tree.floats() {
                if !seen.insert(slot.id) {
                    continue;
                }
                let rect = slot.rect_of(tree_area);
                if rect.width > 0 && rect.height > 0 {
                    entries.push((slot.id, rect));
                }
            }
        }

        Self::from_entries(entries, alphabet)
    }

    /// 从 `(leaf id, screen rect)` 生成标签。抽出来便于单测排序/上限逻辑。
    pub(crate) fn from_entries(mut entries: Vec<(u64, Rect)>, alphabet: &[char]) -> Self {
        entries.sort_by_key(|(_, rect)| (rect.y, rect.x));
        let labels = entries
            .into_iter()
            .zip(alphabet.iter().copied())
            .map(|((id, rect), key)| PaneLabel { key, id, rect })
            .collect();
        Self { labels }
    }

    pub fn len(&self) -> usize {
        self.labels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }

    /// 普通字符键（无修饰）命中标签时返回目标叶子。
    pub fn target(&self, key: &KeyEvent) -> Option<u64> {
        if key.modifiers != KeyModifiers::NONE {
            return None;
        }
        let KeyCode::Char(ch) = key.code else {
            return None;
        };
        self.labels
            .iter()
            .find(|label| label.key == ch)
            .map(|label| label.id)
    }

    /// 在最终 Surface 上绘制标签。标签放在叶子内侧左上角，避开边框。
    pub fn render(&self, surface: &mut Surface, theme: &Theme) {
        let style = theme.get("ui.selection");
        for label in &self.labels {
            if label.rect.width == 0 || label.rect.height == 0 {
                continue;
            }
            let max_x = label
                .rect
                .x
                .saturating_add(label.rect.width.saturating_sub(1));
            let max_y = label
                .rect
                .y
                .saturating_add(label.rect.height.saturating_sub(1));
            let x = label.rect.x.saturating_add(1).min(max_x);
            let y = label.rect.y.saturating_add(1).min(max_y);
            if let Some(cell) = surface.get_mut(x, y) {
                cell.set_symbol(&label.key.to_string());
                cell.set_style(style);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect::new(x, y, w, h)
    }

    #[test]
    fn labels_follow_reading_order() {
        let labels = PaneLabels::from_entries(
            vec![
                (3, rect(20, 10, 10, 10)),
                (1, rect(0, 0, 20, 10)),
                (2, rect(20, 0, 10, 10)),
            ],
            &['a', 'b', 'c'],
        );
        assert_eq!(
            labels.labels.iter().map(|l| l.id).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(
            labels.labels.iter().map(|l| l.key).collect::<Vec<_>>(),
            vec!['a', 'b', 'c']
        );
    }

    #[test]
    fn labels_are_capped_by_alphabet() {
        let labels = PaneLabels::from_entries(
            vec![
                (1, rect(0, 0, 10, 10)),
                (2, rect(10, 0, 10, 10)),
                (3, rect(20, 0, 10, 10)),
            ],
            &['a', 'b'],
        );
        assert_eq!(labels.len(), 2);
        assert_eq!(labels.labels[1].id, 2);
    }

    #[test]
    fn plain_keys_match_and_modified_keys_do_not() {
        let labels = PaneLabels::from_entries(vec![(7, rect(0, 0, 10, 10))], &['a']);
        let plain = KeyEvent {
            code: KeyCode::Char('a'),
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(labels.target(&plain), Some(7));
        let ctrl = KeyEvent {
            code: KeyCode::Char('a'),
            modifiers: KeyModifiers::CONTROL,
        };
        assert_eq!(labels.target(&ctrl), None);
        let other = KeyEvent {
            code: KeyCode::Char('b'),
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(labels.target(&other), None);
    }
}
