//! `C-w c` 内容菜单：列出隐藏的非 buffer 内容与已注册 provider。
//!
//! 只做选择/转发；真正的 attach/focus/命令执行由 `Compositor` 完成。

use helix_view::graphics::{CursorKind, Rect};
use tui::buffer::Buffer as Surface;

use crate::compositor::{Component, Context, Event, EventResult};
use crate::ui::content::ContentId;
use crate::ui::displayable::ContentKind;
use crate::ui::hidden_state::{self, HiddenContentDescriptor};
use helix_js::content_api::ContentProviderInfo;

#[derive(Debug, Clone)]
pub enum ContentMenuEntry {
    Hidden {
        id: ContentId,
        title: String,
        kind: ContentKind,
    },
    Visible {
        pane: u64,
        title: String,
        kind: ContentKind,
    },
    Provider(ContentProviderInfo),
    /// 上次会话留下的隐藏内容描述符：没有 live ContentId，选中时跑 provider 命令
    /// 创建全新内容。`kind`/`title` 仅用于菜单文案。
    Restored {
        provider: ContentProviderInfo,
        kind: String,
        title: String,
    },
}

impl ContentMenuEntry {
    fn label(&self) -> String {
        match self {
            ContentMenuEntry::Hidden { title, kind, .. } => {
                format!("隐藏 {} · {}", kind.as_str(), title)
            }
            ContentMenuEntry::Visible { title, kind, .. } => {
                format!("当前 {} · {}", kind.as_str(), title)
            }
            ContentMenuEntry::Provider(p) => format!(
                "打开 {} · {}{}",
                p.kind,
                p.title,
                p.default_key
                    .map(|c| format!("  (C-w {c})"))
                    .unwrap_or_default()
            ),
            ContentMenuEntry::Restored {
                provider,
                kind,
                title,
            } => format!(
                "恢复 {} · {}{}",
                kind,
                title,
                provider
                    .default_key
                    .map(|c| format!("  (C-w {c})"))
                    .unwrap_or_default()
            ),
        }
    }
}

/// 把持久化描述符转成菜单项。只保留仍注册、仍有命令的 provider；
/// 同一个 provider 只出现一次（描述符在写入时已按 provider 去重）。
pub(crate) fn restored_entries(
    descriptors: &[HiddenContentDescriptor],
    providers: &[ContentProviderInfo],
) -> Vec<ContentMenuEntry> {
    descriptors
        .iter()
        .filter_map(|descriptor| {
            let provider = hidden_state::provider_for_descriptor(descriptor, providers)?;
            Some(ContentMenuEntry::Restored {
                provider: provider.clone(),
                kind: descriptor.kind.clone(),
                title: descriptor.title.clone(),
            })
        })
        .collect()
}

pub struct ContentMenu {
    entries: Vec<ContentMenuEntry>,
    cursor: usize,
}

impl ContentMenu {
    pub fn new(entries: Vec<ContentMenuEntry>) -> Self {
        Self { entries, cursor: 0 }
    }

    fn move_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    fn move_down(&mut self) {
        if self.cursor + 1 < self.entries.len() {
            self.cursor += 1;
        }
    }

    fn selected(&self) -> Option<ContentMenuEntry> {
        self.entries.get(self.cursor).cloned()
    }
}

