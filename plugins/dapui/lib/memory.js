// dapui/lib/memory.js —— Memory tab 的读取/翻页/写入。
(function () {
  function create({
    B,
    active_session,
    dap_read_memory,
    dap_write_memory,
    parse_address,
    b64_decode,
    b64_encode,
    say,
    ask_text,
    err_msg,
    open_bottom,
  }) {
function memory_supported() {
  const session = active_session();
  return !!(session && session.caps && session.caps.memory);
}

/** 读取 `B.memory.address` 指向的内存；结果写回 `B.memory`。 */
function memory_load() {
  const st = B.memory;
  const session = active_session();
  if (!session) {
    st.loading = false;
    st.error = "no debug session";
    return;
  }
  if (!(session.caps && session.caps.memory)) {
    st.loading = false;
    st.error = "this adapter does not support memory reads";
    return;
  }
  const sid = session.id;
  const address = String(st.address || st.actual || "").trim();
  if (!address) {
    st.loading = false;
    st.error = "no memory address";
    return;
  }
  st.loading = true;
  st.error = "";
  dap_read_memory(address, st.count, 0)
    .then((r) => {
      // 请求期间切了会话 ⇒ 丢弃旧回包。
      const cur = active_session();
      if (!cur || cur.id !== sid) return;
      st.actual = (r && r.address) || address;
      st.bytes = b64_decode((r && r.data) || "");
      st.scroll = 0;
      st.loading = false;
      if (st.bytes.length === 0) st.error = "(no data read)";
    })
    .catch((e) => {
      st.loading = false;
      st.error = err_msg(e);
    });
}

/** 按当前地址翻一页（页大小 = 当前读取字节数）。 */
function memory_page(dir) {
  const st = B.memory;
  // 以**请求地址**为下一页基准；adapter 返回的 `actual` 可能固定或只是段基址。
  const base = parse_address(st.address || st.actual);
  if (base === null) return say("address is not hexadecimal");
  const step = Math.max(16, st.bytes.length || st.count);
  st.address = "0x" + (base + dir * step).toString(16);
  memory_load();
}

function memory_write() {
  const st = B.memory;
  const session = active_session();
  if (!session) return say("no debug session");
  if (!(session.caps && session.caps.writeMemory)) {
    return say("this adapter does not support memory writes");
  }
  ask_text(`Write memory (0x prefix can change address; current ${st.address})`, "", (v) => {
    const parts = String(v || "").trim().split(/\s+/).filter(Boolean);
    if (parts.length === 0) return;
    let addr = st.address;
    if (/^0x[0-9a-f]+$/i.test(parts[0])) addr = parts.shift();
    const hex = parts.join("").replace(/0x/gi, "").replace(/[^0-9a-f]/gi, "");
    if (!hex || hex.length % 2 !== 0) return say("invalid hexadecimal byte format");
    const bytes = [];
    for (let i = 0; i < hex.length; i += 2) {
      bytes.push(Number.parseInt(hex.slice(i, i + 2), 16));
    }
    dap_write_memory(String(addr), b64_encode(bytes), 0)
      .then(() => {
        say(`wrote ${bytes.length} bytes`);
        st.address = String(addr);
        memory_load();
      })
      .catch((e) => say("memory write failed: " + err_msg(e)));
  });
}

/** 打开/切换到 Memory tab；有地址时立即读取。 */
function memory_show(address, count) {
  const st = B.memory;
  const next = String(address || "").trim();
  if (!next) return say("no memory address");
  st.address = next;
  st.actual = next;
  st.count = Math.max(16, Math.min(4096, Math.floor(Number(count)) || 512));
  st.bytes = [];
  st.scroll = 0;
  st.error = "";
  B.tab = "memory";
  open_bottom("memory");
  memory_load();
}


    function key_memory(key, deps) {
      const { B, helix, say, ask_text, cycle_bottom_tab, tab_direction, close_bottom } = deps;

  const name = key.name;
  if (name === "Tab" || name === "S-Tab") {
    cycle_bottom_tab(tab_direction(key));
    return "handled";
  }
  if (name === "q") {
    close_bottom();
    return "handled";
  }
  if (name === "?") {
    helix.run_command("keys");
    return "handled";
  }
  const st = B.memory;
  const rows = Math.max(1, st.rows || 14);
  if (name === "j" || name === "Down") {
    const max = Math.max(0, Math.ceil(st.bytes.length / 16) - rows);
    st.scroll = Math.min(max, st.scroll + 1);
    return "handled";
  }
  if (name === "k" || name === "Up") {
    st.scroll = Math.max(0, st.scroll - 1);
    return "handled";
  }
  if (name === "g") {
    st.scroll = 0;
    return "handled";
  }
  if (name === "G") {
    st.scroll = Math.max(0, Math.ceil(st.bytes.length / 16) - rows);
    return "handled";
  }
  if ((key.ctrl && name === "d") || name === "PageDown") {
    memory_page(1);
    return "handled";
  }
  if ((key.ctrl && name === "u") || name === "PageUp") {
    memory_page(-1);
    return "handled";
  }
  if (name === "r") {
    memory_load();
    return "handled";
  }
  if (name === "a") {
    ask_text("Memory address", st.address, (v) => {
      const next = String(v || "").trim();
      if (next) memory_show(next, st.count);
    });
    return "handled";
  }
  if (name === "w") {
    memory_write();
    return "handled";
  }
  return "ignore";
    }

    return { memory_supported, memory_load, memory_page, memory_write, memory_show, key_memory };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
