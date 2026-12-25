// filetree 纯树/过滤/搜索结果逻辑（由入口 helix.load('./lib/tree.js') 加载）。
'use strict';

// 目录优先 + 名称升序（read_dir 已按名排序，这里只调整目录在前）
function sort_entries(entries) {
  return entries.slice().sort((a, b) => {
    if (a.is_dir !== b.is_dir) return a.is_dir ? -1 : 1;
    return a.name < b.name ? -1 : a.name > b.name ? 1 : 0;
  });
}

// 可见节点扁平化（深度优先；折叠目录的子节点不展开；隐藏文件按 show_hidden 过滤）
// 返回 [{ node, depth }]，root 的 children 在 depth 0
function visible_rows(node, show_hidden, depth, out, seen) {
  // seen:按 path 去重,防符号链接循环目录(指向祖先的链接)导致无限递归栈溢出
  seen = seen || new Set([node.path]);
  for (const c of node.children) {
    if (!show_hidden && c.name.startsWith(".")) continue;
    out.push({ node: c, depth });
    if (c.is_dir && c.expanded && !seen.has(c.path)) {
      seen.add(c.path);
      visible_rows(c, show_hidden, depth + 1, out, seen);
    }
  }
  return out;
}

// 从根构建一个目录节点（root 本身不渲染，children 即其内容）
function make_tree(root_path, entries) {
  return {
    name: helix.path_name(root_path) || root_path,
    path: root_path,
    is_dir: true,
    expanded: true,
    children: entries.map((e) => ({
      name: e.name,
      path: e.path,
      is_dir: e.is_dir,
      expanded: false,
      children: null, // 懒加载：首次展开时才 read_dir
    })),
  };
}

// file_path 相对 root 的路径组件链（"a/b/c" → ["a","b","c"]）；不在 root 下返回 null
function rel_parts(root, file_path) {
  if (file_path === root) return [];
  // 前缀也走 join：Windows 上直接 `root + "/"` 拼出来的前缀永远比真实路径多一个 `/`
  const prefix = helix.path_join(root, "");
  if (!file_path.startsWith(prefix)) return null;
  // 相对部分按**平台分隔符**切（`\` 或 `/`）
  return file_path.slice(prefix.length).split(/[\\/]/).filter(Boolean);
}

// 沿链查找节点（每个中间段必须是目录；找不到返回 null）
function find_node(node, parts) {
  let cur = node;
  for (const p of parts) {
    if (!cur.children) return null;
    const hit = cur.children.find((c) => c.name === p);
    if (!hit) return null;
    cur = hit;
  }
  return cur;
}

// 查找节点的父节点（同路径唯一；root 的父是 null）
function find_parent(node, target_path) {
  if (node.path === target_path) return null;
  for (const c of node.children || []) {
    if (c.path === target_path) return node;
    if (c.is_dir && c.children) {
      const p = find_parent(c, target_path);
      if (p) return p;
    }
  }
  return null;
}

// 收集全部已展开目录的路径（reload 后恢复用）
function collect_expanded(node, out) {
  for (const c of node.children || []) {
    if (c.is_dir && c.expanded) {
      out.push(c.path);
      collect_expanded(c, out);
    }
  }
  return out;
}

// ============================ 纯逻辑：搜索/过滤（不依赖 helix 状态，node 可测）============================

// 大小写不敏感的子序列匹配。命中返回 name 里的字符下标（供高亮），不匹配返回 null。
// 空 query 返回 null —— 调用方在 query 为空时根本不进过滤路径（等价 tree 视图）。
function match_name(name, query) {
  if (!query) return null;
  const q = String(query).toLowerCase();
  const low = String(name).toLowerCase();
  const hits = [];
  let qi = 0;
  for (let i = 0; i < low.length && qi < q.length; i++) {
    if (low[i] === q[qi]) {
      hits.push(i);
      qi++;
    }
  }
  return qi === q.length ? hits : null;
}

// 相对根的显示路径（统一用 `/` 显示；只用于匹配与展示，不参与文件系统操作）
function rel_display(root_path, path) {
  const parts = rel_parts(root_path, path);
  return parts ? parts.join("/") : String(path);
}

// 单个节点是否命中：query 含 `/` ⇒ 按相对路径做**子串**匹配（子序列在路径上假阳性太多）；
// 否则按名字做子序列匹配。返回命中下标（`[]` = 命中但不高亮），不命中返回 null。
function node_match(node, rel, query) {
  if (query.indexOf("/") >= 0) {
    return rel.toLowerCase().indexOf(query.toLowerCase()) >= 0 ? [] : null;
  }
  return match_name(node.name, query);
}

