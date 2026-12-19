use crate::{tree::Layout, Editor, View, ViewId};
use slotmap::SlotMap;

/// Explicit owner for one editor session.
///
/// `H` is the host-owned extension/runtime handle (for the terminal frontend this
/// is the JS plugin host). Keeping it generic lets `helix-view` own the shell
/// without depending on `helix-js`.
pub struct Session<H = ()> {
    pub editor: Editor,
    pub js_host: H,
}

impl<H> Session<H> {
    pub fn new(editor: Editor, js_host: H) -> Self {
        Self { editor, js_host }
    }

    pub fn into_parts(self) -> (Editor, H) {
        (self.editor, self.js_host)
    }

    pub fn split_mut(&mut self) -> (&mut Editor, &mut H) {
        (&mut self.editor, &mut self.js_host)
    }
}

/// Session-owned view storage, focus and traversal.
///
/// Geometry is owned by the session layout tree / Scene; this table owns only
/// the live `View` values and the focus/traversal semantics used by editing
/// commands and rendering fallbacks.
#[derive(Debug)]
pub struct SessionViews {
    root: ViewId,
    pub focus: ViewId,
    nodes: SlotMap<ViewId, Node>,
}

#[derive(Debug)]
pub struct Node {
    parent: ViewId,
    content: Content,
}

#[derive(Debug)]
pub enum Content {
    View(Box<View>),
    Container(Box<Container>),
}

impl Node {
    pub fn container(layout: Layout) -> Self {
        Self {
            parent: ViewId::default(),
            content: Content::Container(Box::new(Container::new(layout))),
        }
    }

    pub fn view(view: View) -> Self {
        Self {
            parent: ViewId::default(),
            content: Content::View(Box::new(view)),
        }
    }
}

#[derive(Debug)]
pub struct Container {
    layout: Layout,
    children: Vec<ViewId>,
}

impl Container {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            children: Vec::new(),
        }
    }
}

impl Default for Container {
    fn default() -> Self {
        Self::new(Layout::Vertical)
    }
}

impl Default for SessionViews {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionViews {
    pub fn new() -> Self {
        let root = Node::container(Layout::Vertical);

        let mut nodes = SlotMap::with_key();
        let root = nodes.insert(root);

        // root is its own parent
        nodes[root].parent = root;

        Self {
            root,
            focus: root,
            nodes,
        }
    }

    pub fn insert(&mut self, view: View) -> ViewId {
        let focus = self.focus;
        let parent = self.nodes[focus].parent;
        let mut node = Node::view(view);
        node.parent = parent;
        let node = self.nodes.insert(node);
        self.get_mut(node).id = node;

        let container = match &mut self.nodes[parent] {
            Node {
                content: Content::Container(container),
                ..
            } => container,
            _ => unreachable!(),
        };

        // insert node after the current item if there is children already
        let pos = if container.children.is_empty() {
            0
        } else {
            let pos = container
                .children
                .iter()
                .position(|&child| child == focus)
                .unwrap();
            pos + 1
        };

        container.children.insert(pos, node);
        // focus the new node
        self.focus = node;

        node
    }

    /// 注册一个不抢焦点的 view：入 arena 并挂到根容器（traverse/可见性检查
    /// 可达），**不改变焦点**；几何仍由承载它的 LayoutTree 叶子在渲染时赋值。
    pub fn register_flat(&mut self, view: View) -> ViewId {
        let mut node = Node::view(view);
        node.parent = self.root;
        let id = self.nodes.insert(node);
        self.get_mut(id).id = id;
        let root_container = match &mut self.nodes[self.root].content {
            Content::Container(container) => container,
            _ => unreachable!(),
        };
        root_container.children.push(id);
        id
    }

    pub fn split(&mut self, view: View, layout: Layout) -> ViewId {
        let focus = self.focus;
        let parent = self.nodes[focus].parent;

        let node = Node::view(view);
        let node = self.nodes.insert(node);
        self.get_mut(node).id = node;

        let container = match &mut self.nodes[parent] {
            Node {
                content: Content::Container(container),
                ..
            } => container,
            _ => unreachable!(),
        };
        if container.layout == layout {
            // insert node after the current item if there is children already
            let pos = if container.children.is_empty() {
                0
            } else {
                let pos = container
                    .children
                    .iter()
                    .position(|&child| child == focus)
                    .unwrap();
                pos + 1
            };
            container.children.insert(pos, node);
            self.nodes[node].parent = parent;
        } else {
            let mut split = Node::container(layout);
            split.parent = parent;
            let split = self.nodes.insert(split);

            let container = match &mut self.nodes[split] {
                Node {
                    content: Content::Container(container),
                    ..
                } => container,
                _ => unreachable!(),
            };
            container.children.push(focus);
            container.children.push(node);
            self.nodes[focus].parent = split;
            self.nodes[node].parent = split;

            let container = match &mut self.nodes[parent] {
                Node {
                    content: Content::Container(container),
                    ..
                } => container,
                _ => unreachable!(),
            };

            let pos = container
                .children
                .iter()
                .position(|&child| child == focus)
                .unwrap();

            // replace focus on parent with split
            container.children[pos] = split;
        }

        // focus the new node
        self.focus = node;

        node
    }

