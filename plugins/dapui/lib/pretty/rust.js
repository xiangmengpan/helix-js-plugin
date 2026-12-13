// dapui/lib/pretty/rust.js —— Rust 变量树的纯类型/表达式 helper。
// 不读 editor 状态、不发 DAP 请求；异步读取仍在 plugin.js。
(function () {
  function short_rust_type(type) {
    let t = String(type === null || type === undefined ? "" : type).replace(/\s+/g, " ").trim();
    if (!t) return "";
    // 常见基础类型
    t = t
      .replace(/\bunsigned char\b/g, "u8")
      .replace(/\bunsigned short\b/g, "u16")
      .replace(/\bunsigned int\b/g, "u32")
      .replace(/\bunsigned long long\b/g, "u64")
      .replace(/\bunsigned long\b/g, "usize")
      .replace(/\blong long\b/g, "i64")
      .replace(/\blong\b/g, "isize");
    // LLDB 把 Rust 标准库/用户模块的完整路径写在 type 里；变量树只保留末段和泛型。
    t = t.replace(/\b(?:alloc|core|std|alloc::alloc)::(?:[A-Za-z0-9_]+::)*/g, "");
    t = t.replace(/\b(?:string|vec|raw_vec|ptr|non_null|unique|marker)::/g, "");
    // 常见 std 内部类型
    t = t
      .replace(/\bUsizeNoHighBit\b/g, "usize")
      .replace(/\bGlobal\b/g, "Global")
      .replace(/\bPhantomData\s*<\s*u8\s*>/g, "PhantomData<u8>");
    // `Vec<T, Global>` / `Box<T, Global>` / `RawVec<T, Global>`：去掉默认 allocator 参数。
    t = t.replace(/\b(Vec|RawVec|Box|Rc|Arc)<\s*(.+?),\s*Global\s*>/g, "$1<$2>");
    // HashMap/HashSet 的默认 hasher 参数。
    t = t.replace(/\bHashMap<\s*(.+?),\s*(.+?),\s*RandomState\s*>/g, "HashMap<$1, $2>");
    t = t.replace(/\bHashSet<\s*(.+?),\s*RandomState\s*>/g, "HashSet<$1>");
    t = t.replace(/\bRawVecInner<\s*Global\s*>/g, "RawVecInner");
    return t.replace(/\s+/g, " ").trim();
  }

  function rust_string_kind(type) {
    const t = String(type || "").replace(/\s+/g, "");
    if (!t) return null;
    if (
      t.endsWith("string::String") ||
      t === "String" ||
      t === "alloc::string::String" ||
      t === "&String" ||
      t === "&mutString" ||
      t.endsWith("::&String")
    ) {
      return "string";
    }
    if (t === "&str" || t === "str" || t.endsWith("::&str") || t === "&&str") return "str";
    return null;
  }

  function rust_string_exprs(name, type) {
    const kind = rust_string_kind(type);
    if (!kind) return [];
    if (kind === "str") return [`${name}.data_ptr`, name];
    return [
      `${name}.vec.buf.inner.ptr.pointer`,
      `${name}.vec.buf.ptr.pointer`,
      `${name}.vec.ptr.pointer`,
    ];
  }

  function rust_sequence_kind(type) {
    const t = String(type || "").replace(/\s+/g, "");
    if (!t) return null;
    if (/(^|::)Vec</.test(t) || /(^|::)Vec$/.test(t)) return { kind: "vec" };
    if (/(^|::)VecDeque</.test(t)) return { kind: "deque" };
    if (/(^|::)LinkedList</.test(t)) return { kind: "list" };
    const rustArray = t.match(/\[[^;\]]+;\s*(\d+)\]$/);
    if (rustArray) return { kind: "array", len: Number(rustArray[1]) };
    const array = t.match(/\[(\d+)\]$/);
    if (array) return { kind: "array", len: Number(array[1]) };
    if (t.includes("&[") || t.startsWith("[")) return { kind: "slice" };
    return null;
  }

  function rust_vec_elem(type) {
    const t = String(type || "").replace(/\s+/g, "");
    let m = t.match(/Vec<([^,>]+)/);
    if (!m) m = t.match(/&\[([^\]]+)\]/);
    if (!m) return null;
    let e = m[1];
    const alias = { int: "i32", uint: "u32", long: "i64", ulong: "u64" };
    e = alias[e] || e;
    e = e.replace(/^(alloc|core|std)::[^:]+::/, "").replace(/^.*::/, "");
    e = e.replace(/^unsignedchar$/, "u8").replace(/^signedchar$/, "i8");
    const sizes = {
      u8: [1, false], i8: [1, true], u16: [2, false], i16: [2, true],
      u32: [4, false], i32: [4, true], u64: [8, false], i64: [8, true],
      usize: [8, false], isize: [8, true], f32: [4, null], f64: [8, null],
      bool: [1, false], char: [4, false],
    };
    const def = sizes[e];
    if (!def) return null;
    return { type: e, size: def[0], signed: def[1] };
  }

  function rust_map_kind(type) {
    const t = String(type || "").replace(/\s+/g, "");
    if (!t) return null;
    if (/(^|::)HashMap</.test(t) || /(^|::)HashSet</.test(t)) return "hash";
    if (/(^|::)BTreeMap</.test(t) || /(^|::)BTreeSet</.test(t)) return "btree";
    return null;
  }

  function rust_map_expr(name, kind) {
    if (kind === "btree") return `${name}.length`;
    return `${name}.base.table.table.items`;
  }

  function rust_variant_kind(type) {
    const t = String(type || "").replace(/\s+/g, "");
    if (!t) return null;
    if (/option::Option</.test(t) || /(^|::)Option</.test(t)) return "option";
    if (/result::Result</.test(t) || /(^|::)Result</.test(t)) return "result";
    return null;
  }

  function variant_from_type(type) {
    const t = String(type || "").toLowerCase();
    if (/(^|::)some(?:$|[<$])/.test(t) || t.includes("::some$variant")) return "Some";
    if (/(^|::)none(?:$|[<$])/.test(t) || t.includes("::none$variant")) return "None";
    if (/(^|::)ok(?:$|[<$])/.test(t) || t.includes("::ok$variant")) return "Ok";
    if (/(^|::)err(?:$|[<$])/.test(t) || t.includes("::err$variant")) return "Err";
    return null;
  }

  function variant_active_first(discr) {
    try {
      const n = BigInt(String(discr).trim());
      return n === 0n || n >= (1n << 63n);
    } catch (e) {
      return null;
    }
  }

  function rust_smart_kind(type) {
    const t = String(type || "").replace(/\s+/g, "");
    if (/(^|::)Rc</.test(t)) return "rc";
    if (/(^|::)Arc</.test(t)) return "arc";
    if (/(^|::)Box</.test(t)) return "box";
    // lldb 20 有时把 Box<T> 显示成裸指针；只在显式 *mut/*const 时尝试解引用。
    if (/^\*(mut|const)/.test(t)) return "box";
    return null;
  }

  function rust_smart_expr(name, kind) {
    if (kind === "box") return `*${name}`;
    return `${name}.ptr.pointer->value`;
  }

  function extract_scalar(result) {
    const text = String(result === null || result === undefined ? "" : result);
    const m = text.match(/=\s*([^\n]+)\s*$/);
    return m ? m[1].trim() : null;
  }

  function extract_rust_string(result) {
    const text = String(result === null || result === undefined ? "" : result);
    const m = text.match(/"((?:\\.|[^"\\])*)"/);
    if (!m) return null;
    let raw = m[1];
    try {
      raw = JSON.parse('"' + raw + '"');
    } catch (e) {
      raw = raw
        .replace(/\\n/g, "\n")
        .replace(/\\r/g, "\r")
        .replace(/\\t/g, "\t")
        .replace(/\\"/g, '"')
        .replace(/\\\\/g, "\\");
    }
    return raw;
  }

  const API = {
    short_rust_type,
    rust_string_kind,
    rust_string_exprs,
    rust_sequence_kind,
    rust_vec_elem,
    rust_map_kind,
    rust_map_expr,
    rust_variant_kind,
    variant_from_type,
    variant_active_first,
    rust_smart_kind,
    rust_smart_expr,
    extract_scalar,
    extract_rust_string,
  };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
