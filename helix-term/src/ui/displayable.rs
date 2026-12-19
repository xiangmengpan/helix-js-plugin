//! 可显示内容协议（Phase A 影子层）。
//!
//! `Displayable` 是所有 pane 内容的统一描述接口：buffer、terminal、panel、editor
//! 都通过它暴露稳定的 kind/title/caps，而不是让上层靠 `type_name()` 字符串猜。
//!
//! Phase A 只增加协议与元数据；实际渲染/事件仍由旧 `components` 表持有
//! `Box<dyn Component>`，因此这里不接管组件所有权，避免同一组件被双重持有。

use std::borrow::Cow;

use crate::compositor::{Component, Context};
use helix_view::ViewId;

pub use helix_view::content::{ContentCaps, ContentKind, ContentMeta};

/// 销毁内容的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseReason {
    User,
    Shutdown,
}

/// 内容对关闭请求的处理结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseOutcome {
    /// 可以销毁
    Destroy,
    /// 只隐藏，保留内容
    Hide,
    /// 拒绝关闭（如未保存的 buffer）
    Refuse,
}

/// 内容是“像 buffer 一样”的最小身份：能指向一个 `View`。
/// 只有真正绑定文本视图的内容实现它；terminal/panel 没有 buffer 身份。
pub trait BufferLike {
    fn view_id(&self) -> Option<ViewId>;
}

/// pane 内容协议。Phase A 只要求元数据；焦点/关闭钩子在 Phase B 接入。
pub trait Displayable: Component {
    fn kind(&self) -> ContentKind;

    /// 创建/标题变化时写入 `ContentEntry`，不要在每帧渲染路径调用。
    fn title(&self) -> Cow<'_, str>;

    fn capabilities(&self) -> ContentCaps;

    /// 插件 owner（用于卸载清理）。核心内容返回 `None`。
    fn owner(&self) -> Option<String> {
        None
    }

    fn on_focus(&mut self, _cx: &mut Context) {}

    fn on_blur(&mut self, _cx: &mut Context) {}

    fn close(&mut self, _reason: CloseReason) -> CloseOutcome {
        CloseOutcome::Destroy
    }
}

/// 从组件抓取元数据。未实现 `Displayable` 的第三方组件退回 `Custom`，
/// 用旧 type_name 作为标题，保证 Phase A 不改变现有行为。
pub fn content_meta_of(component: &dyn Component) -> ContentMeta {
    match component.as_displayable() {
        Some(display) => ContentMeta {
            kind: display.kind(),
            title: display.title().into_owned(),
            caps: display.capabilities(),
            owner: display.owner(),
            view_id: component
                .as_buffer_like()
                .and_then(|buffer| buffer.view_id()),
        },
        None => {
            let name = component.type_name();
            ContentMeta {
                kind: ContentKind::Custom,
                title: name.rsplit("::").next().unwrap_or(name).to_string(),
                caps: ContentCaps::empty(),
                owner: None,
                view_id: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::Keymaps;
    use crate::ui::buffer_leaf::BufferLeaf;
    use crate::ui::editor::EditorView;
    use crate::ui::plugin_panel::{PanelSide, PluginPanel};
    use crate::ui::plugin_terminal::PluginTerminal;
    use helix_view::ViewId;

    #[test]
    fn core_components_expose_stable_content_kinds() {
        let editor = EditorView::new(Keymaps::new(Default::default()));
        let buffer = BufferLeaf {
            view_id: ViewId::from_u64(1),
        };
        let terminal = PluginTerminal::new(1, 1, 80);
        let panel = PluginPanel::new(1, PanelSide::Left, false);

        assert_eq!(content_meta_of(&editor).kind, ContentKind::Editor);
        assert_eq!(content_meta_of(&buffer).kind, ContentKind::Buffer);
        assert_eq!(
            content_meta_of(&buffer).view_id,
            Some(ViewId::from_u64(1)),
            "BufferLeaf must expose its view id"
        );
        assert_eq!(content_meta_of(&terminal).view_id, None);
        assert_eq!(content_meta_of(&terminal).kind, ContentKind::Terminal);
        assert_eq!(content_meta_of(&panel).kind, ContentKind::Panel);
        assert!(content_meta_of(&editor)
            .caps
            .contains(ContentCaps::EDITABLE));
        assert!(content_meta_of(&terminal)
            .caps
            .contains(ContentCaps::CLOSABLE));
    }
}
