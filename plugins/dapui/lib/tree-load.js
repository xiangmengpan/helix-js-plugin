// dapui/lib/tree-load.js —— 栈帧/作用域/变量树加载。
(function () {
  function create(deps) {
    const {
      T, helix, cfg, bool_opt, L, scope_label, active_session, flatten,
      refresh_visible, say, err_msg, SKIP, in_workspace, short_path,
      frame_display, strip_generics, looks_mangled, refresh_decorations,
      refresh_disasm_tab, SESSION_LABELS, SESSION_PINS, state_icon,
      map_variables, var_page, var_max_pages, sort_var_nodes,
      apply_inline_values, expand_loaded_tree, refresh_watches, bump_depth, watches_load,
    } = deps;

function reset_tree() {
  T.roots = [];
  T.nodes = [];
  T.cache = {};
  T.cursor = 0;
  T.multi = null;
}

function load_roots(opts) {
  watches_load(); // 首次建树时把持久化的监视表达式读进来
  const session = active_session();
  const keep = (opts && opts.keep) || {};
  const epoch = ++T.epoch;
  reset_tree();
  // 切会话/切帧时先清新文件之前的旧文件装饰（clear_decorations 只认当前 T.ctx.source）。
  if (T.ctx && T.ctx.source) {
    try { helix.set_virtual_text(T.ctx.source); } catch (e) { /* ignore */ }
  }
  if (!session || session.thread === null || session.thread === undefined) {
    T.ctx = null;
    return;
  }
  if (session.state !== "stopped") {
    T.ctx = null;
    T.roots = [{ id: "running", depth: 0, kind: "note", label: L().running, value: "" }];
    flatten();
    return;
  }
  const thread = keep.thread !== undefined && keep.thread !== null ? keep.thread : session.thread;
  const frame = keep.frame !== undefined && keep.frame !== null ? keep.frame : session.frame ? session.frame.id : null;
  T.ctx = { id: session.id, thread, frame };
  T.roots = [{ id: "loading", depth: 0, label: "…", value: "loading" }];
  flatten();

  helix.dap
    .stack_frames(thread)
    .then((frames) => {
      // 期间 continued/terminated/新 stop 都会递增 epoch ⇒ 旧响应直接丢弃。
      if (epoch !== T.epoch || !T.ctx) return;
      const list = frames || [];
      // just-my-code：**单步**落到工作区外的source（std/core/系统库）就自动 stepOut。
      // 只对 `reason === "step"` 生效 —— 断点/异常停在库里时必须原地停住给你看。
      if (list.length > 0 && bool_opt("just_my_code", false) && T.lastStopReason === "step") {
        const top = list[0];
        if (top && top.source && !in_workspace(top.source) && SKIP.hops < 12) {
          SKIP.hops += 1;
          SKIP.total += 1;
          helix.dap
            .request("stepOut", { threadId: thread })
            .catch(() => {
              /* adapter 不支持就放弃，别卡住 */
              SKIP.hops = 12;
            });
          return; // 这次中间帧不画（下一拍会再来一次 dap-stopped）
        }
        if (top && (!top.source || in_workspace(top.source))) {
          if (SKIP.total > 0) {
            say(`skipped ${SKIP.total} library frames (just_my_code)`);
          }
          SKIP.hops = 0;
          SKIP.total = 0;
        }
      }
      if (list.length === 0) {
        T.roots = [{ id: "noframes", depth: 0, label: "(no stack frames)", value: "" }];
        flatten();
        return;
      }
      const currentId = T.ctx && T.ctx.frame;
      const ordered = list
        .slice()
        .sort((a, b) => (a.id === currentId ? -1 : b.id === currentId ? 1 : 0));
      T.ctx.frame = ordered[0].id;
      // 内联值要"当前帧的文件 + 行"：会话快照的 frame 没有 source 字段，从栈帧里记下来
      T.ctx.source = ordered[0].source || null;
      T.ctx.line = ordered[0].line || 0;
      // 装饰（当前行高亮/内联值）依赖上面这两个字段 —— 它们是**异步**才有的，
      // 所以在栈帧回来之后才重写（handler 里同步调会拿到 undefined ⇒ 什么都不画）。
      refresh_decorations();
      refresh_disasm_tab();

      // 栈帧分组：**有source的**（你自己的代码）平铺；**没有source的**（libc/加载器里的
      // `__libc_start_main@@GLIBC_2.34`、`_start` …）折叠成一行 —— 否则树里一半是噪音。
      // 当前帧永远在第一个（即使它没有source），因为 scopes 用的是它。
      const maxFrames = Math.max(0, Math.floor(Number(cfg().max_frames) || 0));
      const current = ordered[0];
      // 系统帧：没source / 仍是 mangled / **source不在当前工作区**（std/core 的库source）。
      // 最后那条是关键：核心已经 demangle 过，`call_once`/`lang_start` 看着像人话，
      // 但它们是 std 的实现，不该和你的 `main` 挤在顶层。
      const isSystem = (f) => !f.source || looks_mangled(f.name) || !in_workspace(f.source);
      const withoutSource = ordered.filter((f) => isSystem(f) && f.id !== current.id);
      const withSource = ordered.filter((f) => !isSystem(f) && f.id !== current.id);
      // 缩短后的名字：同屏重名时补 `(module)` 消歧（只给重名的那几个加）
      const mode = String(cfg().frame_name || "short");
      // 只统计**会显示在顶层**的帧（`current` + 有source的）——
      // 折叠进系统组的那些同名帧（lldb 会给 `main` 额外一帧无source的）不该触发消歧
      const shown = [current, ...withSource].map((f) => frame_display(f.name, mode));
      const counts = {};
      for (const n of shown) counts[n] = (counts[n] || 0) + 1;
      const labelOf = (f) => {
        let n = frame_display(f.name, mode);
        // 重名才补 `(module)`；同一个函数出现在多帧（递归/回调）不算重名
        if (mode !== "full" && counts[n] > 1) {
          const segs = strip_generics(String(f.name || "")).split("::").filter(Boolean);
          const plain = segs.length > 1 ? segs[segs.length - 2] : "";
          // 只有**真的是另一个函数**才算重名：同一个函数的多帧
          // （`rsdbg::main` 与 `rsdbg::main::{closure#0}`）不算。
          const mine = strip_generics(String(f.name || ""));
          const other = [current, ...withSource].some((g) => {
            if (g === f || frame_display(g.name, mode) !== n) return false;
            const them = strip_generics(String(g.name || ""));
            return !them.startsWith(mine) && !mine.startsWith(them);
          });
          if (other && plain && plain !== n) n = `${n} (${plain})`;
        }
        return n.endsWith(")") ? n : `${n}()`;
      };
      const frameNode = (f) => ({
        id: "f" + f.id,
        depth: 1,
        kind: "frame",
        // 名字后面加 `()`：一眼区分"函数"和"变量"
        label: labelOf(f),
        value: "",
        hint: f.source
          ? `${short_path(f.source)}:${f.line + 1}`
          : L().noSource,
        frame: f.id,
        source: f.source || null,
        line: f.line || 0,
        column: f.column || 0,
        expandable: true,
        expanded: false,
      });
      const limit = maxFrames > 0 ? maxFrames : withSource.length;
      const frameRoots = [frameNode(current)]
        .concat(withSource.slice(0, limit).map(frameNode));
      if (withoutSource.length > 0) {
        frameRoots.push({
          id: "sysframes",
          depth: 1,
          kind: "note",
          label: L().systemFrames(withoutSource.length),
          value: "",
          expandable: true,
          expanded: false,
          children: withoutSource.map((f) => ({ ...frameNode(f), depth: 2 })),
        });
      }

      // 单个面板里的 section：Call Stack / Variables（Watch 单独在最上面）。
      const callstack = {
        id: "callstack",
        depth: 0,
        kind: "group",
        section: true,
        label: L().callStack,
        value: "",
        expandable: true,
        expanded: true,
        children: frameRoots,
      };
      const variables = {
        id: "variables",
        depth: 0,
        kind: "group",
        section: true,
        label: L().variables,
        value: "",
        expandable: true,
        expanded: true,
        children: [],
      };
      let roots = [callstack, variables];

      // ── 多会话：每个会话一个节点（当前展开，其余折叠）──
      const allSessions = helix.dap.sessions() || [];
      if (cfg().show_all_sessions !== false && allSessions.length > 1) {
        const head = (sess) => {
          const custom = SESSION_LABELS.get(sess.id);
          return (
            `#${sess.id} ${state_icon(sess.state)}` +
            `${sess.thread !== null && sess.thread !== undefined ? " t" + sess.thread : ""}` +
            `${sess.active ? " (current)" : ""}` +
            `${custom ? " · " + custom : ""}` +
            `${SESSION_PINS.has(sess.id) ? " ★" : ""}`
          );
        };
        const others = allSessions
          .filter((sess) => sess.id !== session.id)
          .sort(
            (a, b) =>
              Number(SESSION_PINS.has(b.id)) - Number(SESSION_PINS.has(a.id)) ||
              Number(a.id) - Number(b.id),
          )
          .map((sess) => ({
            id: "s" + sess.id,
            depth: 0,
            label: head(sess),
            value: sess.name || "",
            session: sess.id,
            thread: sess.thread,
            expandable: sess.thread !== null && sess.thread !== undefined,
            expanded: false,
            children: [
              {
                id: "s" + sess.id + "/ph",
                depth: 1,
                kind: "note",
                label: L().switchHint,
                value: "",
              },
            ],
          }));
        roots = [
          {
            id: "s" + session.id,
            depth: 0,
            label: head(session),
            value: "",
            session: session.id,
            expandable: true,
            expanded: true,
            children: [bump_depth(callstack, 1), bump_depth(variables, 1)],
          },
          ...others,
        ];
      }

      // 监视组永远在树顶（有监视时才出现）
      if (T.watches.length > 0) {
        const watchGroup = {
          id: "watches",
          depth: 0,
          kind: "group",
          section: true,
          label: `${L().watches} (${T.watches.length})`,
          value: "",
          expandable: true,
          expanded: true,
          children: [],
        };
        roots.unshift(watchGroup);
        T.roots = roots;
        refresh_watches(watchGroup);
      } else {
        T.roots = roots;
      }
      flatten();
      // 光标停在当前帧（section 头不抢默认光标）
      const frameIdx = T.nodes.findIndex((n) => n.frame === T.ctx.frame);
      if (frameIdx >= 0) T.cursor = frameIdx;
      helix.dap
        .scopes(T.ctx.frame)
        .then((scopes) => {
          if (epoch !== T.epoch || !T.ctx) return;
          variables.children = map_scopes(scopes, variables);
          if (variables.children.length === 0) {
            variables.children = [
              { id: "variables/empty", depth: 1, kind: "note", label: L().empty, value: "" },
            ];
          }
          variables.loaded = true;
          variables.expanded = true;
          flatten();
          const depth = Math.max(0, Math.floor(Number(cfg().max_depth) || 0));
          if (depth >= 2) {
            const first = variables.children[0];
            if (first) expand_node(first, depth - 1);
          }
          // 自动展开了 Locals ⇒ 变量进了缓存 ⇒ 立刻把内联值画上（别等下一次刷新）
          apply_inline_values();
        })
        .catch((e) => {
          if (epoch !== T.epoch || !T.ctx) return;
          variables.children = [
            { id: "variables/err", depth: 1, label: "!! " + err_msg(e), value: "", error: true },
          ];
          variables.expanded = true;
          flatten();
        });
    })
    .catch((e) => {
      T.roots = [{ id: "ferr", depth: 0, label: "!! " + err_msg(e), value: "", error: true }];
      flatten();
    });
}

function map_scopes(scopes, parent) {
  return (scopes || [])
    // 明确报"0 个"的作用域不占地方（Registers/Globals 常常是空的）
    .filter((sc) => {
      const named = sc.namedVariables;
      const indexed = sc.indexedVariables;
      return !(named === 0 && (indexed === undefined || indexed === null || indexed === 0));
    })
    .map((sc) => ({
      id: parent.id + "/s" + sc.variablesReference,
      depth: parent.depth + 1,
      kind: "scope",
      // 原始名留着：`locals_summary`/内联值要按 `Locals` 找这个作用域（标签可能被翻译）
      raw_name: sc.name,
      // Data breakpoint持久化path的第一段
      path: [String(sc.name || "")],
      label: scope_label(sc.name),
      value: "",
      hint: sc.expensive ? L().expensive : "",
      ref: sc.variablesReference,
      expandable: true,
      expanded: false,
    }));
}

function more_node(parent, ref, start) {
  return {
    id: parent.id + "/more@" + start,
    depth: parent.depth + 1,
    label: `… more (start=${start}, press l to load)`,
    value: "",
    more: { ref, start },
    parent_node: parent,
    expandable: true, // 按 l/Enter 触发"拉下一页"（expand_node 里的 more 分支）
  };
}

function expand_node(node, auto_depth) {
  if (!node || !node.expandable) return;
  if (node.loaded) {
    if (!node.expanded) {
      node.expanded = true;
      refresh_visible(node);
    }
    return;
  }
  const cached = T.cache[node.id];
  if (cached) {
    node.children = cached;
    node.loaded = true;
    node.expanded = true;
    refresh_visible(node);
    return;
  }
  // 帧节点（`frame` 有值、`ref` 没有）展开的是**作用域**，不是 variables ——
  // 以前这里直接 `variables(node.ref)` 会抛 `'reference' is required`（面板上表现为 onKey 出错）。
  let request;
  // 「更多…」节点：拉**下一页**变量并追加（`start` = 已有条数）
  if (node.more) {
    const { ref, start } = node.more;
    helix.dap
      .variables(ref, undefined, start, var_page())
      .then((vars) => {
        const parent = node.parent_node;
        if (!parent) return;
        // **去重**：adapter 若忽略 `start`（老version/不支持的实现）会返回同一页 ⇒
        // 不能把它当"还有更多"一路追加（否则树里堆重复项）。
        const seen = new Set((parent.children || []).map((c) => c.name || c.label));
        const list = map_variables(vars || [], node).filter((c) => {
          const key = c.name || c.label;
          if (seen.has(key)) return false;
          seen.add(key);
          return true;
        });
        const pages = (parent.pages || 1) + 1;
        parent.pages = pages;
        parent.children = sort_var_nodes(
          (parent.children || []).filter((c) => c.id !== node.id).concat(list),
        );
        const full = (vars || []).length === var_page();
        if (list.length === 0) {
          // 一页里全是重复 ⇒ 这个 adapter 不认分页，别再加"更多"
          parent.children.push({
            id: parent.id + "/more-end",
            depth: parent.depth + 1,
            label: "… (adapter does not support paging; reached the last available page)",
            value: "",
          });
        } else if (full && pages < var_max_pages()) {
          parent.children.push(more_node(parent, ref, start + var_page()));
        }
        parent.loaded = true;
        T.cache[parent.id] = parent.children;
        refresh_visible(parent);
        apply_inline_values();
      })
      .catch((e) => {
        node.label = "!! " + err_msg(e);
        node.error = true;
      });
    return;
  }
  // 会话节点（非当前会话）：拉它的栈帧列表（不带 scopes —— 切过去才需要变量）
  if (node.session && node.session !== (T.ctx && T.ctx.id)) {
    const tid = node.thread;
    if (tid === null || tid === undefined) {
      node.expandable = false;
      return;
    }
    helix.dap
      .stack_frames(tid, node.session)
      .then((frames) => {
        node.children = (frames || []).map((f) => ({
          id: `s${node.session}/f${f.id}`,
          depth: node.depth + 1,
          label: `${f.name}  ${short_path(f.source)}:${f.line + 1}`,
          value: "",
          session: node.session,
          expandable: false,
        }));
        node.loaded = true;
        node.expanded = true;
        refresh_visible(node);
      })
      .catch((e) => {
        node.children = [
          { id: node.id + "/err", depth: node.depth + 1, label: "!! " + err_msg(e), value: "", error: true },
        ];
        node.loaded = true;
        node.expanded = true;
        refresh_visible(node);
      });
    return;
  }
  if (node.ref !== undefined && node.ref !== null) {
    request = helix.dap.variables(node.ref, undefined, 0, var_page()).then((vars) => {
      const list = map_variables(vars || [], node);
      node.pages = 1;
      // 展开后**真的是空的** ⇒ 标一下（Globals/Registers 经常空；别让人以为还在加载）
      node.hint = (vars || []).length === 0 ? L().empty : "";
      // 分页：拿满一页 ⇒ 可能还有（adapter 只在支持分页时按 start/count 回）
      if ((vars || []).length === var_page() && node.pages < var_max_pages()) {
        list.push(more_node(node, node.ref, var_page()));
      }
      return list;
    });
  } else if (node.frame !== undefined && node.frame !== null) {
    request = helix.dap.scopes(node.frame).then((scopes) => map_scopes(scopes, node));
  } else {
    node.expandable = false;
    node.loading = false;
    return;
  }
  node.loading = true;
  request
    .then((children) => {
      node.children = children;
      T.cache[node.id] = node.children;
      node.loaded = true;
      node.expanded = true;
      node.loading = false;
      refresh_visible(node);
      if (node.expand_branch_after_load) {
        delete node.expand_branch_after_load;
        expand_loaded_tree(node);
        refresh_visible(node);
      }
      // 变量进缓存 ⇒ 行尾内联值可能变了（`a=2 b=3`），立刻重画
      apply_inline_values();
      if (auto_depth > 0) {
        // 自动展开只跟"真变量/作用域"，**不要**顺手把「… 更多」也点了（会把整棵树拉满）
        const first = node.children.find((c) => c.expandable && !c.more);
        if (first) expand_node(first, auto_depth - 1);
      }
    })
    .catch((e) => {
      node.loading = false;
      node.children = [
        { id: node.id + "/err", depth: node.depth + 1, label: "!! " + err_msg(e), value: "", error: true },
      ];
      node.loaded = true;
      node.expanded = true;
      refresh_visible(node);
    });
}

    return { reset_tree, load_roots, map_scopes, expand_node };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