impl Component for ContentMenu {
    fn handle_event(&mut self, event: &Event, _cx: &mut Context) -> EventResult {
        use helix_view::input::KeyCode;
        let Event::Key(key) = event else {
            return EventResult::Consumed(None);
        };
        match key.code {
            KeyCode::Esc => EventResult::Consumed(Some(Box::new(|compositor, _cx| {
                compositor.pop();
            }))),
            KeyCode::Char('k') | KeyCode::Up => {
                self.move_up();
                EventResult::Consumed(None)
            }
            KeyCode::Char('j') | KeyCode::Down | KeyCode::Tab => {
                self.move_down();
                EventResult::Consumed(None)
            }
            KeyCode::Enter => {
                let Some(entry) = self.selected() else {
                    return EventResult::Consumed(None);
                };
                EventResult::Consumed(Some(Box::new(move |compositor, cx| {
                    compositor.pop();
                    compositor.run_content_menu_entry(entry, cx);
                })))
            }
            _ => EventResult::Consumed(None),
        }
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        let width = self
            .entries
            .iter()
            .map(|e| e.label().chars().count() as u16 + 4)
            .max()
            .unwrap_or(20)
            .clamp(20, viewport.0.max(20));
        let height = (self.entries.len() as u16 + 2).clamp(3, viewport.1.max(3));
        Some((width, height))
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        let theme = &cx.editor.theme;
        let bg = theme
            .try_get("ui.menu")
            .unwrap_or_else(|| theme.get("ui.text"));
        let selected = theme.get("ui.menu.selected");
        let width = area.width.min(
            self.entries
                .iter()
                .map(|e| e.label().chars().count() as u16 + 4)
                .max()
                .unwrap_or(20)
                .max(20),
        );
        let height = (self.entries.len() as u16 + 2).min(area.height).max(3);
        let rect = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );
        surface.clear_with(rect, bg);
        surface.set_stringn(
            rect.x + 1,
            rect.y,
            " 内容 ",
            rect.width.saturating_sub(2) as usize,
            theme.get("ui.text"),
        );
        let visible = rect.height.saturating_sub(2) as usize;
        let scroll = self.cursor.saturating_sub(visible.saturating_sub(1));
        for (row, entry) in self.entries.iter().skip(scroll).take(visible).enumerate() {
            let style = if scroll + row == self.cursor {
                selected
            } else {
                bg
            };
            let y = rect.y + 1 + row as u16;
            surface.set_stringn(
                rect.x + 1,
                y,
                &entry.label(),
                rect.width.saturating_sub(2) as usize,
                style,
            );
        }
    }

    fn cursor(
        &self,
        _area: Rect,
        _ctx: &helix_view::Editor,
    ) -> (Option<helix_core::Position>, CursorKind) {
        (None, CursorKind::Hidden)
    }

    fn type_name(&self) -> &'static str {
        "ContentMenu"
    }
}

/// 仅用于给 `split_leaf` 占位；随后立刻被 `replace_content` 销毁。
pub(crate) struct ContentPlaceholder;

impl Component for ContentPlaceholder {
    fn handle_event(&mut self, _event: &Event, _cx: &mut Context) -> EventResult {
        EventResult::Ignored(None)
    }

    fn render(&mut self, _area: Rect, _surface: &mut Surface, _cx: &mut Context) {}

    fn type_name(&self) -> &'static str {
        "ContentPlaceholder"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(id: &str, command: &str, owner: Option<&str>) -> ContentProviderInfo {
        ContentProviderInfo {
            id: id.into(),
            title: id.into(),
            kind: "panel".into(),
            default_key: None,
            command: command.into(),
            owner: owner.map(str::to_string),
        }
    }

    fn descriptor(provider: &str, title: &str) -> HiddenContentDescriptor {
        HiddenContentDescriptor {
            provider: provider.into(),
            kind: "panel".into(),
            title: title.into(),
        }
    }

    #[test]
    fn restored_entries_only_include_still_registered_providers() {
        let providers = vec![
            provider("filetree", "filetree", Some("filetree")),
            provider("disabled", "", Some("disabled")),
        ];
        let descriptors = vec![
            descriptor("filetree", "文件树"),
            descriptor("gone", "旧面板"),
            descriptor("disabled", "禁用面板"),
        ];

        let entries = restored_entries(&descriptors, &providers);
        assert_eq!(entries.len(), 1);
        match &entries[0] {
            ContentMenuEntry::Restored {
                provider,
                kind,
                title,
            } => {
                assert_eq!(provider.id, "filetree");
                assert_eq!(kind, "panel");
                assert_eq!(title, "文件树");
                assert!(entries[0].label().contains("恢复 panel · 文件树"));
            }
            other => panic!("expected restored entry, got {other:?}"),
        }
    }
}