// 过滤视图：保留命中节点的**全部祖先**，`depth` 保持真实层级（缩进不塌，用户知道自己在哪）。
// 返回 `[{ node, depth, hit }]`：hit = 名字内的命中下标，`null` = 仅作为祖先保留（不高亮）。
// 树序 = `visible_rows` 序（不按 score 排）——`reload_tree`/`reveal` 都假设"行序 = 树序"。
// 只看**已加载**节点（`children === null` 的懒加载目录不看内部；补加载见 eager_load_once）。
function filter_rows(root, show_hidden, query) {
  if (!root || !query) return [];
  return match_tree(root, show_hidden, (node, rel) => node_match(node, rel, query));
}

// 诊断级别（纯逻辑）：`severity` 是核心给的**字符串**（"error"/"warning"/"info"/"hint"），
// 数组里取**最严重**的那一个。空数组 / 全是未知级别 → null。
const DIAG_RANK = { error: 1, warning: 2, info: 3, hint: 4 };

function worst_severity(diags) {
  let best = null;
  let bestRank = 99;
  for (const d of diags || []) {
    const sev = d && typeof d.severity === "string" ? d.severity.toLowerCase() : "";
    const r = DIAG_RANK[sev];
    if (r === undefined) continue;
    if (r < bestRank) {
      bestRank = r;
      best = sev;
    }
  }
  return best;
}

// `#E`/`#W`/`#I`/`#H` 谓词（纯逻辑）：`W` = warning **或更严重**，`H` = 任意级别
function diag_hit(entry, code) {
  if (!entry) return false;
  const want = { E: 1, W: 2, I: 3, H: 4 }[String(code || "").toUpperCase()];
  const have = DIAG_RANK[entry.severity];
  return want !== undefined && have !== undefined && have <= want;
}

// 文件行右缘标记（纯逻辑）：`●` 当前文件 · `·` 已打开但非当前 · null 未打开。
// 为什么要区分：`●` 之前只标"当前"，切走之后面板就再没有任何线索告诉你"哪些文件还开着"。
function opened_marker(path, current, opened) {
  if (!path) return null;
  // `opened` 还没播种时退化成老行为（只看 current），别让面板开局一个标记都没有
  const has = opened && typeof opened.has === "function";
  const is_open = !has || opened.has(path);
  if (path === current && is_open) return { ch: "●", style: "ui.text.focus" };
  // `current` 只在 buffer-open 更新 ⇒ 关掉当前 buffer 后它会陈旧；用 opened 兜一层，
  // 免得给已经不在缓冲区里的文件画 `●`（真·当前文档要等下一次 buffer-open 才纠正）
  if (has && opened.has(path)) return { ch: "·", style: "ui.virtual" };
  return null;
}

// 把命中下标切成连续段（纯逻辑，渲染层再决定样式）：`[{ text, hit }]`
function highlight_segments(name, hits) {
  if (!hits || hits.length === 0) return [{ text: name, hit: false }];
  const set = new Set(hits);
  const out = [];
  for (let i = 0; i < name.length; i++) {
    const hit = set.has(i);
    const last = out[out.length - 1];
    if (last && last.hit === hit) last.text += name[i];
    else out.push({ text: name[i], hit });
  }
  return out;
}

// 内容搜索的高亮：query 的**每一次字面出现**都标上（大小写不敏感，重叠不走回头路）
const LITERAL_HITS_MAX = 400; // 一行里的高亮下标上限（防止超长行/超短 query 把数组撑爆）
function literal_hits(text, query) {
  if (!text || !query) return null;
  const low = String(text).toLowerCase();
  const q = String(query).toLowerCase();
  if (!q.length) return null;
  const hits = [];
  let i = low.indexOf(q);
  while (i >= 0 && hits.length < LITERAL_HITS_MAX) {
    for (let k = 0; k < q.length && hits.length < LITERAL_HITS_MAX; k++) hits.push(i + k);
    i = low.indexOf(q, i + q.length);
  }
  return hits.length ? hits : null;
}

// ============================ 纯逻辑：过滤表达式（DSL）/ 通用过滤遍历 / git 状态 ============================

// `run_async` 失败消息的形态是 `exit <code>: <stderr>`。
// **只有 exit 1** 才是"rg 没找到匹配"（常规退出，不是错误）；写成 `/^exit 1/` 会前缀命中
// `exit 1xx` —— 例如没装 rg 时退出码 127 ⇒ 被当成"没有匹配"，于是**静默返回空列表、降级分支也
// 不走**（2026-11-04 CI 实测：GitHub runner 上没有 rg，全库列表恒为 0 项）。
function is_no_match(err) {
  const msg = String((err && err.message) || err);
  return /^exit 1(:|\s|$)/.test(msg);
}

