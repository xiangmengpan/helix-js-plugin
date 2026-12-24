'use strict';

// Shared node-side host helpers for built-in plugin tests. Tests still provide
// their own `global.helix` surface for the APIs under test; this module owns the
// repeated `definePlugin` wiring, shared text helpers, and keymap scope lookup.
const sharedText = require('./text.js');

function resolveScope(scopes, scope, key) {
  const def = scopes && scopes[scope];
  if (!def || !def.keys) return null;
  const nm = key && key.name !== undefined ? String(key.name) : String(key);
  const mods = [];
  if (key && key.ctrl) mods.push('C');
  if (key && key.shift) mods.push('S');
  if (key && key.alt) mods.push('A');
  const candidates = [];
  if (mods.length) candidates.push(mods.join('-') + '-' + nm);
  candidates.push(nm);
  if (nm === 'Esc') candidates.push('esc');
  if (nm === '?') candidates.push('?');
  for (const cand of candidates) {
    if (Object.prototype.hasOwnProperty.call(def.keys, cand)) {
      const entry = def.keys[cand];
      return typeof entry === 'string' ? { action: entry } : entry;
    }
  }
  return null;
}

function textMethods(helix) {
  const h = helix || global.helix || {};
  const htext = h.text || {};
  return {
    textWidth: (s) => (htext.width ? htext.width(String(s)) : sharedText.width(s)),
    textTruncate: (s, w) =>
      htext.truncate ? htext.truncate(String(s), w) : sharedText.truncate(s, w),
    textPad: (s, w, o) =>
      htext.pad ? htext.pad(String(s), w, o) : sharedText.pad(s, w),
    textTailFit: (s, w) => sharedText.tailFit(s, w),
    textEllipsis: (s, w) => sharedText.ellipsis(s, w),
  };
}

