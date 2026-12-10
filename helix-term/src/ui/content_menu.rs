//! `C-w c` 内容菜单：列出隐藏的非 buffer 内容与已注册 provider。
//!
//! 只做选择/转发；真正的 attach/focus/命令执行由 `Compositor` 完成。

use helix_view::graphics::{CursorKind, Rect};
use tui::buffer::Buffer as Surface;
use tui::text::Span;
use tui::widgets::{Block, BorderType, Widget};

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
                format!("◌  {} · {}", kind.as_str(), title)
            }
            ContentMenuEntry::Provider(p) => format!(
                "+  {} · {}{}",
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
                "↺  {} · {}{}  (上次会话)",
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
    query: String,
}

impl ContentMenu {
    pub fn new(entries: Vec<ContentMenuEntry>) -> Self {
        Self {
            entries,
            cursor: 0,
            query: String::new(),
        }
    }

    fn matches(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| query.is_empty() || entry.label().to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    fn move_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    fn move_down(&mut self) {
        if self.cursor + 1 < self.matches().len() {
            self.cursor += 1;
        }
    }

    fn selected(&self) -> Option<ContentMenuEntry> {
        let matches = self.matches();
        matches
            .get(self.cursor)
            .and_then(|index| self.entries.get(*index))
            .cloned()
    }

    fn reset_query(&mut self) {
        self.cursor = 0;
    }
}

impl Component for ContentMenu {
    fn handle_event(&mut self, event: &Event, _cx: &mut Context) -> EventResult {
        use helix_view::input::{KeyCode, KeyModifiers};
        let Event::Key(key) = event else {
            return EventResult::Consumed(None);
        };
        match key.code {
            KeyCode::Esc => EventResult::Consumed(Some(Box::new(|compositor, _cx| {
                compositor.pop();
            }))),
            KeyCode::Backspace => {
                self.query.pop();
                self.reset_query();
                EventResult::Consumed(None)
            }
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
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.query.push(c);
                self.reset_query();
                EventResult::Consumed(None)
            }
            _ => EventResult::Consumed(None),
        }
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        let width = self
            .entries
            .iter()
            .map(|entry| entry.label().chars().count() as u16 + 6)
            .max()
            .unwrap_or(24)
            .max(24)
            .min(viewport.0.max(1));
        let height = (self.entries.len() as u16 + 4)
            .max(4)
            .min(viewport.1.max(1));
        Some((width, height))
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        let theme = &cx.editor.theme;
        let bg = theme.get("ui.background");
        let text = theme.get("ui.text");
        let dim = theme.get("ui.text.inactive");
        let selected = theme.get("ui.text.focus");

        let width = self
            .entries
            .iter()
            .map(|entry| entry.label().chars().count() as u16 + 6)
            .max()
            .unwrap_or(24)
            .max(24)
            .min(area.width.max(24));
        let matches = self.matches();
        let height = (matches.len() as u16 + 4).max(4).min(area.height.max(4));
        let rect = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );

        if rect.width < 4 || rect.height < 4 {
            return;
        }
        surface.clear_with(rect, bg);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .title(Span::styled(" 内容 ", text));
        let inner = block.inner(rect);
        block.render(rect, surface);

        // prompt + count
        let count = format!("{}/{}", matches.len(), self.entries.len());
        surface.set_stringn(
            inner.x + 1,
            inner.y,
            &format!("> {}", self.query),
            inner.width.saturating_sub(count.len() as u16 + 2) as usize,
            text,
        );
        surface.set_stringn(
            inner.right().saturating_sub(count.len() as u16),
            inner.y,
            &count,
            count.len().min(inner.width as usize),
            dim,
        );

        // separator
        let border = BorderType::line_symbols(BorderType::Plain).horizontal;
        for x in inner.left()..inner.right() {
            if let Some(cell) = surface.get_mut(x, inner.y + 1) {
                cell.set_symbol(border).set_style(dim);
            }
        }

        let visible = inner.height.saturating_sub(2) as usize;
        let scroll = self.cursor.saturating_sub(visible.saturating_sub(1));
        if matches.is_empty() {
            if visible > 0 {
                surface.set_stringn(
                    inner.x + 1,
                    inner.y + 2,
                    "没有匹配",
                    inner.width.saturating_sub(2) as usize,
                    dim,
                );
            }
            return;
        }
        if visible == 0 {
            return;
        }
        for (row, index) in matches.iter().skip(scroll).take(visible).enumerate() {
            let y = inner.y + 2 + row as u16;
            let style = if scroll + row == self.cursor {
                selected
            } else {
                text
            };
            if scroll + row == self.cursor {
                surface.set_style(Rect::new(inner.x, y, inner.width, 1), selected);
            }
            surface.set_stringn(
                inner.x + 1,
                y,
                &self.entries[*index].label(),
                inner.width.saturating_sub(2) as usize,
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
                let label = entries[0].label();
                assert!(label.contains("↺  panel · 文件树"), "{label}");
                assert!(label.contains("(上次会话)"), "{label}");
            }
            other => panic!("expected restored entry, got {other:?}"),
        }
    }

    #[test]
    fn content_menu_filters_by_query() {
        let entries = vec![
            ContentMenuEntry::Hidden {
                id: ContentId::from_u64(1),
                title: "build".into(),
                kind: ContentKind::Terminal,
            },
            ContentMenuEntry::Hidden {
                id: ContentId::from_u64(2),
                title: "zsh".into(),
                kind: ContentKind::Terminal,
            },
        ];
        let mut menu = ContentMenu::new(entries);
        assert_eq!(menu.matches().len(), 2);
        menu.query = "zsh".into();
        assert_eq!(menu.matches().len(), 1);
        assert!(menu.selected().unwrap().label().contains("zsh"));
        menu.query = "nope".into();
        assert!(menu.matches().is_empty());
        assert!(menu.selected().is_none());
    }
}
