// Declarative contract-v2 SDK prelude, prepended to worker/contract plugin scripts.
// Plugin scripts call definePlugin(spec) instead of imperative helix.* registration.

function _sdkOpenSurface(kind, callbacks) {
  if (typeof __helix_open_surface !== "function") {
    throw new Error("definePlugin: surface bridge unavailable");
  }
  return __helix_open_surface(kind, callbacks);
}

function _sdkToEl(node, plugin, instanceState) {
  if (node == null) throw new Error("definePlugin: render returned null/undefined");
  if (typeof node === "string") return helix.el("text", node, {});
  if (Array.isArray(node)) {
    return helix.el("col", node.map((child) => _sdkToEl(child, plugin, instanceState)), { gap: 0 });
  }
  const type = node.type || node.tag;
  const key = node.key || node.id;
  const wrap = (handler) => function (...args) {
    if (typeof handler !== "function") return undefined;
    const effects = handler(instanceState, ...args);
    if (effects) plugin.runEffects(effects);
    return effects;
  };
  if (type === "text") {
    return helix.el("text", String(node.text ?? ""), { style: node.style || null });
  }
  if (type === "row" || type === "col" || type === "box" || type === "scroll") {
    const children = (node.children || []).map((child) => _sdkToEl(child, plugin, instanceState));
    const props = {};
    for (const k of Object.keys(node)) {
      if (!["type", "tag", "key", "id", "children"].includes(k)) props[k] = node[k];
    }
    if (key) props.id = key;
    return helix.el(type, children, props);
  }
  if (type === "button") {
    return helix.el("button", String(node.label ?? ""), {
      id: key,
      disabled: node.disabled || false,
      onPress: wrap(node.onPress),
    });
  }
  if (type === "input") {
    const props = {};
    for (const k of Object.keys(node)) {
      if (!["type", "tag", "key", "id"].includes(k)) props[k] = node[k];
    }
    props.id = key;
    props.onChange = wrap(node.onChange);
    return helix.el("input", props);
  }
  throw new Error("definePlugin: unsupported node type " + type);
}

function _sdkTextWidth(text) {
  return helix.text && helix.text.width ? helix.text.width(String(text)) : String(text).length;
}
function _sdkTextTruncate(text, width) {
  return helix.text && helix.text.truncate
    ? helix.text.truncate(String(text), width)
    : String(text).slice(0, width);
}
function _sdkTextPad(text, width, opts) {
  if (helix.text && helix.text.pad) return helix.text.pad(String(text), width, opts || {});
  const s = String(text);
  const pad = Math.max(0, Number(width || 0) - _sdkTextWidth(s));
  return s + " ".repeat(pad);
}
function _sdkTextTailFit(text, width) {
  const chars = Array.from(String(text ?? ""));
  const total = chars.reduce((n, ch) => n + _sdkTextWidth(ch), 0);
  const drop = Math.max(0, total - Math.max(0, Number(width) || 0));
  let offset = 0;
  let start = 0;
  while (start < chars.length && offset < drop) {
    offset += _sdkTextWidth(chars[start]);
    start += 1;
  }
  return { text: chars.slice(start).join(""), offset };
}
function _sdkTextEllipsis(text, width) {
  const s = String(text ?? "");
  if (_sdkTextWidth(s) <= width) return s;
  return _sdkTextTruncate(s, Math.max(1, width - 1)) + "…";
}