function uiMethods(helix) {
  const h = helix || global.helix || {};
  const el = (type, children, props) => (h.el ? h.el(type, children, props) : { type, children, props });
  const span = (text, style) => ({ text: String(text ?? ''), style: style ?? null });
  const box = (children, opts) => {
    const o = opts || {};
    return el('box', children, {
      border: o.border || 'round',
      title: o.title || '',
      style: o.style ?? 'ui.popup',
      width: o.width,
      height: o.height,
    });
  };
  const button = (id, label, onPress, opts) => {
    const o = opts || {};
    return el('button', label, {
      id,
      onPress,
      style: o.style ?? null,
      width: o.width,
      flex: o.flex,
    });
  };
  const row = (children, opts) =>
    el('row', children, { gap: (opts && opts.gap) || 0, flex: opts && opts.flex });
  const col = (children, opts) =>
    el('col', children, { gap: (opts && opts.gap) || 0, flex: opts && opts.flex });
  const list = (items, opts) => {
    const o = opts || {};
    const label = o.label || ((it) => String(it));
    const idOf = o.idOf || ((_, i) => 'list-' + i);
    return col(
      (items || []).map((item, i) =>
        button(
          idOf(item, i),
          (o.prefix || '') + label(item, i) + (o.suffix || ''),
          () => o.onSelect && o.onSelect(item, i),
          { style: o.styleOf ? o.styleOf(item, i) : null },
        ),
      ),
      { gap: o.gap || 0 },
    );
  };
  const table = (rows, columns, opts) => {
    const o = opts || {};
    const idOf = o.idOf || ((_, i) => 'row-' + i);
    const cell = (r, c) => String((Array.isArray(r) ? r[c] : r[columns[c]]) ?? '');
    const header = el(
      'text',
      columns.map((c) => span(c, o.headerStyle || 'ui.text.directory')),
    );
    const body = (rows || []).map((r, i) =>
      button(
        idOf(r, i),
        columns.map((_, c) => span(cell(r, c), o.cellStyle ?? null)),
        () => o.onSelect && o.onSelect(r, i),
      ),
    );
    return box([col([header].concat(body), { gap: o.gap || 0 })], {
      title: o.title || '',
      width: o.width,
      height: o.height,
      border: o.border || 'round',
    });
  };
  const form = (fields, opts) => {
    const o = opts || {};
    const state = {};
    const rows = (fields || []).map((f) => {
      state[f.id] = f.value ?? '';
      return row(
        [
          el('text', [span(f.label || f.id, o.labelStyle || null)]),
          el('input', {
            id: 'form-' + f.id,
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
        'form-submit',
        o.submitLabel || 'Submit',
        () => o.onSubmit && o.onSubmit(Object.assign({}, state)),
        { style: o.submitStyle || null },
      ),
    );
    return box([col(rows, { gap: o.gap ?? 1 })], {
      title: o.title || 'Form',
      width: o.width,
      height: o.height,
      border: o.border || 'round',
    });
  };
  const tabs = (items, active, opts) => {
    const o = opts || {};
    const label = o.label || ((it) => String(it));
    const idOf = o.idOf || ((_, i) => 'tab-' + i);
    return row(
      (items || []).map((item, i) =>
        button(
          idOf(item, i),
          ' ' + label(item, i) + ' ',
          () => o.onSelect && o.onSelect(item, i),
          { style: i === active ? o.activeStyle || 'ui.selection' : o.style || null },
        ),
      ),
      { gap: o.gap ?? 1 },
    );
  };
  return { span, text: (v, style) => el('text', [span(v, style)]), button, row, col, box, list, table, form, tabs };
}

function createDefinePlugin(options) {
  const o = options || {};
  let scopes = {};
  const definePlugin = (spec) => {
    const helix = (o.helix ? o.helix() : global.helix) || {};
    scopes = spec.keymapScopes || {};
    if (o.onScopes) o.onScopes(scopes, spec);
    if (spec.settings && helix.define_config) helix.define_config(spec.name, spec.settings);
    if ((spec.onUnload || spec.permissions || spec.deps) && helix.plugin) {
      const meta = {};
      if (spec.onUnload) meta.onUnload = spec.onUnload;
      if (spec.permissions) meta.permissions = spec.permissions;
      if (spec.deps) meta.deps = spec.deps;
      helix.plugin(spec.name, meta);
    }
    const base = Object.assign(
      {
        state: spec.state || {},
        config: () => (helix.get_config ? helix.get_config(spec.name) : {}) || {},
        revision: () => (helix.revision ? helix.revision() : null) || {},
        echo: (m) => helix.echo && helix.echo(String(m ?? '')),
        keymapResolve: (scope, key) => resolveScope(scopes, scope, key),
        ui: uiMethods(helix),
      },
      textMethods(helix),
    );
    const plugin = o.plugin ? o.plugin(spec, base, helix) || base : base;
    const applyTemplate = (kind, template) => {
      const def = template && typeof template === 'object' ? template : null;
      const fn = def ? def.view : template;
      const view = typeof fn === 'function' ? (ctx) => fn(ctx, plugin) : null;
      if (kind === 'prompt') {
        if (plugin.setPromptRender) plugin.setPromptRender(view);
        else if (helix.set_prompt_render) helix.set_prompt_render(view);
      } else if (kind === 'picker') {
        if (plugin.setPickerRender) plugin.setPickerRender(view);
        else if (helix.set_picker_render) helix.set_picker_render(view);
      } else if (kind === 'statusline') {
        const options =
          (def && def.options) ||
          (def && (def.replace !== undefined || def.zones !== undefined)
            ? { replace: def.replace, zones: def.zones }
            : {});
        if (plugin.setStatusline) plugin.setStatusline(view, options);
        else if (helix.set_statusline) helix.set_statusline(view, options);
      } else if (kind === 'keymapHint') {
        if (plugin.setKeymapHint) plugin.setKeymapHint(view);
        else if (helix.set_keymap_hint) helix.set_keymap_hint(view);
      } else {
        throw new Error("definePlugin: unknown template '" + kind + "'");
      }
    };
    plugin.setTemplate = (kind, template) => applyTemplate(kind, template);
    for (const [kind, template] of Object.entries(spec.templates || {})) {
      applyTemplate(kind, template);
    }
    if (o.afterPlugin) o.afterPlugin(spec, plugin, helix, scopes);
    if (o.commands !== false) {
      for (const [name, entry] of Object.entries(spec.commands || {})) {
        const run = typeof entry === 'function' ? entry : entry.run;
        if (!helix.register_command) continue;
        if (o.registerCommand) {
          o.registerCommand(name, run, entry, plugin, helix);
        } else {
          helix.register_command(
            name,
            (...args) => run(plugin.state, ...args),
            entry && entry.doc,
          );
        }
      }
    }
    if (o.events !== false) {
      for (const [name, run] of Object.entries(spec.events || {})) {
        if (helix.on) helix.on(name, (...args) => run(plugin.state, ...args));
      }
    }
    if (spec.exports && helix.export) helix.export(spec.exports);
    return plugin;
  };
  definePlugin.resolveScope = resolveScope;
  return definePlugin;
}

module.exports = { resolveScope, textMethods, createDefinePlugin };