// 小 glob → 正则：`**` 跨目录（含零层）、`*` 不跨 `/`、`?` 单字符、`[...]` 透传、其余字面量
function glob_to_regex(pat) {
  let re = "";
  for (let i = 0; i < pat.length; i++) {
    const c = pat[i];
    if (c === "*") {
      if (pat[i + 1] === "*") {
        i++;
        if (pat[i + 1] === "/") {
          i++;
          re += "(?:.*/)?"; // `src/**/a.rs` 也要能命中 `src/a.rs`
        } else {
          re += ".*";
        }
      } else {
        re += "[^/]*";
      }
    } else if (c === "?") {
      re += "[^/]";
    } else if (c === "[") {
      const j = pat.indexOf("]", i + 1);
      if (j > i) {
        re += pat.slice(i, j + 1);
        i = j;
      } else {
        re += "\\[";
      }
    } else {
      re += c.replace(/[.+^${}()|\\]/g, "\\$&");
    }
  }
  try {
    return new RegExp("^" + re + "$", "i");
  } catch (_) {
    // Malformed character classes never match instead of throwing from input handling.
    return /$^/;
  }
}

// 过滤表达式 → 编译结果（`null` = 空表达式 = 不过滤）。词以空格分隔，**全部**命中才算命中；
// 单个词前缀 `!` = 排除。三种词形态：
//   `*.rs` / `src/**` / `test_?.js`  glob（不含 `/` → 比 basename；含 `/` → 比相对路径）
//   `#M` `#A` `#D` `#?`              git 状态谓词（需 `[plugins.filetree] git_status = true`）
//   其它                             相对路径上的子串（大小写不敏感）
function compile_filter(expr) {
  const text = String(expr || "").trim();
  if (!text) return null;
  const items = [];
  for (const raw of text.split(/\s+/)) {
    if (!raw) continue;
    const negate = raw[0] === "!";
    const body = negate ? raw.slice(1) : raw;
    if (!body) continue;
    if (body[0] === "#") {
      const code = body.slice(1).toUpperCase();
      // `#E/#W/#I/#H` 是诊断谓词，其余（M/A/D/R/?）是 git 状态谓词
      const kind = /^[EWIH]$/.test(code) ? "diag" : "git";
      items.push({ negate, kind, code });
    } else if (/[*?[]/.test(body)) {
      items.push({ negate, kind: "glob", re: glob_to_regex(body), path_mode: body.indexOf("/") >= 0 });
    } else {
      items.push({ negate, kind: "substr", text: body.toLowerCase() });
    }
  }
  return items.length ? { items, expr: text } : null;
}

// 单个节点是否过得了这个表达式（纯逻辑；git 是 Map<绝对路径, 单字母>，没有就传 null）
function dsl_hit(flt, node, rel, git, diag) {
  if (!flt) return true;
  for (const it of flt.items) {
    let m;
    if (it.kind === "git") {
      const code = git ? git.get(node.path) : undefined;
      m = !!code && (it.code === "?" ? code === "?" : code === it.code);
    } else if (it.kind === "diag") {
      m = diag_hit(diag ? diag.get(node.path) : null, it.code);
    } else if (it.kind === "glob") {
      m = it.re.test(it.path_mode ? rel : basename_of(rel));
    } else {
      m = rel.toLowerCase().indexOf(it.text) >= 0;
    }
    if (it.negate ? m : !m) return false;
  }
  return true;
}

// 相对路径的最后一段（只用于 DSL 的 basename 匹配；不做路径运算）
function basename_of(rel) {
  const parts = String(rel).split("/");
  return parts[parts.length - 1] || "";
}

// 纯逻辑：过滤视图的通用实现。`pred(node, rel)` 命中返回 **命中下标数组**（`[]` = 命中不高亮），
// 不命中返回 `null`。命中节点的**全部祖先**一并保留，`depth` 保持真实层级（缩进不塌）。
// 只看**已加载**的节点（懒加载目录的内部由 eager_load_once 补）。
function match_tree(root, show_hidden, pred) {
  const out = [];
  if (!root) return out;
  const walk = (node, depth) => {
    let any = false;
    for (const c of node.children || []) {
      if (!show_hidden && c.name.startsWith(".")) continue;
      const hit = pred(c, rel_display(root.path, c.path));
      const at = out.length;
      if (hit) {
        out.push({ node: c, depth, hit });
        any = true;
      }
      const sub = walk(c, depth + 1);
      if (sub && !hit) out.splice(at, 0, { node: c, depth, hit: null });
      if (sub) any = true;
    }
    return any;
  };
  walk(root, 0);
  return out;
}

// 纯逻辑：`git status --porcelain -z` 的输出 → Map<绝对路径, 单字母>
// `-z`：NUL 分隔、路径不转义（含空格/中文都原样）；重命名/复制占**两段**（新路径 + 原路径）
function parse_git_status(out, root) {
  const map = new Map();
  const parts = String(out).split("\0");
  for (let i = 0; i < parts.length; i++) {
    const e = parts[i];
    if (e.length < 4) continue;
    const x = e[0];
    const y = e[1];
    map.set(helix.path_join(root, e.slice(3)), git_letter(x, y));
    if (x === "R" || x === "C" || y === "R" || y === "C") i++; // 跳过原路径
  }
  return map;
}

// XY 两列 → 一个字母（`?` 未跟踪优先；其次 D/A/R，其余都算 M）
function git_letter(x, y) {
  if (x === "?" || y === "?") return "?";
  if (x === "D" || y === "D") return "D";
  if (x === "A" || y === "A") return "A";
  if (x === "R" || y === "R") return "R";
  return "M";
}

// 纯逻辑：`rg --json` 的输出 → 分组 `[{ path, rel, matches: [{ line, text }] }]`
// - `line` 是 **0 起始**（与 `openFile({row})` 同口径）；rg 给的是 1 起始，这里减 1
// - 只认 `type: "match"` 事件（`begin`/`end`/`summary`/`context` 全跳过）
// - 不用 `path:line:text` 的 `split(":")`：Windows 上 `C:\\repo\\a.rs:12:x` 会被切错
//   （`plugins/picker/plugin.js` 的 to_abs 已避开这个写法，Unix / Windows 都对）
function grep_groups(raw, root, limits) {
  const max_files = (limits && limits.files) || 500;
  const max_matches = (limits && limits.matches) || 2000;
  const per_file = (limits && limits.per_file) || 20;
  const groups = [];
  const by_path = new Map();
  let total = 0;
  for (const line of String(raw).split("\n")) {
    if (!line.trim()) continue;
    let ev;
    try {
      ev = JSON.parse(line);
    } catch (e) {
      continue; // 非 JSON 行不该出现（--json 保证），出现了也不该弄死整个搜索
    }
    if (!ev || ev.type !== "match" || !ev.data) continue;
    const d = ev.data;
    const path = d.path && d.path.text;
    if (!path) continue; // 非 UTF-8 路径只有 bytes 形式 ⇒ 跳过（宁缺不编）
    const text = String((d.lines && d.lines.text) || "").replace(/\r?\n$/, "");
    const ln = typeof d.line_number === "number" ? d.line_number - 1 : 0;
    let g = by_path.get(path);
    if (!g) {
      if (groups.length >= max_files || total >= max_matches) break;
      g = { path, rel: rel_display(root, path), matches: [] };
      by_path.set(path, g);
      groups.push(g);
    }
    if (g.matches.length >= per_file) continue;
    if (total >= max_matches) break;
    g.matches.push({ line: ln, text });
    total++;
  }
  return groups;
}

// shell 单引号转义
// 平台识别：核心给的 join 用的是**本平台**分隔符，据此判 Windows（比猜 USERPROFILE 可靠）
const IS_WINDOWS = helix.path_join("a", "b").includes("\\");

// shell 引号：POSIX 单引号 vs cmd 双引号（cmd 不认单引号，这是"换个平台就炸"的典型）
function shq(s) {
  s = String(s);
  if (IS_WINDOWS) {
    return '"' + s.replace(/"/g, '""') + '"';
  }
  return "'" + s.replace(/'/g, "'\\''") + "'";
}


const API = {
  sort_entries, visible_rows, make_tree, rel_parts, find_node, find_parent, collect_expanded, match_name, rel_display, node_match, filter_rows, DIAG_RANK, worst_severity, diag_hit, opened_marker, highlight_segments, LITERAL_HITS_MAX, literal_hits, is_no_match, glob_to_regex, compile_filter, dsl_hit, basename_of, match_tree, parse_git_status, git_letter, grep_groups, IS_WINDOWS, shq,
};
if (typeof helix !== 'undefined' && helix.export) helix.export(API);
if (typeof module !== 'undefined' && module.exports) module.exports = API;