function _sdkUi(plugin) {
  const el = (type, children, props) => plugin.el(type, children, props);
  const span = (text, style) => ({ text: String(text ?? ""), style: style ?? null });
  const text = (value, style) => el("text", [span(value, style)]);
  const box = (children, opts) => {
    const o = opts || {};
    return el("box", children, {
      border: o.border || "round",
      title: o.title || "",
      style: o.style ?? "ui.popup",
      width: o.width,
      height: o.height,
    });
  };
  const button = (id, label, onPress, opts) => {
    const o = opts || {};
    return el("button", label, {
      id,
      onPress,
      style: o.style ?? null,
      width: o.width,
      flex: o.flex,
    });
  };
  const row = (children, opts) =>
    el("row", children, { gap: (opts && opts.gap) || 0, flex: opts && opts.flex });
  const col = (children, opts) =>
    el("col", children, { gap: (opts && opts.gap) || 0, flex: opts && opts.flex });
  const list = (items, opts) => {
    const o = opts || {};
    const label = o.label || ((it) => String(it));
    const idOf = o.idOf || ((_, i) => "list-" + i);
    const prefix = o.prefix || "";
    const suffix = o.suffix || "";
    return col(
      (items || []).map((item, i) =>
        button(
          idOf(item, i),
          prefix + label(item, i) + suffix,
          () => o.onSelect && o.onSelect(item, i),
          { style: o.styleOf ? o.styleOf(item, i) : null },
        ),
      ),
      { gap: o.gap || 0 },
    );
  };
  const table = (rows, columns, opts) => {
    const o = opts || {};
    const sep = o.separator || "  ";
    const idOf = o.idOf || ((_, i) => "row-" + i);
    const cell = (r, c) => String((Array.isArray(r) ? r[c] : r[columns[c]]) ?? "");
    const header = el(
      "text",
      columns.map((c) => span(c, o.headerStyle || "ui.text.directory")),
    );
    const body = (rows || []).map((r, i) =>
      button(
        idOf(r, i),
        columns.map((_, c) => span(cell(r, c), o.cellStyle ?? null)),
        () => o.onSelect && o.onSelect(r, i),
      ),
    );
    return box([col([header].concat(body), { gap: o.gap || 0 })], {
      title: o.title || "",
      width: o.width,
      height: o.height,
      border: o.border || "round",
    });
  };
  const form = (fields, opts) => {
    const o = opts || {};
    const state = {};
    const rows = (fields || []).map((f) => {
      state[f.id] = f.value ?? "";
      return row(
        [
          text(f.label || f.id, o.labelStyle || null),
          el("input", {
            id: "form-" + f.id,
            value: state[f.id],
            width: f.width || o.inputWidth || 24,
            onChange: (v) => {
              state[f.id] = v;
              o.onChange && o.onChange(f.id, v);
            },
          }),
        ],
        { gap: 1 },
      );
    });
    rows.push(
      button(
        "form-submit",
        o.submitLabel || "Submit",
        () => o.onSubmit && o.onSubmit(Object.assign({}, state)),
        { style: o.submitStyle || null },
      ),
    );
    return box([col(rows, { gap: o.gap ?? 1 })], {
      title: o.title || "Form",
      width: o.width,
      height: o.height,
      border: o.border || "round",
    });
  };
  const tabs = (items, active, opts) => {
    const o = opts || {};
    const label = o.label || ((it) => String(it));
    const idOf = o.idOf || ((_, i) => "tab-" + i);
    return row(
      (items || []).map((item, i) =>
        button(
          idOf(item, i),
          " " + label(item, i) + " ",
          () => o.onSelect && o.onSelect(item, i),
          { style: i === active ? o.activeStyle || "ui.selection" : o.style || null },
        ),
      ),
      { gap: o.gap ?? 1 },
    );
  };
  return { span, text, button, row, col, box, list, table, form, tabs };
}

