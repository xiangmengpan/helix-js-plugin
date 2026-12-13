// dapui tree business actions.
(function () {
  function create(deps) {
    const {
      T, helix, say, short_path, selected_nodes, subtree_text,
      watch_group_nodes, add_watch, set_variable, set_expression,
      watches_save, load_roots, expand_loaded_tree, expand_node,
      refresh_visible, flatten, own_match, jump_match, toggle_data_breakpoint,
      open_modules_picker, cmd_disassemble, collapse_all,
      open_loaded_sources_picker, ask_text, err_msg,
    } = deps;
function tree_action(action, doc) {
  switch (action) {
    case "select": {
      if (T.multi) {
        T.multi = null;
        say("exited multi-select");
        return "handled";
      }
      const node = T.nodes[T.cursor];
      if (!node) return say("no selectable node");
      T.multi = { anchor: node, selected: new Set([node.id]) };
      say("multi-select: j/k extend, a menu for batch actions, V exit");
      return "handled";
    }
    case "select-clear":
      T.multi = null;
      say("cleared multi-select");
      return "handled";
    case "select-copy": {
      const nodes = selected_nodes();
      if (nodes.length === 0) return say("no selected nodes");
      const parts = [];
      let covered = -1;
      for (const n of nodes) {
        // 祖先也被选中时，子树已经包含它，别重复贴
        if (covered >= 0 && (n.depth || 0) > covered) continue;
        parts.push(subtree_text(n).join("\n"));
        covered = n.depth || 0;
      }
      const text = parts.join("\n\n");
      helix.set_register(text);
      say(`copied ${parts.length} subtrees`);
      return "handled";
    }
    case "select-watch": {
      const nodes = selected_nodes().filter((n) => n.kind === "var" || n.is_watch);
      if (nodes.length === 0) return say("selected nodes contain no variables or watches");
      let added = 0;
      for (const n of nodes) {
        if (!T.watches.includes(n.label)) {
          T.watches.push(n.label);
          added += 1;
        }
      }
      if (added === 0) return say("all selected expressions are already watched");
      watches_save();
      load_roots();
      say(`added ${added} watches`);
      return "handled";
    }
    case "select-delete-watches": {
      const drop = new Set(
        selected_nodes().filter((n) => n.is_watch).map((n) => n.label),
      );
      if (drop.size === 0) return say("selected items contain no watches");
      T.watches = T.watches.filter((w) => !drop.has(w));
      watches_save();
      load_roots();
      say(`deleted ${drop.size} watches`);
      return "handled";
    }
    case "watch":
      add_watch(doc);
      return "handled";
    case "copy-subtree": {
      const node = T.nodes[T.cursor];
      if (!node) return say("select a node");
      const text = subtree_text(node).join("\n");
      if (!text) return say("nothing to copy");
      helix.set_register(text);
      say(`copied subtree ${node.label} (${text.split("\n").length} lines)`);
      return "handled";
    }
    case "expand-branch": {
      const node = T.nodes[T.cursor];
      if (!node || !node.expandable) return say("this node cannot be expanded");
      if (!node.loaded && !T.cache[node.id]) {
        node.expand_branch_after_load = true;
        expand_node(node, 0);
        return "handled";
      }
      expand_loaded_tree(node);
      refresh_visible(node);
      return "handled";
    }
    case "clear-failed-watches": {
      const failed = watch_group_nodes()
        .filter((n) => n.is_watch && n.error)
        .map((n) => n.label);
      if (failed.length === 0) return say("no failed watch expressions");
      const drop = new Set(failed);
      T.watches = T.watches.filter((w) => !drop.has(w));
      watches_save();
      load_roots();
      say(`deleted ${failed.length} failed watches`);
      return "handled";
    }
    case "data-breakpoint":
      toggle_data_breakpoint(T.nodes[T.cursor]);
      return "handled";
    case "modules":
      open_modules_picker();
      return "handled";
    case "disassemble":
      cmd_disassemble();
      return "handled";
    case "source":
      helix.run_command("debug-source");
      return "handled";
    case "collapse-all":
      collapse_all();
      return "handled";
    case "loaded-sources":
      open_loaded_sources_picker();
      return "handled";
    case "clear-watches":
      T.watches = [];
      watches_save();
      load_roots();
      say("cleared watches");
      return "handled";
    case "search": {
      ask_text("Search variables (name or value; empty = clear)", T.filter || "", (v) => {
        T.filter = String(v || "").trim();
        flatten();
        if (!T.filter) {
          say("search cleared");
          return;
        }
        const idx = T.nodes.findIndex((n) => own_match(n));
        if (idx >= 0) T.cursor = idx;
        const hits = T.nodes.filter((n) => own_match(n)).length;
        say(
          hits > 0
            ? `search: ${T.filter} (${hits} matches; ]/[ next/previous)`
            : `search: ${T.filter} (no matches)`,
        );
      });
      return "handled";
    }
    case "next-match":
      if (!T.filter) return "ignore";
      return jump_match(1);
    case "prev-match":
      if (!T.filter) return "ignore";
      return jump_match(-1);
    case "yank": {
      const node = T.nodes[T.cursor];
      if (node && node.frame && T.ctx && T.ctx.source) {
        helix.set_register(`${T.ctx.source}:${(T.ctx.line || 0) + 1}`);
        say(`copied ${short_path(T.ctx.source)}:${(T.ctx.line || 0) + 1}`);
        return "handled";
      }
      if (!node || (!node.frame && !node.parent_ref)) return "ignore";
      const text = String(node.raw ?? node.value ?? "");
      if (!text) return "ignore";
      helix.set_register(text);
      say(`copied ${node.label} = ${text}`);
      return "handled";
    }
    case "preview-frame":
      return preview_frame(T.nodes[T.cursor]);
    case "edit-watch": {
      const node = T.nodes[T.cursor];
      const idx = node && /^w\d+$/.test(node.id) ? Number(node.id.slice(1)) : -1;
      if (idx < 0) return say("select a watch expression");
      ask_text(`Edit watch #${idx + 1}`, T.watches[idx], (v) => {
        const next = String(v || "").trim();
        if (!next) return say("watch expression cannot be empty");
        if (T.watches.includes(next) && T.watches[idx] !== next) return say("watch expression already exists");
        T.watches[idx] = next;
        watches_save();
        load_roots({ keep: { thread: T.ctx && T.ctx.thread, frame: T.ctx && T.ctx.frame } });
      });
      return "handled";
    }
    case "delete-watch": {
      const node = T.nodes[T.cursor];
      const idx = node && /^w\d+$/.test(node.id) ? Number(node.id.slice(1)) : -1;
      if (idx >= 0 && idx < T.watches.length) {
        const removed = T.watches.splice(idx, 1)[0];
        watches_save();
        load_roots();
        say(`deleted watch ${removed}`);
        return "handled";
      }
      return "ignore";
    }
    case "edit-value": {
      const node = T.nodes[T.cursor];
      if (node && node.is_watch) {
        ask_text(`Set ${node.label} =`, String(node.raw ?? node.value ?? ""), (v) =>
          set_expression(node, String(v)),
        );
        return "handled";
      }
      if (node && node.parent_ref) {
        ask_text(`Set ${node.label} =`, String(node.raw ?? node.value ?? ""), (v) =>
          set_variable(node, String(v)),
        );
        return "handled";
      }
      return "ignore";
    }
    default:
      return "ignore";
  }
}

function preview_frame(node) {
  if (!node || node.kind !== "frame" || !node.source) return say("this stack frame has no source location");
  let text = "";
  try {
    if (typeof helix.read_file !== "function") return say("this build has no read_file");
    text = helix.read_file(node.source);
  } catch (e) {
    return say("could not read source: " + err_msg(e));
  }
  const all = String(text).split("\n");
  const at = Math.max(0, Number(node.line) || 0);
  const from = Math.max(0, at - 4);
  const to = Math.min(all.length, at + 7);
  const lines = all.slice(from, to).map((line, i) => {
    const n = from + i;
    return `${n === at ? ">" : " "} ${String(n + 1).padStart(4)}  ${line}`;
  });
  let id = 0;
  id = helix.open_popup({
    render: () =>
      helix.el("box", [
        helix.el("text", `${short_path(node.source)}:${at + 1}`, { style: "ui.text" }),
        ...lines.map((line) => helix.el("text", line)),
        helix.el("text", "Esc close", { style: "ui.help" }),
      ], { border: "round", title: " frame " }),
    onKey: (k) => (k.name === "Esc" || k.name === "q" ? "close" : "handled"),
  });
  return "handled";
}

    return { tree_action, preview_frame };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
