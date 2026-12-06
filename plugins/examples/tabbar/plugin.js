// tabbar/plugin.js — 布局标签条示范组件（JS 视图层）
// 依赖:helix.TABBAR_ID(compositor 顶部槽位)、helix.layout.get()、helix.get_component_state()
// 效果:屏幕顶部 1 行显示各叶子标签,活动高亮;点击标签聚焦。
helix.plugin("tabbar", { deps: [], permissions: {} }); // permissions: 纯渲染 // 图标已收进核心,不再需要 deps

// 插件配置(方案 C):config.toml [plugins.tabbar]
helix.define_config("tabbar", {
  max_labels: { type: "number", default: 12, doc: "标签条最多显示数(超出折叠成 +N)" },
});
// 配置每次渲染现取（config-reload 后即时生效；顶层缓存会失效）

(function () {
  // 图标:直接用核心 API(原先 `helix.load("lib/icons.js") || null` + 各处 `ICONS ? … : 回退` 已删)

  // 最近一次渲染的标签边界 [{id, x0, x1}](点击命中用)
  let boundaries = [];

  // 叶子图标:编辑器=文件图标(无路径回退);终端=终端图标;其他=面板
  function leaf_icon(leaf, layout) {
    if (leaf.id === 0) return helix.icons.file("");
    const st = helix.get_component_state(leaf.id);
    if (st && st.mode) return helix.icons.file("term.sh"); // 终端
    return helix.icons.dir(false); // 面板
  }

  function leaf_label(leaf) {
    if (leaf.id === 0) return "editor";
    const st = helix.get_component_state(leaf.id);
    return (st && st.title) || "leaf-" + leaf.id;
  }

  // 估算文本宽度(列):ASCII 1 列,其余(CJK/图标)2 列
  function text_width(s) {
    if (helix.text && typeof helix.text.width === "function") return helix.text.width(String(s));
    let w = 0;
    for (const ch of String(s)) w += ch.codePointAt(0) > 0x2ff ? 2 : 1;
    return w;
  }

  helix.set_component_render(TABBAR_ID, (ctx) => {
    const layout = helix.layout.get();
    if (!layout || !layout.leafs || layout.leafs.length === 0) {
      // 无布局数据时兜底:显示编辑器标签(active=0)
      boundaries = [{ id: 0, x0: 0, x1: 10 }];
      return [{ type: "text", text: "\u25b8  editor", style: "ui.selection" }];
    }
    const gap = 2;
    let x = 0;
    boundaries = []; // 每次渲染重算(旧实现只 push 不清,陈旧边界会让点击命中错标签)
    // [plugins.tabbar] max_labels:超出就折叠成 `+N`(0/非法 ⇒ 默认 12)
    const cfg = helix.get_config("tabbar") || {};
    const max = Number(cfg.max_labels) > 0 ? Math.floor(Number(cfg.max_labels)) : 12;
    const shown = layout.leafs.slice(0, max);
    const overflow = layout.leafs.length - shown.length;
    const parts = shown.map((leaf) => {
      const active = leaf.id === layout.active;
      const icon = leaf_icon(leaf, layout);
      const label = leaf_label(leaf);
      const text = (active ? "\u25b8 " : "  ") + icon + " " + label;
      const w = text_width(text);
      boundaries.push({ id: leaf.id, x0: x, x1: x + w });
      x += w + gap;
      return { type: "text", text, style: active ? "ui.selection" : "ui.statusline.inactive" };
    });
    if (overflow > 0) {
      parts.push({ type: "text", text: "  +" + overflow, style: "ui.statusline.inactive" });
    }
    return { type: "row", children: parts, gap };
  });

  // ── 交互:点击标签聚焦(component-event 命中)──
  helix.on("component-event", (id, ev) => {
    if (id !== TABBAR_ID || ev.kind !== "click") return false;
    const hit = boundaries.find((b) => ev.x >= b.x0 && ev.x < b.x1);
    if (!hit) return false;
    helix.pane.focus(hit.id);
    return true;
  });
})();