    /// Get a mutable reference to a [Container] by index.
    /// # Panics
    /// Panics if `index` is not in self.nodes, or if the node's content is not a [Content::Container].
    fn container_mut(&mut self, index: ViewId) -> &mut Container {
        match &mut self.nodes[index] {
            Node {
                content: Content::Container(container),
                ..
            } => container,
            _ => unreachable!(),
        }
    }

    fn remove_or_replace(&mut self, child: ViewId, replacement: Option<ViewId>) {
        let parent = self.nodes[child].parent;

        self.nodes.remove(child);

        let container = self.container_mut(parent);
        let pos = container
            .children
            .iter()
            .position(|&item| item == child)
            .unwrap();

        if let Some(new) = replacement {
            container.children[pos] = new;
            self.nodes[new].parent = parent;
        } else {
            container.children.remove(pos);
        }
    }

    pub fn remove(&mut self, index: ViewId) {
        if self.focus == index {
            // focus on something else
            self.focus = self.prev();
        }

        let parent = self.nodes[index].parent;
        let parent_is_root = parent == self.root;

        self.remove_or_replace(index, None);

        let parent_container = self.container_mut(parent);
        if parent_container.children.len() == 1 && !parent_is_root {
            // Lets merge the only child back to its grandparent so that Views
            // are equally spaced.
            let sibling = parent_container.children.pop().unwrap();
            self.remove_or_replace(parent, Some(sibling));
        }

        if self.is_empty() {
            // There are no more views, so the tree should focus itself again.
            self.focus = self.root;
        }
    }

    pub fn views(&self) -> impl Iterator<Item = (&View, bool)> {
        let focus = self.focus;
        self.nodes.iter().filter_map(move |(key, node)| match node {
            Node {
                content: Content::View(view),
                ..
            } => Some((view.as_ref(), focus == key)),
            _ => None,
        })
    }

    pub fn views_mut(&mut self) -> impl Iterator<Item = (&mut View, bool)> {
        let focus = self.focus;
        self.nodes
            .iter_mut()
            .filter_map(move |(key, node)| match node {
                Node {
                    content: Content::View(view),
                    ..
                } => Some((view.as_mut(), focus == key)),
                _ => None,
            })
    }

    /// Get reference to a [View] by index.
    /// # Panics
    ///
    /// Panics if `index` is not in self.nodes, or if the node's content is not [Content::View]. This can be checked with [Self::contains].
    pub fn get(&self, index: ViewId) -> &View {
        self.try_get(index).unwrap()
    }

    /// Try to get reference to a [View] by index. Returns `None` if node content is not a [`Content::View`].
    ///
    /// Does not panic if the view does not exists anymore.
    pub fn try_get(&self, index: ViewId) -> Option<&View> {
        match self.nodes.get(index) {
            Some(Node {
                content: Content::View(view),
                ..
            }) => Some(view),
            _ => None,
        }
    }

    /// Get a mutable reference to a [View] by index.
    /// # Panics
    ///
    /// Panics if `index` is not in self.nodes, or if the node's content is not [Content::View]. This can be checked with [Self::contains].
    pub fn get_mut(&mut self, index: ViewId) -> &mut View {
        match &mut self.nodes[index] {
            Node {
                content: Content::View(view),
                ..
            } => view,
            _ => unreachable!(),
        }
    }

    /// Check if tree contains a [Node] with a given index.
    pub fn contains(&self, index: ViewId) -> bool {
        self.nodes.contains_key(index)
    }

    pub fn is_empty(&self) -> bool {
        match &self.nodes[self.root] {
            Node {
                content: Content::Container(container),
                ..
            } => container.children.is_empty(),
            _ => unreachable!(),
        }
    }

    pub fn traverse(&self) -> Traverse<'_> {
        Traverse::new(self)
    }

    pub fn prev(&self) -> ViewId {
        // This function is very dumb, but that's because we don't store any parent links.
        // (we'd be able to go parent.prev_sibling() recursively until we find something)
        // For now that's okay though, since it's unlikely you'll be able to open a large enough
        // number of splits to notice.

        let mut views = self
            .traverse()
            .rev()
            .skip_while(|&(id, _view)| id != self.focus)
            .skip(1); // Skip focused value
        if let Some((id, _)) = views.next() {
            id
        } else {
            // extremely crude, take the last item
            let (key, _) = self.traverse().next_back().unwrap();
            key
        }
    }

    pub fn next(&self) -> ViewId {
        // This function is very dumb, but that's because we don't store any parent links.
        // (we'd be able to go parent.next_sibling() recursively until we find something)
        // For now that's okay though, since it's unlikely you'll be able to open a large enough
        // number of splits to notice.

        let mut views = self
            .traverse()
            .skip_while(|&(id, _view)| id != self.focus)
            .skip(1); // Skip focused value
        if let Some((id, _)) = views.next() {
            id
        } else {
            // extremely crude, take the first item again
            let (key, _) = self.traverse().next().unwrap();
            key
        }
    }
}

