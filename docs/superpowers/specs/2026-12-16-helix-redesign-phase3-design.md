# 阶段 3 规格：统一场景树、布局与输入路由

> **状态：** 已批准主计划的一部分（2026-12-16 继续执行）。
> **母计划：** `docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md` §7 阶段 3。
> **前置：** 阶段 0/1/2 已完成并全门禁通过（584 条集成测试）。

## 1. 目标

1. 在 session/view 层建立纯数据 `Scene` 模型：布局树节点 + 叶子/组几何 + 浮动槽位 + overlay 层 + `FocusPath` + `ModeStack`。
2. `Scene` 成为鼠标命中、焦点目标查询、顶层插件作用域/焦点路径的统一读取模型；`LayoutTree` 现有几何计算作为唯一几何来源被 Scene 引用，不再保留第二套命中计算。
3. `input_router` 的层栈从 `ModeStack` 数据模型派生（徽标/顺序仍与既有行为一致）；组件 Esc/Tab 语义通过模式层显式声明。
4. 先双跑/只读切换：Scene 与现有 LayoutTree/Compositor 行为等价，保留现有渲染快速路径；旧分支给出明确删除条件。

## 2. 非目标

- 不重写编辑器视口 immediate 绘制；不改变默认键位/交互模型。
- 不在本阶段删除 `Editor.tree`（文档 View 存储）或 components 的 `Box<dyn Component>` 渲染接口；它们与 Scene 的收口留到后续阶段并记录条件。
- 不迁锚定注解/插件进程化（阶段 4/5）。

## 3. 设计

### 3.1 `helix-view/src/scene.rs`（纯数据，无 term/JS 依赖）

```rust
pub enum SceneSplitDir { H, V }
pub enum SceneNode { Split { id, dir, ratio, first, second }, Leaf { id } }
pub enum SceneLeafPlace { Tiled, Rail, Float }

pub struct SceneLeaf {
    pub id: u64,
    pub rect: Option<Rect>,
    pub kind: String,
    pub place: SceneLeafPlace,
    pub focused: bool,
    pub fixed: bool,
    pub pinned: bool,
    pub z: Option<i32>,
    pub view_id: Option<u64>,
    pub content_id: Option<u64>,
    pub scope: Option<String>,
    pub stack: Vec<u64>,
}
pub struct SceneGroup { id, rect: Option<Rect>, children, leaves, focused: bool }
pub struct SceneOverlay { id: Option<String>, type_name: String, scope: Option<String>, keep_pane_mode: bool }
pub struct FocusPath { pub leaf: Option<u64>, pub overlay: Option<usize>, pub scope: Option<String> }

pub enum ModeLayerKind { Editing, Pane, Debug, Terminal, Plugin, Transient }
pub enum ModeSwallow { Consume, Pass }
pub struct ModeLayer { pub kind: ModeLayerKind, pub label: String, pub swallow: ModeSwallow, pub badge: String }
pub struct ModeStack { pub layers: Vec<ModeLayer> } // 栈顶在前

pub struct Scene {
    pub area: Rect,
    pub tree: Option<SceneNode>,
    pub leaves: Vec<SceneLeaf>,
    pub groups: Vec<SceneGroup>,
    pub overlays: Vec<SceneOverlay>,
    pub minimized: Vec<u64>,
    pub active_leaf: Option<u64>,
    pub zoomed: Option<u64>,
    pub focus: FocusPath,
    pub modes: ModeStack,
    pub revision: u64,
}
```

方法：
- `Scene::leaf(id)`、`Scene::leaf_at_tiled(x, y)`、`Scene::float_at(x, y)`（按 z 取最上层）、`Scene::leaf_id_at(x, y)`（平铺叶，沿用既有语义）、`Scene::focus_target_at(x, y)`（保留浮窗/zoom 排除规则）、`Scene::top_overlay_scope()`、`Scene::top_plugin_scope()`。
- `ModeStack::badges()`、`ModeStack::is_input_layer_active()`（供徽标/路由派生）。

### 3.2 场景构建与几何单一来源

- `LayoutTree` 不复制几何计算：新增 `scene_root()`、`scene_leaves(area)`、`scene_groups()`，直接读取已有 `leaf_rects`/`group_rects`/`floats`/`minimized`/`fixed`/`rail`/`stack`/`content` 元数据；几何仍只由 `LayoutTree` 的渲染/布局函数计算一次。
- `Compositor::scene_snapshot(area, debug_paused, terminal_insert)` 组合 LayoutTree 数据 + `layers` overlay 元数据 + `input_router::mode_stack(...)` + `FocusPath`，生成 Scene。
- `Compositor::handle_event` 的鼠标点击焦点/组件命中原语改由 Scene 查询（`focus_target_at` / `leaf_id_at`）；`LayoutTree::leaf_id_at`/`focus_target_at` 委托给从自身构建的 Scene，保证只有一套命中与 focus 规则实现。
- `sync_panes_cache` 的叶子/浮窗/组几何已经在读取同一 `leaf_rects`/`group_rects`；Scene 只是同一几何的有序只读视图（不产生第二个计算结果）。

### 3.3 ModeStack 与焦点/路由

- `input_router` 新增 `mode_stack(pane, debug_paused, terminal_insert, plugin_scope) -> ModeStack`；现有 `layers_with_terminal_and_plugin` 由 ModeStack 转换得到 `Vec<Layer>`（徽标/顺序/吞键策略保持字节级一致）。
- Scene 的 `FocusPath`：`leaf = active()`，`overlay = 最上层带 scope 的 overlay 索引`，`scope = overlay scope 或 active leaf scope`；`Scene::top_plugin_scope` 与 Compositor 现有 `top_plugin_scope` 保持一致。
- 组件既有 `key_scope`/`keep_pane_mode`/Esc-Tab 行为语义不变，显式映射进 SceneOverlay/ModeLayer。

### 3.4 退出条件

- `LayoutTree::leaf_id_at`/`focus_target_at` 的旧递归命中实现删除（委托 Scene）。
- `Compositor::top_plugin_scope` 后续可改为直接读缓存 Scene（本阶段保留双跑对比与等价测试，删除条件：Scene 缓存化后）。
- `Editor.tree` 与 `Component` 渲染接口删除条件：阶段 4 注解/文档状态统一及后续组件纯数据化完成，Scene 持有派生视图数据后移除旧分支；本阶段保留但不再作为鼠标/focus 命中规则的第二实现。

## 4. 分片

1. **3A**：`scene.rs` 数据模型与查询方法 + 单测；`ModeStack` 由 input_router 派生并保持兼容。
2. **3B**：`LayoutTree` Scene 数据导出、`Compositor::scene_snapshot`、鼠标/焦点查询切换到 Scene、pane cache 等价说明；新增 Scene 与既有 LayoutTree 行为等价测试。
3. **3C**：全量门禁与回归（window_mode/plugin_layout/plugin_keys_live/which_key/objects 等 584 集成）；更新 phase3 plan、ledger、handoff。
