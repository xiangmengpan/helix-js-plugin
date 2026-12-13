// dapui/lib/render.js —— **纯格式化/渲染辅助**：不读状态、不写文件、不发 DAP 请求。
// 变量树/断点/反汇编/内存页的组件仍在 plugin.js，这里只放可独立测试的文本/E编码/
// 列宽/名字缩短等函数。

(function () {
  const RUST = (() => {
    if (typeof module !== "undefined" && module.exports) return require("./pretty/rust.js");
    if (typeof helix !== "undefined" && helix.load) return helix.load("./pretty/rust.js");
    return {};
  })();
  /** 名字列宽：按可见节点的名字自适应（上限 45%），至少 8 列。 */
  function compute_columns(nodes, w) {
    // 缩进预算按**可见节点的最大深度**算（各行列必须共用同一套列宽）
    // 1(记号列) + 缩进 + 2(折叠符)
    const indentOf = (n) => 1 + Math.min(n.depth || 0, 6) * 2 + 2;
    let indent = 2;
    for (const n of nodes) indent = Math.max(indent, indentOf(n));
    let nameMax = 0;
    let typeMax = 0;
    for (const n of nodes) {
      // 只有变量进名字列；帧/分组用的是"名字 + 右对齐位置"，不进这一列
      if (n.kind === "var" && !n.is_watch) {
        nameMax = Math.max(nameMax, helix.text.width(String(n.label || "")));
      }
      if (n.type) typeMax = Math.max(typeMax, helix.text.width(String(n.type)));
      if (n.hint) typeMax = Math.max(typeMax, helix.text.width(String(n.hint)));
    }
    // 名字列上限 20：标识符再长也长不过这（监视表达式另算，见 `is_watch`）
    const maxName = Math.max(6, Math.min(14, Math.floor(w * 0.4)));
    const name = Math.max(4, Math.min(nameMax, maxName));
    // 值优先：值至少 12 列；类型列拿剩下的（放不下就整段省略，别把值挤成 `0…`）
    const base = Math.max(8, w - (indent + name + 3));
    const type = Math.max(0, Math.min(typeMax, base - 12 - 2));
    const value = Math.max(6, base - (type ? type + 2 : 0));
    // 帧/说明的右列（文件:行）：最多 40%
    const right = Math.max(0, Math.min(typeMax, Math.floor(w * 0.4)));
    return { name, type, right, value, w, indent };
  }

  /** Rust String/&str 的客户端 pretty 支持。 */

  /** 按 Rust 版本常见的布局给出表达式候选；失败时由调用方回退。 */

  /** C/C++ 字符串类型。 */
  function cpp_string_kind(type) {
    const t = String(type || "").replace(/\s+/g, "");
    if (!t) return null;
    if (
      t === "std::string" ||
      t === "string" ||
      t === "std::string_view" ||
      /^std::basic_string_view</.test(t)
    ) return "string";
    if (t === "char*" || t === "constchar*" || t === "char[]" || t === "constchar[]") return "cstr";
    if (/^std::basic_string<char/.test(t)) return "string";
    return null;
  }

  /** 从 C/C++ 的 value 里取第一个字符串字面量。 */
  function extract_cpp_string(value) {
    const text = String(value === null || value === undefined ? "" : value);
    const m = text.match(/"((?:\\.|[^"])*)"/);
    if (!m) return null;
    return m[1].replace(/\\n/g, "\n").replace(/\\t/g, "\t").replace(/\\"/g, '"').replace(/\\\\/g, "\\");
  }

  /** Go 容器类型。 */
  function go_container_kind(type) {
    const t = String(type || "").replace(/\s+/g, "");
    if (!t) return null;
    if (t.startsWith("[]") || t.startsWith("[]*")) return "slice";
    if (t.startsWith("map[")) return "map";
    return null;
  }

  /** Python 容器类型。 */
  function python_container_kind(type) {
    const t = String(type || "").replace(/\s+/g, "").toLowerCase();
    if (!t) return null;
    if (t === "list" || t.startsWith("list[")) return "list";
    if (t === "tuple" || t.startsWith("tuple[")) return "tuple";
    if (t === "dict" || t.startsWith("dict[")) return "dict";
    if (t === "set" || t.startsWith("set[")) return "set";
    return null;
  }

  /** JavaScript 容器类型。 */
  function js_container_kind(type) {
    const t = String(type || "").replace(/\s+/g, "").toLowerCase();
    if (!t) return null;
    if (t === "array" || t.startsWith("array<")) return "array";
    if (t === "object" || t.startsWith("object<")) return "object";
    if (t === "map" || t.startsWith("map<")) return "map";
    if (t === "set" || t.startsWith("set<")) return "set";
    return null;
  }

  /** C++ std::optional / std::variant 的 summary。 */
  function cpp_optional_kind(type) {
    return /std::optional</.test(String(type || "").replace(/\s+/g, "")) ? "optional" : null;
  }

  function extract_cpp_optional(value) {
    const text = String(value === null || value === undefined ? "" : value);
    if (/Has Value\s*=\s*false/i.test(text)) return { engaged: false, value: null };
    if (!/Has Value\s*=\s*true/i.test(text)) return null;
    const open = text.indexOf("{");
    const close = text.lastIndexOf("}");
    const body =
      open >= 0 && close > open
        ? text.slice(open + 1, close)
        : text.replace(/Has Value\s*=\s*true/i, "");
    const m = body.match(/Value\s*=\s*([^\n},]+)/i);
    return { engaged: true, value: m ? m[1].trim() : "" };
  }

  function cpp_variant_kind(type) {
    return /std::variant</.test(String(type || "").replace(/\s+/g, "")) ? "variant" : null;
  }

  function extract_cpp_variant(value) {
    const text = String(value === null || value === undefined ? "" : value);
    const active = text.match(/Active Type\s*=\s*([^\n{]+)/i);
    const val = text.match(/Value\s*=\s*([^\n}]+)/i);
    if (!active) return null;
    return { active: active[1].trim(), value: val ? val[1].trim() : "" };
  }

  /** C/C++ 序列类型（DAP indexedVariables 可用于长度摘要）。 */
  function cpp_sequence_kind(type) {
    const t = String(type || "").replace(/\s+/g, "");
    if (!t) return null;
    if (/std::(vector|list|deque|array|initializer_list)</.test(t)) return "seq";
    if (/std::(map|set|unordered_map|unordered_set)</.test(t)) return "map";
    if (/^(int|long|short|char|unsigned|float|double)[^]*\[\d+\]$/.test(t)) return "array";
    return null;
  }

  /** Rust 序列长度支持：Vec / slice / array。 */

  /** Vec/slice 的 primitive 元素类型（读内存展示前 N 项用）。 */

  /** lldb 20 `$variant$0` 的 `$discr$` 经验值：0 / 高位 ⇒ 第一个 variant。
   *  This is adapter-version specific; callers must fall back when it doesn't fit. */

  /** HashMap/HashSet 的长度摘要（结构依赖 hashbrown；失败则由调用方回退）。 */


  /** Rc/Arc 的 inner value 支持；Box 在 lldb-dap 里常被显示成裸指针，暂不猜。 */


  /** `(int) $0 = 42` → `42`；用于 Rc/Arc 的标量 inner。 */

  /** Rust enum 变体显示：Option / Result。 */


  /** 从 lldb 的 summary 里取出第一个字符串字面量：`(pointer = "hello")` /
   * `0x... "hello"` / `(data_ptr = "hello", length = 5)` / `"hello"`。 */

  /** Rust/LLDB 长类型名 → 变量树可读短名。只影响显示，raw_type 保留完整类型。 */

  /** 值里重复了类型名就去掉（lldb 对 struct/Vec 常给 `Type @ 0xaddr` 或干脆只有类型名）。 */
  function trim_value(value, type) {
    const v = String(value === null || value === undefined ? "" : value);
    const t = String(type || "").trim();
    if (!v || !t) return v;
    const norm = (s) => s.replace(/\s+/g, " ").trim();
    const nv = norm(v);
    const nt = norm(t);
    if (nv === nt) return "…";
    if (!nv.startsWith(nt)) return v;
    let rest = nv.slice(nt.length).trim();
    // `Type @ 0x1234` 里的纯地址没有信息量（要地址就展开看）
    rest = rest.replace(/^@\s*0x[0-9a-fA-F]+$/, "").trim();
    return rest || "…";
  }

  /** 值放不下时截断，并标出"还有多少字符"（`"hello …(+42)`）。 */
  function fit_value(text, width) {
    const w = Math.max(4, width);
    const total = helix.text.width(text);
    if (total <= w) return text;
    // 留出 `…(+N)` 的位置
    const suffix = `…(+${total - w + 3})`;
    const room = Math.max(1, w - helix.text.width(suffix));
    return helix.text.truncate(text, room) + suffix;
  }

  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

  /** base64 → 字节数组（adapter 的 `readMemory` 用 base64）。 */
  function b64_decode(text) {
    const clean = String(text || "").replace(/[^A-Za-z0-9+/]/g, "");
    const out = [];
    let buf = 0;
    let bits = 0;
    for (const ch of clean) {
      const v = B64.indexOf(ch);
      if (v < 0) continue;
      buf = (buf << 6) | v;
      bits += 6;
      if (bits >= 8) {
        bits -= 8;
        out.push((buf >> bits) & 0xff);
      }
    }
    return out;
  }

  /** 字节数组 → base64（`writeMemory` 用）。 */
  function b64_encode(bytes) {
    const input = bytes || [];
    let out = "";
    for (let i = 0; i < input.length; i += 3) {
      const a = input[i] & 0xff;
      const b = i + 1 < input.length ? input[i + 1] & 0xff : 0;
      const c = i + 2 < input.length ? input[i + 2] & 0xff : 0;
      const n = (a << 16) | (b << 8) | c;
      out += B64[(n >> 18) & 63] + B64[(n >> 12) & 63];
      out += i + 1 < input.length ? B64[(n >> 6) & 63] : "=";
      out += i + 2 < input.length ? B64[n & 63] : "=";
    }
    return out;
  }

  function parse_address(addr) {
    const n = Number.parseInt(String(addr || "").replace(/^0x/i, ""), 16);
    return Number.isFinite(n) ? n : null;
  }

  /** 十六进制 dump：`地址  xx xx …  |ascii|`。 */
  function hexdump_lines(bytes, base) {
    const list = bytes || [];
    const start = parse_address(base);
    const lines = [];
    for (let off = 0; off < list.length; off += 16) {
      const chunk = list.slice(off, off + 16);
      const hex = chunk.map((b) => b.toString(16).padStart(2, "0")).join(" ");
      const ascii = chunk
        .map((b) => (b >= 32 && b < 127 ? String.fromCharCode(b) : "."))
        .join("");
      const where =
        start === null
          ? `+${off.toString(16).padStart(4, "0")}`
          : `0x${(start + off).toString(16).padStart(8, "0")}`;
      lines.push(`${where}  ${hex.padEnd(47)}  |${ascii}|`);
    }
    return lines;
  }

  /** 错误压成一句短话（去掉 `Error:` 前缀、取第一行、超长**从中间截**）。 */
  function short_err(e) {
    let m = e && e.message ? String(e.message) : String(e || "");
    m = m.replace(/^Error:\s*/i, "").split("\n")[0].trim();
    const LIMIT = 40;
    if (m.length <= LIMIT) return m;
    const head = 10;
    const tail = LIMIT - head - 1;
    return m.slice(0, head) + "…" + m.slice(-tail);
  }

  /** 栈帧名缩短（纯字符串；demangle 已经在核心做过）。 */
  function frame_display(raw, mode) {
    let name = String(raw || "").trim();
    if (mode === "full") return name;
    // 去 lldb 残留修饰
    name = name.replace(/^\[inlined\]\s*/, "");
    const atIdx = name.indexOf(" at ");
    if (atIdx > 0) name = name.slice(0, atIdx);
    // 去泛型参数（尖括号配平；`operator<<` 这种 << 不是模板，靠"能配平到末尾"判断）
    name = strip_generics(name);
    // 去 hash（legacy `::h1234…` / v0 残留）
    name = name.replace(/::h[0-9a-f]{16}$/i, "");
    // 去闭包后缀
    name = name.replace(/::\{closure#\d+\}$/, "").replace(/\{\{closure\}\}/g, "");
    name = name.replace(/\{closure#\d+\}/g, "closure");
    if (mode === "keeper") {
      // 保留 `Type::method`：去掉前面的**module**path（保留最后两段）
      const segs = name.split("::").filter(Boolean);
      return segs.slice(-2).join("::");
    }
    const segs = name.split("::").filter(Boolean);
    return segs.length ? segs[segs.length - 1] : name;
  }

  /** 删掉 `<...>`（配平；括号不配平就原样返回，别把 `operator<<` 吃掉）。 */
  function strip_generics(s) {
    let out = "";
    let depth = 0;
    for (let i = 0; i < s.length; i++) {
      const ch = s[i];
      if (ch === "<") {
        depth++;
        continue;
      }
      if (ch === ">") {
        if (depth > 0) {
          depth--;
          continue;
        }
        out += ch;
        continue;
      }
      if (depth === 0) out += ch;
    }
    if (depth !== 0) return s; // 不配平 ⇒ 不动
    return out;
  }

  /** 全是 mangled 符号（`^_R…` / `^_ZN…`）⇒ 当系统帧折叠，别铺在顶层。 */
  function looks_mangled(name) {
    return (
      /^_R[A-Za-z0-9_]+$/.test(String(name || "")) || /^_ZN[0-9]/.test(String(name || ""))
    );
  }

  function path_tail(p, n) {
    const parts = String(p || "").split("/").filter(Boolean);
    return parts.slice(-(n || 2)).join("/") || String(p || "");
  }

  /** 断点行 = 若干段样式（图标 / 位置 / 条件 / 日志），由 `render_bp_row` 按列拼。 */
  function bp_parts(b) {
    if (b.kind === "function") {
      return { mark: "ƒ", where: b.name, cond: "", log: "", hit: "", note: "" };
    }
    if (b.kind === "data") {
      return {
        mark: "◆",
        where: `${b.name} [${b.accessType}]`,
        cond: "",
        log: "",
        hit: "",
        note: "",
      };
    }
    if (b.kind === "instruction") {
      return {
        mark: "⌖",
        where: b.address,
        cond: "",
        log: "",
        hit: "",
        note: "",
      };
    }
    return {
      mark: b.enabled === false ? "⊘" : b.verified ? "●" : "◯",
      // path取**末两段**（`src/a.c`）：既紧凑又能区分同名文件
      where: `${path_tail(b.path, 2)}:${b.line + 1}${b.column ? ":" + b.column : ""}`,
      cond: b.condition ? b.condition : "",
      log: b.log ? b.log : "",
      hit: b.hit ? b.hit : "",
      note: !b.verified && b.message ? b.message : "",
    };
  }

  const API = {
    ...RUST,
    compute_columns,
    trim_value,
    fit_value,
    cpp_string_kind,
    extract_cpp_string,
    cpp_sequence_kind,
    cpp_optional_kind,
    extract_cpp_optional,
    cpp_variant_kind,
    extract_cpp_variant,
    go_container_kind,
    python_container_kind,
    js_container_kind,
    b64_decode,
    b64_encode,
    parse_address,
    hexdump_lines,
    short_err,
    frame_display,
    strip_generics,
    looks_mangled,
    path_tail,
    bp_parts,
  };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