#[derive(Debug)]
pub struct Traverse<'a> {
    views: &'a SessionViews,
    stack: Vec<ViewId>, // TODO: reuse the one we use on update
}

impl<'a> Traverse<'a> {
    fn new(views: &'a SessionViews) -> Self {
        Self {
            views,
            stack: vec![views.root],
        }
    }
}

impl<'a> Iterator for Traverse<'a> {
    type Item = (ViewId, &'a View);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let key = self.stack.pop()?;

            let node = &self.views.nodes[key];

            match &node.content {
                Content::View(view) => return Some((key, view)),
                Content::Container(container) => {
                    self.stack.extend(container.children.iter().rev());
                }
            }
        }
    }
}

impl DoubleEndedIterator for Traverse<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        loop {
            let key = self.stack.pop()?;

            let node = &self.views.nodes[key];

            match &node.content {
                Content::View(view) => return Some((key, view)),
                Content::Container(container) => {
                    self.stack.extend(container.children.iter());
                }
            }
        }
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::editor::GutterConfig;
    use crate::graphics::Rect;
    use crate::DocumentId;

    #[test]
    fn register_flat_view_is_gettable_traversable_and_keeps_focus() {
        let mut views = SessionViews::new();
        let v1 = views.insert(View::new(DocumentId::default(), GutterConfig::default()));
        let focus_before = views.focus;
        let v2 = views.register_flat(View::new(DocumentId::default(), GutterConfig::default()));
        assert_ne!(v1, v2, "新 view 拿到独立 id");
        assert_eq!(views.get(v2).id, v2, "arena 可取");
        assert!(
            views.traverse().any(|(id, _)| id == v2),
            "traverse 可见(供 remove_empty_scratch 等检查)"
        );
        assert_eq!(views.focus, focus_before, "register_flat 不改变焦点");
        // 语义与普通 view 一致:可移除
        views.remove(v2);
        assert!(!views.traverse().any(|(id, _)| id == v2), "移除后不再可见");
    }

    #[test]
    fn view_tree_operations_preserve_view_areas_and_structure() {
        let mut views = SessionViews::new();
        let mut first = View::new(DocumentId::default(), GutterConfig::default());
        first.area = Rect::new(0, 0, 10, 5);
        let v1 = views.insert(first);
        assert_eq!(views.focus, v1);

        let mut second = View::new(DocumentId::default(), GutterConfig::default());
        second.area = Rect::new(10, 0, 10, 5);
        let v2 = views.split(second, Layout::Vertical);
        assert_eq!(views.focus, v2);
        assert_eq!(
            views.traverse().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![v1, v2]
        );
        assert_eq!(views.get(v1).area, Rect::new(0, 0, 10, 5));
        assert_eq!(views.get(v2).area, Rect::new(10, 0, 10, 5));

        views.remove(v2);
        assert!(!views.contains(v2));
        assert_eq!(views.focus, v1);
        assert_eq!(
            views.traverse().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![v1]
        );

        views.remove(v1);
        assert!(views.is_empty());
        assert_eq!(views.focus, views.root, "空树焦点回到根");
    }

    #[test]
    fn cross_layout_split_collapses_container_on_remove() {
        let mut views = SessionViews::new();
        let v1 = views.insert(View::new(DocumentId::default(), GutterConfig::default()));
        let v2 = views.split(
            View::new(DocumentId::default(), GutterConfig::default()),
            Layout::Vertical,
        );
        let v3 = views.split(
            View::new(DocumentId::default(), GutterConfig::default()),
            Layout::Horizontal,
        );
        assert_eq!(views.focus, v3);
        assert_eq!(
            views.traverse().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![v1, v2, v3]
        );

        // 跨 layout 分裂出的容器在只剩单子时合并回上层。
        views.remove(v3);
        assert_eq!(views.focus, v2);
        assert_eq!(
            views.traverse().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![v1, v2]
        );
        assert_eq!(views.focus, v2);
    }

    #[test]
    fn focus_navigation_follows_traversal_order() {
        let mut views = SessionViews::new();
        let v1 = views.insert(View::new(DocumentId::default(), GutterConfig::default()));
        let v2 = views.split(
            View::new(DocumentId::default(), GutterConfig::default()),
            Layout::Horizontal,
        );
        let v3 = views.split(
            View::new(DocumentId::default(), GutterConfig::default()),
            Layout::Horizontal,
        );
        assert_eq!(
            views.traverse().map(|(id, _)| id).collect::<Vec<_>>(),
            vec![v1, v2, v3]
        );
        assert_eq!(views.focus, v3);
        assert_eq!(views.next(), v1);
        assert_eq!(views.prev(), v2);
    }
}
