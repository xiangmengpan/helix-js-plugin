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
        echo: (m) => helix.echo && helix.echo(String(m ?? '')),
        keymapResolve: (scope, key) => resolveScope(scopes, scope, key),
      },
      textMethods(helix),
    );
    const plugin = o.plugin ? o.plugin(spec, base, helix) || base : base;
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
