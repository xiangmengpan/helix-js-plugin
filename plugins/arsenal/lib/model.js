// arsenal 纯数据模型（行排序/过滤/状态/动作/批量计划）；由入口 helix.load('./lib/model.js') 加载。
'use strict';

const LAYERS = {
  main: "arsenal",
  menu: "arsenal-menu",
  input: "arsenal-input",
  info: "arsenal-info",
  confirm: "arsenal-confirm",
  help: "arsenal-help",
};
const KINDS = ["all", "lsp", "dap", "linter", "formatter", "installed", "local"];
const KIND_COMPACT = { linter: "lint", formatter: "fmt", installed: "inst" };

function row_rank(r) {
  if (r.installed && !r.local && r.upgradable) return 0;
  if (r.installed && !r.local) return 1;
  if (r.local) return 2;
  if (r.installable) return 3;
  return 4;
}

function sort_rows(rows) {
  return (rows || [])
    .map((r, i) => ({ r, i }))
    .sort((a, b) => row_rank(a.r) - row_rank(b.r) || a.i - b.i)
    .map((x) => x.r);
}

function filter_visible(rows, kind, query) {
  const f = String(query === undefined || query === null ? "" : query).toLowerCase();
  const filtered = rows.filter((r) => {
    if (kind === "installed" && !r.installed) return false;
    if (kind === "local" && !r.local) return false;
    if (kind !== "all" && kind !== "installed" && kind !== "local" && r.kind !== kind)
      return false;
    if (!f) return true;
    return (r.name + " " + (r.bin || "") + " " + (r.languages || []).join(" ") + " " + (r.description || ""))
      .toLowerCase()
      .includes(f);
  });
  return sort_rows(filtered);
}

function status_text(r, row_busy) {
  const busy = row_busy[r.name];
  if (busy) {
    if (busy.pct != null) {
      const n = Math.max(0, Math.min(8, Math.round(busy.pct / 12.5)));
      return "█".repeat(n) + "░".repeat(8 - n) + " " + busy.pct + "%";
    }
    return (busy.phase || "…").replace(/^\[\d+\/\d+\]\s*/, "");
  }
  // 缺前置工具链先于"可装 –"显示：否则用户点了才失败（mason 的 prerequisite）
  const need = r.missing_requires || [];
  if (!r.installed && need.length) return "needs " + need.join("/");
  if (r.installed && r.local) return r.version ? "local " + r.version : "local";
  if (r.installed) return (r.upgradable ? "▲ " : "✓ ") + (r.version || "");
  if (r.installable) return "–";
  return "no source";
}

function status_style(r, row_busy) {
  if (row_busy[r.name]) return "ui.text.focus";
  const need = r.missing_requires || [];
  if (!r.installed && need.length) return "warning";
  if (r.installed && r.local) return "ui.text.inactive";
  if (r.installed && r.upgradable) return "warning";
  if (r.installed) return "ui.text";
  return "ui.virtual";
}

function row_actions(r) {
  const acts = [];
  if (r.installed && r.local) acts.push({ op: "unmanage", label: "unmanage" });
  else if (r.installed && !r.local) {
    acts.push({ op: "update", label: "update" });
    acts.push({ op: "remove", label: "remove" });
  } else if (r.installable) acts.push({ op: "install", label: "install" });
  return acts;
}

function menu_actions(r, marks) {
  const acts = [];
  if (marks.size) {
    acts.push({ op: "batch", label: "batch install/update (" + marks.size + ")" });
    acts.push({ op: "unmark", label: "unmark all" });
  }
  if (!r) return acts;
  if (r.installed && r.local) {
    acts.push({ op: "info", label: "info" });
    acts.push({ op: "doctor", label: "doctor" });
    acts.push({ op: "log", label: "log" });
    acts.push({ op: "copy", label: "copy path" });
    acts.push({ op: "unmanage", label: "unmanage" });
  } else if (r.installed) {
    acts.push({ op: "update", label: "update" });
    acts.push({ op: "info", label: "info" });
    if (r.needs_version) acts.push({ op: "version", label: "version…" });
    acts.push({ op: "remove", label: "remove" });
    acts.push({ op: "doctor", label: "doctor" });
    acts.push({ op: "log", label: "log" });
    acts.push({ op: "copy", label: "copy path" });
  } else if (r.installable) {
    acts.push({ op: "install", label: "install" });
    acts.push({ op: "info", label: "info" });
    if (r.needs_version) acts.push({ op: "version", label: "version…" });
    acts.push({ op: "copy", label: "copy name" });
  } else {
    acts.push({ op: "info", label: "info" });
    acts.push({ op: "copy", label: "copy name" });
  }
  acts.push({ op: "toggle_mark", label: marks.has(r.name) ? "unmark" : "mark" });
  return acts;
}

function plan_batch(rows, marks, visibleNames, vinputs) {
  const items = [];
  const skipped = { hidden: [], local: [], noSource: [], needsVersion: [] };
  const seen = new Set();
  for (const name of marks) {
    if (seen.has(name)) continue;
    seen.add(name);
    const r = rows.find((x) => x.name === name);
    if (!r) continue;
    if (visibleNames && !visibleNames.has(name)) {
      skipped.hidden.push(name);
      continue;
    }
    if (r.installed && r.local) {
      skipped.local.push(name); // 本机已有:既不能装也不能卸(batch 不做 unmanage)
      continue;
    }
    if (r.installed) {
      // 受管已装 → update。needs_version 的 update **恒需显式版本**(不读记忆,防锁死换版入口)
      if (r.needs_version) {
        skipped.needsVersion.push(name);
        continue;
      }
      items.push({ op: "update", name });
      continue;
    }
    if (!r.installable) {
      skipped.noSource.push(name);
      continue;
    }
    const version = r.needs_version ? (vinputs || {})[name] : undefined;
    if (r.needs_version && !version) {
      skipped.needsVersion.push(name); // 没有记忆就不猜版本
      continue;
    }
    items.push(version ? { op: "install", name, version } : { op: "install", name });
  }
  return { items, skipped };
}

const API = {
  LAYERS, KINDS, KIND_COMPACT,
  row_rank, sort_rows, filter_visible, status_text, status_style,
  row_actions, menu_actions, plan_batch,
};
if (typeof helix !== 'undefined' && helix.export) helix.export(API);
if (typeof module !== 'undefined' && module.exports) module.exports = API;
