// dapui/lib/variables.js —— DAP Variables → 树节点，带语言特定 pretty。
(function () {
  function create(deps) {
    const {
      T, helix, cfg, active_session, refreshVisible, sortVarNodes,
      countHint, dapReadMemory, b64Decode,
    } = deps;
    const R = (typeof module !== "undefined" && module.exports)
      ? require("./render.js")
      : helix.load("./lib/render.js");
    const {
      short_rust_type, rust_string_kind, rust_string_exprs, rust_sequence_kind,
      rust_vec_elem, rust_map_kind, rust_map_expr, rust_variant_kind,
      variant_from_type, variant_active_first, rust_smart_kind, rust_smart_expr,
      extract_scalar, extract_rust_string, cpp_string_kind, extract_cpp_string,
      cpp_sequence_kind, cpp_optional_kind, extract_cpp_optional,
      cpp_variant_kind, extract_cpp_variant, go_container_kind,
      python_container_kind, js_container_kind,
    } = R;

    function refresh_visible(node) { return refreshVisible(node); }
    function sort_var_nodes(nodes) { return sortVarNodes(nodes); }
    function count_hint(v) { return countHint(v); }
    function dap_read_memory(...args) { return dapReadMemory(...args); }
    function b64_decode(s) { return b64Decode(s); }

/** Rust String/&str 的异步 pretty：只改节点 value，不 flatten 整棵树。 */
/** Option/Result 变体内部值：只取 value/__0，跳过 $discr$ 等 LLDB 内部字段。 */
async function variant_inner_value(vars, depth) {
  if (!Array.isArray(vars) || depth < 0) return null;
  for (const v of vars) {
    const name = String(v.name || "");
    if (name !== "value" && name !== "__0") continue;
    const raw = String(v.value || "").trim();
    if (raw && !/^\$|@ 0x|^0x[0-9a-f]+$/i.test(raw) && !raw.startsWith("{")) {
      return raw;
    }
    if (v.variablesReference && depth > 0) {
      try {
        const kids = await helix.dap.variables(v.variablesReference);
        const got = await variant_inner_value(kids, depth - 1);
        if (got !== null) return got;
      } catch (e) {
        /* ignore */
      }
    }
  }
  return null;
}

/** 读 Vec/slice 的前 N 个 primitive 元素；失败返回 null，保留 [N]。 */
async function read_vec_values(path, kind, rawType, len, frame) {
  const elem = rust_vec_elem(rawType);
  if (!elem || len <= 0) return null;
  const exprs =
    kind === "slice"
      ? [`${path}.data_ptr`]
      : [`${path}.buf.inner.ptr.pointer.pointer`, `${path}.buf.ptr.pointer`];
  let address = null;
  for (const expr of exprs) {
    try {
      const r = await helix.dap.eval(expr, frame);
      const m = String((r && r.result) || "").match(/0x[0-9a-f]+/i);
      if (m) {
        address = m[0];
        break;
      }
    } catch (e) {
      /* next layout */
    }
  }
  if (!address) return null;
  const n = Math.min(len, 8);
  try {
    const r = await dap_read_memory(address, n * elem.size, 0);
    const bytes = Uint8Array.from(b64_decode((r && r.data) || ""));
    if (bytes.length < n * elem.size) return null;
    const dv = new DataView(bytes.buffer);
    const vals = [];
    for (let i = 0; i < n; i += 1) {
      const off = i * elem.size;
      let v;
      switch (elem.type) {
        case "u8": v = dv.getUint8(off); break;
        case "i8": v = dv.getInt8(off); break;
        case "u16": v = dv.getUint16(off, true); break;
        case "i16": v = dv.getInt16(off, true); break;
        case "u32": v = dv.getUint32(off, true); break;
        case "i32": v = dv.getInt32(off, true); break;
        case "f32": v = dv.getFloat32(off, true); break;
        case "f64": v = dv.getFloat64(off, true); break;
        case "bool": v = dv.getUint8(off) ? "true" : "false"; break;
        case "char": v = String.fromCodePoint(dv.getUint32(off, true)); break;
        case "u64":
        case "usize":
          v = typeof dv.getBigUint64 === "function" ? dv.getBigUint64(off, true).toString() : null;
          break;
        case "i64":
        case "isize":
          v = typeof dv.getBigInt64 === "function" ? dv.getBigInt64(off, true).toString() : null;
          break;
        default: return null;
      }
      if (v === null) return null;
      vals.push(v);
    }
    if (len > n) vals.push("…");
    return `[${vals.join(", ")}]`;
  } catch (e) {
    return null;
  }
}

/** 用 DAP 子项给 Vec<T> 做前 N 项预览（覆盖 Vec<String>/struct；primitive 仍走 readMemory）。 */
async function read_container_children(node, max) {
  if (!node || !node.ref || typeof helix.dap?.variables !== "function") return null;
  try {
    const kids = await helix.dap.variables(node.ref);
    if (!Array.isArray(kids) || kids.length === 0) return null;
    const n = Math.min(kids.length, max || 8);
    const vals = kids
      .slice(0, n)
      .map((k) => String(k.value ?? k.name ?? "").trim())
      .filter((v) => v.length > 0);
    if (vals.length === 0) return null;
    if (kids.length > n) vals.push("…");
    return `[${vals.join(", ")}]`;
  } catch (e) {
    return null;
  }
}

/** 当前 buffer 的语言；拿不到时返回 null。 */
function pretty_language() {
  try {
    const session = active_session();
    if (session && session.language) return String(session.language);
    const id = helix.buffer.current();
    if (id === null || id === undefined || !helix.buffer.list) return null;
    const b = (helix.buffer.list() || []).find((x) => x.id === id);
    return b && b.language ? String(b.language) : null;
  } catch (e) {
    return null;
  }
}

/** pretty 配置：字符串数组；未列出的语言不跑任何语言特定渲染。 */
function pretty_languages() {
  const list = Array.isArray(cfg().pretty) ? cfg().pretty : ["rust"];
  return list
    .map((x) => (typeof x === "string" ? x : x && x.language))
    .filter((x) => typeof x === "string" && x.length > 0);
}

function pretty_enabled(language) {
  return !!language && pretty_languages().includes(language);
}

/** 通用语言：只归一空白，不猜类型。 */
function short_generic_type(type) {
  return String(type === null || type === undefined ? "" : type).replace(/\s+/g, " ").trim();
}

/** C/C++：去掉 std:: 前缀，但绝不套 Rust 的 usize 等映射。 */
function short_cpp_type(type) {
  return short_generic_type(type).replace(/\bstd::/g, "");
}

function pretty_cpp_nodes(nodes) {
  for (const node of nodes || []) {
    if (!node || node.kind !== "var") continue;
    const rawType = node.raw_type || node.type || "";
    if (cpp_string_kind(rawType)) {
      const s = extract_cpp_string(node.value);
      if (s !== null) {
        node.value = JSON.stringify(s);
        node.raw = s;
      }
      continue;
    }
    if (cpp_optional_kind(rawType)) {
      const opt = extract_cpp_optional(node.value);
      if (opt) {
        node.value = opt.engaged ? `Some(${opt.value})` : "None";
        node.raw = node.value;
        continue;
      }
    }
    if (cpp_variant_kind(rawType)) {
      const v = extract_cpp_variant(node.value);
      if (v) {
        node.value = `${v.active}: ${v.value}`;
        node.raw = node.value;
        continue;
      }
    }
    const cppKind = cpp_sequence_kind(rawType);
    if (cppKind === "map" && node.named > 0) {
      node.value = `{${node.named}}`;
      node.raw = node.value;
    } else if (cppKind && node.indexed > 0) {
      node.value = `[${node.indexed}]`;
      node.raw = node.value;
    }
  }
}

function pretty_container_nodes(nodes, kinds) {
  for (const node of nodes || []) {
    if (!node || node.kind !== "var") continue;
    const type = node.raw_type || node.type || "";
    const kind = kinds(type);
    if (!kind) continue;
    const isMap = kind === "map" || kind === "dict" || kind === "object" || kind === "set";
    if (isMap && node.named > 0) {
      node.value = `{${node.named}}`;
      node.raw = node.value;
    } else if (node.indexed > 0) {
      node.value = `[${node.indexed}]`;
      node.raw = node.value;
    } else {
      continue;
    }
    // map/dict/object 的 key/value 前几项：用 DAP 子项，不猜内部布局。
    if (!isMap || !node.ref || typeof helix.dap?.variables !== "function") continue;
    const epoch = T.epoch;
    const count = node.named || node.indexed;
    (async () => {
      try {
        const kids = await helix.dap.variables(node.ref);
        if (epoch !== T.epoch || !Array.isArray(kids) || kids.length === 0) return;
        const pairs = kids
          .slice(0, 3)
          .map((k) => `${k.name}=${k.value}`)
          .join(", ");
        node.value = `{${count}${pairs ? ": " + pairs : ""}${kids.length > 3 ? ", …" : ""}}`;
        node.raw = node.value;
        refresh_visible(node);
      } catch (e) {
        /* adapter 不支持或已失效：保留 {N} */
      }
    })();
  }
}

function pretty_go_nodes(nodes) {
  pretty_container_nodes(nodes, go_container_kind);
}

function pretty_python_nodes(nodes) {
  pretty_container_nodes(nodes, python_container_kind);
}

function pretty_js_nodes(nodes) {
  pretty_container_nodes(nodes, js_container_kind);
}

function pretty_generic_nodes() {
  // 未知语言先依赖 adapter 的 value/children；不跑语言特定 evaluate。
}

const PRETTY_PROFILES = {
  rust: { pretty: pretty_rust_nodes, short: short_rust_type },
  cpp: { pretty: pretty_cpp_nodes, short: short_cpp_type },
  c: { pretty: pretty_cpp_nodes, short: short_cpp_type },
  go: { pretty: pretty_go_nodes, short: short_generic_type },
  python: { pretty: pretty_python_nodes, short: short_generic_type },
  javascript: { pretty: pretty_js_nodes, short: short_generic_type },
  typescript: { pretty: pretty_js_nodes, short: short_generic_type },
  zig: { pretty: pretty_generic_nodes, short: short_generic_type },
};

/** 唯一美化入口：语言配置 -> profile。 */
function pretty_variables(nodes, language) {
  if (!pretty_enabled(language)) return;
  const profile = PRETTY_PROFILES[language];
  if (!profile || typeof profile.pretty !== "function") return;
  profile.pretty(nodes, language);
}

function short_var_type(type, language) {
  const profile = PRETTY_PROFILES[language];
  return (profile && profile.short ? profile.short : short_generic_type)(type);
}

function pretty_rust_nodes(nodes, language) {
  if (!pretty_enabled(language)) return;
  const ctx = T.ctx;
  if (!ctx || ctx.frame === null || ctx.frame === undefined) return;
  if (!helix.dap || typeof helix.dap.eval !== "function") return;
  for (const node of nodes || []) {
    if (!node || node.kind !== "var" || !node.type || node.pretty) continue;
    const rawType = node.raw_type || node.type;
    const path = Array.isArray(node.path) && node.path.length > 1
      ? node.path.slice(1).join(".")
      : node.label;
    const strKind = rust_string_kind(rawType);
    const seqKind = rust_sequence_kind(rawType);
    const smartKind = rust_smart_kind(rawType);
    const mapKind = rust_map_kind(rawType);
    const variantKind = rust_variant_kind(rawType);
    if (!strKind && !seqKind && !smartKind && !mapKind && !variantKind) continue;

    if (variantKind && !strKind && !seqKind && !smartKind && !mapKind) {
      node.pretty = "pending";
      const epoch = T.epoch;
      (async () => {
        try {
          const root = (await helix.dap.variables(node.ref)) || [];
          const variants = root.find((v) => String(v.name) === "$variants$");
          if (!variants || !variants.variablesReference) throw new Error("no variants");
          const children = (await helix.dap.variables(variants.variablesReference)) || [];
          const first = children.find((v) => String(v.name) === "$variant$0");
          const second = children.find((v) => String(v.name) === "$variant$");
          if (!first || !second || !first.variablesReference) throw new Error("no variants");
          const discrVars = (await helix.dap.variables(first.variablesReference)) || [];
          const discr = discrVars.find((v) => String(v.name) === "$discr$");
          const activeFirst = discr ? variant_active_first(discr.value) : null;
          if (activeFirst === null) throw new Error("no discriminator");
          const chosen = activeFirst ? first : second;
          const name = variant_from_type(chosen.type);
          if (!name) throw new Error("unknown variant");
          let inner = null;
          if (chosen.variablesReference) {
            const chosenVars = await helix.dap.variables(chosen.variablesReference);
            inner = await variant_inner_value(chosenVars, 2);
          }
          if (epoch !== T.epoch || !T.ctx) return;
          node.value = inner === null ? name : `${name}(${inner})`;
          node.raw = node.value;
          node.pretty = "done";
          refresh_visible(node);
          return;
        } catch (e) {
          /* lldb 不同版本的 enum 表示不一致；失败时保留原始树 */
        }
        if (epoch === T.epoch) node.pretty = "failed";
      })();
      continue;
    }

    if (mapKind) {
      node.pretty = "pending";
      const epoch = T.epoch;
      (async () => {
        try {
          const result = await helix.dap.eval(rust_map_expr(path, mapKind), ctx.frame);
          if (epoch !== T.epoch || !T.ctx) return;
          const text = String((result && result.result) || "");
          const n = text.match(/=\s*(\d+)\s*$/)?.[1] ?? text.match(/^(\d+)$/)?.[1];
          if (n !== undefined) {
            node.value = `{${n}}`;
            node.raw = node.value;
            node.pretty = "done";
            refresh_visible(node);
            return;
          }
        } catch (e) {
          /* 不是当前 hashbrown 布局 */
        }
        if (epoch === T.epoch) node.pretty = "failed";
      })();
      continue;
    }

    if (smartKind && !strKind && !seqKind) {
      node.pretty = "pending";
      const epoch = T.epoch;
      (async () => {
        try {
          const result = await helix.dap.eval(rust_smart_expr(path, smartKind), ctx.frame);
          if (epoch !== T.epoch || !T.ctx) return;
          const str = extract_rust_string(result && result.result);
          if (str !== null) {
            node.value = JSON.stringify(str);
            node.raw = str;
            node.pretty = "done";
            refresh_visible(node);
            return;
          }
          const scalar = extract_scalar(result && result.result);
          if (scalar !== null && /^-?\d+(\.\d+)?$/.test(scalar)) {
            node.value = scalar;
            node.raw = scalar;
            node.pretty = "done";
            refresh_visible(node);
            return;
          }
        } catch (e) {
          /* 不是可安全解开的结构，保留原始树 */
        }
        if (epoch === T.epoch) node.pretty = "failed";
      })();
      continue;
    }

    if (seqKind && seqKind.kind === "array") {
      // `char[64]` 这类 DAP 已经给了可读内容（例如 "hello"）⇒ 不要用长度覆盖。
      const raw = String(node.raw_type || node.type || "");
      const hasReadable = node.value && node.value !== "…" && !String(node.value).startsWith(raw);
      if (!hasReadable) {
        node.value = `[${seqKind.len}]`;
        node.raw = node.value;
        node.pretty = "done";
      }
      continue;
    }
    let exprs;
    if (strKind) exprs = rust_string_exprs(path, rawType);
    else if (seqKind.kind === "vec" || seqKind.kind === "deque" || seqKind.kind === "list") {
      exprs = [`${path}.len`];
    } else exprs = [`${path}.length`];
    if (!exprs || exprs.length === 0) continue;
    node.pretty = "pending";
    const epoch = T.epoch;
    (async () => {
      for (const expr of exprs) {
        try {
          const result = await helix.dap.eval(expr, ctx.frame);
          if (epoch !== T.epoch || !T.ctx) return;
          const text = strKind
            ? extract_rust_string(result && result.result)
            : String((result && result.result) || "").match(/(\d+)/)?.[1] ?? null;
          if (text !== null) {
            if (!strKind && (seqKind.kind === "vec" || seqKind.kind === "slice")) {
              const pretty = await read_vec_values(path, seqKind.kind, rawType, Number(text), ctx.frame);
              if (epoch !== T.epoch || !T.ctx) return;
              if (pretty !== null) {
                node.value = pretty;
                node.raw = pretty;
                node.pretty = "done";
                refresh_visible(node);
                return;
              }
            }
            if (!strKind && (seqKind.kind === "vec" || seqKind.kind === "slice")) {
              const preview = await read_container_children(node, 8);
              if (epoch !== T.epoch || !T.ctx) return;
              if (preview !== null) {
                node.value = preview;
                node.raw = preview;
                node.pretty = "done";
                refresh_visible(node);
                return;
              }
            }
            node.value = strKind ? JSON.stringify(text) : `[${text}]`;
            node.raw = text;
            node.pretty = "done";
            refresh_visible(node);
            return;
          }
        } catch (e) {
          /* 换下一个布局候选 */
        }
      }
      if (epoch === T.epoch) node.pretty = "failed";
    })();
  }
}

function map_variables(vars, parent) {
  const language = pretty_language();
  const list = (vars || []).map((v) => ({
    id: parent.id + "/" + v.name,
    depth: parent.depth + 1,
    kind: "var",
    label: v.name,
    // 值、类型、子项数**分开存**：渲染时才按列拼（早先拼进一个字符串 ⇒ 没法对齐）
    value: v.value === null || v.value === undefined ? "" : String(v.value),
    // 原始值（`e` 设值时的初值：不带 ` :类型` 后缀）
    raw: v.value,
    raw_type: v.type || "",
    type: short_var_type(v.type || "", language),
    hint: count_hint(v),
    indexed: v.indexedVariables || 0,
    named: v.namedVariables || 0,
    ref: v.variablesReference,
    // 父容器的 variablesReference：`setVariable` 要用它定位
    parent_ref: parent.ref,
    // 所属作用域（Data breakpoint持久化后按作用域重新解析）
    scope_name: parent.scope_name || parent.raw_name || parent.label || "",
    // Data breakpointpath：作用域 → 逐层变量名（嵌套变量也能在重启后恢复）
    path: (Array.isArray(parent.path) && parent.path.length > 0
      ? parent.path
      : [parent.scope_name || parent.raw_name || parent.label || ""]
    ).concat(String(v.name)),
    expandable: (v.variablesReference || 0) > 0,
    expanded: false,
  }));
  pretty_variables(list, language);
  return sort_var_nodes(list);
}


    return {
      variant_inner_value, read_vec_values, read_container_children,
      pretty_language, pretty_languages, pretty_enabled, pretty_variables,
      short_var_type, map_variables,
      short_cpp_type, pretty_cpp_nodes, pretty_go_nodes, pretty_python_nodes,
      pretty_js_nodes, pretty_container_nodes,
      cpp_optional_kind, extract_cpp_optional, cpp_variant_kind, extract_cpp_variant,
      go_container_kind, python_container_kind, js_container_kind,
    };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