function definePlugin(spec) {
  if (!spec || typeof spec.name !== "string") {
    throw new Error("definePlugin: spec.name is required");
  }
  const surfaces = spec.surfaces || {};
  const pendingDefers = new Set();
  let disposed = false;
  function applyTemplate(kind, template) {
    if (template != null && typeof template !== "function" && typeof template !== "object") {
      throw new Error("definePlugin: template '" + kind + "' must be a function, object or null");
    }
    const def = template && typeof template === "object" ? template : null;
    const fn = def ? def.view : template;
    if (fn != null && typeof fn !== "function") {
      throw new Error("definePlugin: template '" + kind + "' view must be a function or null");
    }
    const view = typeof fn === "function" ? (ctx) => fn(ctx, plugin) : null;
    const register = typeof __helix_template === "function" ? __helix_template : null;
    if (!register) throw new Error("definePlugin: template bridge unavailable");
    switch (kind) {
      case "prompt":
        register("prompt", view);
        break;
      case "picker":
        register("picker", view);
        break;
      case "statusline": {
        const options =
          (def && def.options) ||
          (def && (def.replace !== undefined || def.zones !== undefined)
            ? { replace: def.replace, zones: def.zones }
            : {});
        register("statusline", view, options);
        break;
      }
      case "keymapHint":
        register("keymapHint", view);
        break;
      default:
        throw new Error("definePlugin: unknown template '" + kind + "'");
    }
  }

  const plugin = {
    name: spec.name,
    state: spec.state || {},
    handles: {},
    _handlesById: {},
    buffers() {
      return helix.buffer.list();
    },
    currentBuffer() {
      return helix.buffer.current();
    },
    cwd() {
      return helix.cwd();
    },
    diagnostics() {
      return helix.diagnostics();
    },
    layout() {
      return helix.layout ? helix.layout.get() : null;
    },
    viewport() {
      return helix.viewport ? helix.viewport() : null;
    },
    permissions() {
      return helix.permissions ? helix.permissions() : null;
    },
    procStats() {
      return helix.proc_stats ? helix.proc_stats() : undefined;
    },
    inputBadges() {
      return helix.input_badges ? helix.input_badges() : "";
    },
    dapSessions() {
      return helix.dap && helix.dap.sessions ? helix.dap.sessions() : [];
    },
    log(...args) {
      if (helix.log) helix.log(...args);
    },
    loadedPlugins() {
      return helix.loaded_plugins ? helix.loaded_plugins() : [];
    },
    manifests() {
      return helix.plugin && helix.plugin.manifests ? helix.plugin.manifests() : [];
    },
    commandList() {
      return helix.command && helix.command.list ? helix.command.list() : [];
    },
    reloadPlugins() {
      if (helix.reload_plugins) helix.reload_plugins();
    },
    hostPluginOps(names) {
      const saved = {};
      for (const name of names || []) {
        saved[name] = typeof helix.plugin === "function" ? helix.plugin[name] : undefined;
      }
      return saved;
    },
    setHostPluginOps(ops) {
      if (typeof helix.plugin !== "function") return;
      for (const name of Object.keys(ops || {})) helix.plugin[name] = ops[name];
    },
    restoreHostPluginOps(saved) {
      if (typeof helix.plugin !== "function") return;
      for (const name of Object.keys(saved || {})) {
        if (saved[name] === undefined) {
          try {
            delete helix.plugin[name];
          } catch (e) {
            /* ignore */
          }
        } else {
          helix.plugin[name] = saved[name];
        }
      }
    },
    quit() {
      if (helix.quit) helix.quit();
    },
    hasQuit() {
      return typeof helix.quit === "function";
    },
    configDir() {
      return helix.config_dir ? helix.config_dir() : null;
    },
    layoutList() {
      return helix.layout && helix.layout.list ? helix.layout.list() : [];
    },
    layoutLoad(name) {
      if (helix.layout && helix.layout.load) helix.layout.load(String(name));
    },
    setTemplate(kind, template) {
      applyTemplate(kind, template);
    },
    focusBuffer(id) {
      return helix.buffer && helix.buffer.focus ? helix.buffer.focus(id) : false;
    },
    documentSymbols() {
      return helix.lsp && helix.lsp.document_symbols
        ? helix.lsp.document_symbols()
        : Promise.resolve([]);
    },
    setCursor(row, col) {
      if (helix.set_cursor) helix.set_cursor(row, col);
    },
    statuslineSegment(name, ctx) {
      return helix.statusline_segment(String(name), ctx);
    },
    icons: {
      file: (name) => helix.icons.file(name),
      dir: (expanded) => helix.icons.dir(expanded),
      diagnostic: (severity) => helix.icons.diagnostic(severity),
      sys: (kind) => (helix.icons && helix.icons.sys ? helix.icons.sys(kind) : ""),
    },
    echo: (text) => helix.echo(String(text ?? "")),
    el: (type, children, props) => helix.el(type, children, props),
    dialog: {
      panel: (opts) => helix.dialog.panel(opts),
      select: (opts) => helix.dialog.select(opts),
    },
    server: {
      rows: (cb) => helix.server.rows(cb),
      task: (items, cb) => helix.server.task(items, cb),
      doctor: (name) => helix.server.doctor(String(name)),
      log: (name) => helix.server.log(String(name)),
    },
    popupExists: (id) => (helix.popup_exists ? helix.popup_exists(id) : true),
    setRegister: (text, register) => helix.set_register(String(text), register),
    openPopup: (callbacks) => _sdkOpenSurface("popup", callbacks),
    paneList() {
      return helix.pane && helix.pane.list ? helix.pane.list() : [];
    },
    paneModeKeymap() {
      return helix.pane_mode && helix.pane_mode.keymap ? helix.pane_mode.keymap() : null;
    },
    keyFrecency() {
      return helix.key_frecency ? helix.key_frecency() : null;
    },
    keymapActiveScope() {
      return helix.keymap && helix.keymap.active_scope ? helix.keymap.active_scope() : null;
    },
    keymapScopeEntries(scope) {
      return helix.keymap && helix.keymap.scope_entries
        ? helix.keymap.scope_entries(scope)
        : [];
    },
    openFile: (path, options) => helix.open_file(String(path), options || {}),
    closePanel: (id) => {
      if (helix.close_panel) helix.close_panel(id);
    },
    closePopup: (id) => {
      if (helix.close_popup) helix.close_popup(id);
    },
    focusEditor: () => {
      if (helix.pane && helix.pane.focus) helix.pane.focus(0);
    },
    pluginsDir: () => (helix.plugins_dir ? helix.plugins_dir() : null),
    config: () => (helix.get_config ? helix.get_config(spec.name) || {} : {}),
    revision: () => helix.revision(),
    commandArgs: () => (helix.command_args ? helix.command_args() : []),
    runCommand: (name, ctx) => helix.run_command(String(name), ctx),
    textWidth: (text) => _sdkTextWidth(text),
    textTruncate: (text, width) => _sdkTextTruncate(text, width),
    textPad: (text, width, opts) => _sdkTextPad(text, width, opts),
    textTailFit: (text, width) => _sdkTextTailFit(text, width),
    textEllipsis: (text, width) => _sdkTextEllipsis(text, width),
    defer: (fn, ms) => {
      const id = helix.defer ? helix.defer(fn, ms) : null;
      if (id != null) pendingDefers.add(id);
      return id;
    },
    cancelDefer: (id) => {
      pendingDefers.delete(id);
      if (helix.cancel_defer) helix.cancel_defer(id);
    },
    fuzzy: {
      session: (items) => helix.fuzzy.session(items),
      run: (id, query, options) => helix.fuzzy.run(id, query, options),
      drop: (id) => helix.fuzzy.drop(id),
    },
    picker: {
      define: (name, config) => {
        if (helix.picker && helix.picker.define) {
          helix.picker.define(String(name), config);
        }
      },
      run: (name) => {
        if (helix.picker && helix.picker.run) helix.picker.run(String(name));
      },
    },
    keymapHints: (scope) =>
      helix.keymap && helix.keymap.hints ? helix.keymap.hints(scope) : null,
    keymapResolve: (scope, key) =>
      helix.keymap && helix.keymap.resolve ? helix.keymap.resolve(scope, key) : undefined,
    path: {
      join: (...parts) => helix.path_join(...parts),
      parent: (path) => helix.path_parent(path),
      name: (path) => helix.path_name(path),
    },
    fs: {
      readDir: (dir) => helix.read_dir(dir),
      readTree: (root, options) => helix.read_tree(root, options),
      readFile: (path) => helix.read_file(path),
      writeFile: (path, content) => helix.write_file(path, content),
      mkdir: (path) => helix.mkdir_async(path),
      writePluginFile: (rel, content) => helix.write_plugin_file(rel, content),
      copyPluginFile: (src, rel) => helix.copy_plugin_file(src, rel),
      removePluginFile: (rel) => helix.remove_plugin_file(rel),
    },
    process: {
      run: (cmd) => helix.run(cmd),
      runAsync: (cmd) => helix.run_async(cmd),
      spawn: (options) => helix.spawn(options),
    },
    openTerminal(options) {
      return helix.open_terminal(options);
    },
    termList() {
      return helix.term_list ? helix.term_list() : [];
    },
    termClose(id) {
      if (helix.term_close) helix.term_close(id);
    },
    termSave(id, path) {
      if (helix.term_save) helix.term_save(id, path);
    },
    openSurface(key, options) {
      const def = surfaces[key];
      if (!def) throw new Error("definePlugin(" + spec.name + "): unknown surface '" + key + "'");
      const opts = Object.assign({}, def.options || {}, options || {});
      const instanceState = opts.state !== undefined ? opts.state : plugin.state;
      delete opts.state;
      let id = null;
      const render = (focus, ctx) =>
        _sdkToEl(
          def.render(instanceState, plugin, {
            focus: focus,
            width: ctx && ctx.width,
            height: ctx && ctx.height,
          }),
          plugin,
          instanceState,
        );
      const onKey = (key) => {
        const out = def.onInput ? def.onInput(key, instanceState, plugin) : "pass";
        if (out && typeof out === "object") {
          if (out.effects) plugin.runEffects(out.effects);
          const outcome = out.outcome || "pass";
          return outcome === "pass" ? "ignore" : outcome;
        }
        if (typeof out === "string") return out === "pass" ? "ignore" : out;
        return "ignore";
      };
      const onClose = () => {
        if (plugin.handles[key] && plugin.handles[key].id === id) {
          delete plugin.handles[key];
        }
        if (id !== null) delete plugin._handlesById[id];
        if (typeof def.onClose === "function") {
          const effects = def.onClose(instanceState, plugin);
          if (effects) plugin.runEffects(effects);
        }
      };
      const callbacks = Object.assign({}, opts, { render, onKey, onClose });
      const kind = def.kind || "panel";
      id = _sdkOpenSurface(kind === "popup" ? "popup" : "panel", callbacks);
      plugin.handles[key] = { id: id, kind: kind };
      plugin._handlesById[id] = { id: id, kind: kind, key: key };
      return id;
    },
    closeSurface(keyOrId) {
      const handle =
        typeof keyOrId === "number"
          ? plugin._handlesById[keyOrId]
          : keyOrId
            ? plugin.handles[keyOrId]
            : null;
      if (!handle) return;
      if (plugin.handles[handle.key || keyOrId]) {
        if (plugin.handles[handle.key || keyOrId].id === handle.id) {
          delete plugin.handles[handle.key || keyOrId];
        }
      }
      delete plugin._handlesById[handle.id];
      if (handle.kind === "popup") {
        if (helix.close_popup) helix.close_popup(handle.id);
      } else if (helix.close_panel) {
        helix.close_panel(handle.id);
      }
    },
    prompt(opts) {
      let value = opts && opts.value != null ? String(opts.value) : "";
      let popupId = null;
      let finished = false;
      const finish = (submitted) => {
        if (finished) return;
        finished = true;
        const current = popupId;
        popupId = null;
        if (current != null && helix.close_popup) helix.close_popup(current);
        const callback = submitted ? opts && opts.onSubmit : opts && opts.onCancel;
        if (typeof callback === "function") {
          const effects = callback(value, plugin.state, plugin);
          if (effects) plugin.runEffects(effects);
        }
      };
      const width = opts && opts.width ? opts.width : 60;
      popupId = _sdkOpenSurface("popup", {
        width: width,
        height: 3,
        position: "center",
        render: () =>
          helix.el("col", [
            helix.el("text", String((opts && opts.title) || "Input"), { style: "ui.virtual" }),
            helix.el("input", {
              id: "prompt-input",
              value: value,
              onChange: (v) => {
                value = String(v);
              },
              onKey: (k) => {
                if (k === "Enter") finish(true);
                else if (k === "Esc") finish(false);
              },
            }),
          ]),
        onKey: (key) => {
          const nm = key && key.name !== undefined ? String(key.name) : String(key);
          if (nm === "Enter") {
            finish(true);
            return "close";
          }
          if (nm === "Esc" || nm === "C-c") {
            finish(false);
            return "close";
          }
          return "handled";
        },
        onClose: () => {
          popupId = null;
          if (!finished) finish(false);
        },
      });
      return popupId;
    },
    confirm(opts) {
      let popupId = null;
      let finished = false;
      const finish = (accepted) => {
        if (finished) return;
        finished = true;
        const current = popupId;
        popupId = null;
        if (current != null && helix.close_popup) helix.close_popup(current);
        const callback = accepted
          ? opts && opts.onConfirm
          : opts && opts.onCancel;
        if (typeof callback === "function") {
          const effects = callback(plugin.state, plugin);
          if (effects) plugin.runEffects(effects);
        }
      };
      const message = String((opts && (opts.message || opts.title)) || "Confirm?");
      popupId = _sdkOpenSurface("popup", {
        width: (opts && opts.width) || 50,
        height: 3,
        position: "center",
        render: () => [message, "y 确认 · n/Esc 取消"],
        onKey: (key) => {
          const nm = key && key.name !== undefined ? String(key.name) : String(key);
          if (nm === "y" || nm === "Y" || nm === "Enter") {
            finish(true);
            return "close";
          }
          if (nm === "n" || nm === "N" || nm === "Esc" || nm === "C-c") {
            finish(false);
            return "close";
          }
          return "handled";
        },
        onClose: () => {
          popupId = null;
          if (!finished) finish(false);
        },
      });
      return popupId;
    },
    runEffects(effects) {
      const list = Array.isArray(effects) ? effects : [effects];
      for (const effect of list) {
        // Commands may return a boolean/void as legacy control value; only
        // object effects carry side effects.
        if (!effect || typeof effect !== "object") continue;
        switch (effect.type) {
          case "echo":
            helix.echo(String(effect.text ?? ""));
            break;
          case "open_file": {
            const opts = { row: effect.row, col: effect.col };
            if (effect.scratch) opts.scratch = true;
            helix.open_file(String(effect.path), opts);
            break;
          }
          case "runtime_file": {
            const path = helix.runtime_path(String(effect.name));
            if (!path) {
              helix.echo(effect.missing || ("找不到 runtime/" + effect.name));
              break;
            }
            helix.open_file(path, { scratch: effect.scratch !== false });
            break;
          }
          case "run_command":
            if (effect.native) {
              helix.cmd(String(effect.name), effect.args);
            } else {
              helix.run_command(String(effect.name), effect.ctx);
            }
            break;
          case "open_surface":
            plugin.openSurface(String(effect.key), effect.options);
            break;
          case "close_surface":
            plugin.closeSurface(effect.key);
            break;
          case "log":
            helix.log(effect.level || "info", String(effect.text ?? ""));
            break;
          default:
            throw new Error("definePlugin: unknown effect type " + effect.type);
        }
      }
    },
  };
  if (spec.settings && typeof helix.define_config === "function") {
    helix.define_config(spec.name, spec.settings);
  }
  const commands = spec.commands || {};
  for (const name of Object.keys(commands)) {
    const entry = commands[name];
    const run = typeof entry === "function" ? entry : entry && entry.run;
    const doc = typeof entry === "object" && entry ? entry.doc : undefined;
    if (typeof run !== "function") throw new Error("definePlugin: command '" + name + "' has no run");
    helix.register_command(
      name,
      (ctx) => {
        const effects = run(plugin.state, ctx, plugin);
        if (effects) plugin.runEffects(effects);
      },
      doc,
    );
  }
  const events = spec.events || {};
  for (const name of Object.keys(events)) {
    const run = events[name];
    helix.on(name, (...args) => {
      const effects = run(plugin.state, ...args);
      if (effects) plugin.runEffects(effects);
    });
  }
  for (const provider of spec.contentProviders || []) {
    if (helix.content && helix.content.register_provider) {
      helix.content.register_provider(Object.assign({}, provider));
    }
  }
  for (const [scopeName, scopeSpec] of Object.entries(spec.keymapScopes || {})) {
    if (helix.keymap && helix.keymap.scope) {
      helix.keymap.scope(scopeName, scopeSpec);
    }
  }
  for (const [kind, template] of Object.entries(spec.templates || {})) {
    applyTemplate(kind, template);
  }
  const disposeInstance = () => {
    if (disposed) return;
    disposed = true;
    for (const id of pendingDefers) {
      if (helix.cancel_defer) helix.cancel_defer(id);
    }
    pendingDefers.clear();
    plugin.handles = {};
    plugin._handlesById = {};
    if (typeof spec.onUnload === "function") {
      const effects = spec.onUnload(plugin.state, plugin);
      if (effects) plugin.runEffects(effects);
    }
  };
  plugin.dispose = disposeInstance;
  if (typeof helix.plugin === "function") {
    const meta = {};
    if (typeof spec.onUnload === "function") meta.onUnload = disposeInstance;
    if (spec.permissions) meta.permissions = spec.permissions;
    if (spec.deps) meta.deps = spec.deps;
    const commandNames = Object.keys(commands);
    const eventNames = Object.keys(events);
    if (commandNames.length || eventNames.length) {
      meta.contributes = { commands: commandNames, events: eventNames };
    }
    helix.plugin(spec.name, meta);
  }
  plugin.ui = _sdkUi(plugin);
  if (spec.exports && typeof helix.export === "function") {
    helix.export(spec.exports);
  }
  return plugin;
}
