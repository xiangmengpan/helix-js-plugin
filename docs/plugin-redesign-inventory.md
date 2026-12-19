# 插件重设计盘点：旧接口面分类

> 计划行 2 产出；由 `docs/protocol/helix-api.idl.json` 与 `helix-protocol/src/lib.rs` 生成/核对。
> 生成日期：2026-12-19。分类口径：**保留(契约服务)** / **改造(声明/消息)** / **删除(旧路径)** / **仅内部/诊断** / **插件提供(非核心)**。

## 0. 计数（与 IDL 对账）

- IDL `members`: **305**（`kind` 分布：`{'const': 1, 'dynamic': 8, 'fn': 295, 'function_object': 1}`）
- IDL `events`: **43**
- IDL `globals`: **1**（helix） · `properties`: **1**（api_version） · `api_version`: 1
- 分类计数：仅内部/诊断=16 · 保留(契约服务)=206 · 删除(旧路径)=1 · 改造(声明/消息)=82

核对命令（缺失/多余条目必须输出 0）：

```bash
python3 - <<'PY'
import json,re
idl=json.load(open("docs/protocol/helix-api.idl.json"))
doc=open("docs/plugin-redesign-inventory.md").read()
sec=re.split(r"\n## 1\. ", doc, maxsplit=1)[1].split("\n## 2. ")[0]
ids={(m["ns"]+"." if m.get("ns") else "")+m["name"] for m in idl["members"]}
listed=set(re.findall(r"^\| `([^`]+)` \|", sec, re.M))
print("missing", len(ids-listed), "extra", len(listed-ids))
PY
```

2026-12-19 执行输出：`missing 0 extra 0`。

## 1. `helix.*` 成员清单（每项一次分类）

| ID | kind | arity | caps | 分类 | 建议处理行 | 内置调用方(静态扫描) | 原实现位置 |
|---|---|---|---|---|---|---|---|
| `TABBAR_ID` | const | 0 | - | 仅内部/诊断 | 7 | - | helix-js/src/api.rs → API[305] (TABBAR_ID) |
| `begin_edit` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[211] (helix.begin_edit) |
| `buffer_open` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[221] (helix.buffer_open) |
| `by_path` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[213] (helix.by_path) |
| `cancel_defer` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | filetree | helix-js/src/api.rs → API[201] (helix.cancel_defer) |
| `close_panel` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree | helix-js/src/api.rs → API[245] (helix.close_panel) |
| `close_popup` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,which-key | helix-js/src/api.rs → API[242] (helix.close_popup) |
| `cmd` | fn | 2 | editor | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[139] (helix.cmd) |
| `command_args` | fn | 0 | - | 仅内部/诊断 | 7 | dapui,filetree,picker,plugin-manager,which-key | helix-js/src/api.rs → API[187] (helix.command_args) |
| `config_dir` | fn | 0 | - | 仅内部/诊断 | 7 | dashboard | helix-js/src/api.rs → API[188] (helix.config_dir) |
| `copy_plugin_file` | fn | 2 | fs_read,fs_write | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[195] (helix.copy_plugin_file) |
| `cwd` | fn | 0 | - | 保留(契约服务) | 7 | dapui,filetree,picker | helix-js/src/api.rs → API[189] (helix.cwd) |
| `defer` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | filetree,plugin-manager | helix-js/src/api.rs → API[200] (helix.defer) |
| `define_config` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | commandline,dapui,dashboard,filetree,statusline,terminal,which-key | helix-js/src/api.rs → API[261] (helix.define_config) |
| `diagnostics` | fn | 0 | - | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[259] (helix.diagnostics) |
| `echo` | fn | 1 | - | 保留(契约服务) | 7 | arsenal,dapui,dashboard,filetree,picker,plugin-manager,terminal,tutor,which-key,widgets | helix-js/src/api.rs → API[172] (helix.echo) |
| `el` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,dapui,filetree,which-key,widgets | helix-js/src/api.rs → API[251] (helix.el) |
| `end_edit` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[212] (helix.end_edit) |
| `export` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree,which-key,widgets | helix-js/src/api.rs → API[180] (helix.export) |
| `get_component_state` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[222] (helix.get_component_state) |
| `get_config` | fn | 2 | - | 保留(契约服务) | 7 | commandline,dapui,dashboard,filetree,statusline,terminal,which-key | helix-js/src/api.rs → API[262] (helix.get_config) |
| `get_config_docs` | fn | 1 | - | 保留(契约服务) | 7 | statusline | helix-js/src/api.rs → API[263] (helix.get_config_docs) |
| `get_option` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[141] (helix.get_option) |
| `get_style` | fn | 1 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[267] (helix.get_style) |
| `glob_async` | fn | 1 | fs_read | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[207] (helix.glob_async) |
| `home_dir` | fn | 0 | - | 仅内部/诊断 | 7 | dapui | helix-js/src/api.rs → API[190] (helix.home_dir) |
| `input_badges` | fn | 0 | - | 仅内部/诊断 | 7 | statusline,which-key | helix-js/src/api.rs → API[79] (helix.input_badges) |
| `key` | fn | 1 | editor | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[140] (helix.key) |
| `key_frecency` | fn | 0 | - | 仅内部/诊断 | 7 | which-key | helix-js/src/api.rs → API[78] (helix.key_frecency) |
| `layout_resize` | fn | 3 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[257] (helix.layout_resize) |
| `layout_swap` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[258] (helix.layout_swap) |
| `lazy` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[181] (helix.lazy) |
| `load` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,dapui,filetree,widgets | helix-js/src/api.rs → API[179] (helix.load) |
| `loaded_plugins` | fn | 0 | - | 仅内部/诊断 | 7 | dapui,plugin-manager | helix-js/src/api.rs → API[196] (helix.loaded_plugins) |
| `log` | fn | 1 | - | 保留(契约服务) | 7 | statusline | helix-js/src/api.rs → API[173] (helix.log) |
| `map` | fn | 3 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree,terminal | helix-js/src/api.rs → API[178] (helix.map) |
| `mkdir_async` | fn | 1 | fs_write | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[205] (helix.mkdir_async) |
| `move_panel` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[249] (helix.move_panel) |
| `on` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree,statusline,terminal,which-key | helix-js/src/api.rs → API[177] (helix.on) |
| `open_file` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree,picker,tutor | helix-js/src/api.rs → API[185] (helix.open_file) |
| `open_panel` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree,widgets | helix-js/src/api.rs → API[244] (helix.open_panel) |
| `open_popup` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,dapui,dashboard,filetree,which-key | helix-js/src/api.rs → API[238] (helix.open_popup) |
| `open_terminal` | fn | 1 | process | 保留(契约服务) | 7 | dapui,terminal | helix-js/src/api.rs → API[228] (helix.open_terminal) |
| `path_join` | fn | 2 | - | 仅内部/诊断 | 7 | dashboard,filetree,picker,plugin-manager | helix-js/src/api.rs → API[202] (helix.path_join) |
| `path_name` | fn | 1 | - | 仅内部/诊断 | 7 | filetree,plugin-manager | helix-js/src/api.rs → API[204] (helix.path_name) |
| `path_parent` | fn | 1 | - | 仅内部/诊断 | 7 | filetree,statusline | helix-js/src/api.rs → API[203] (helix.path_parent) |
| `permissions` | fn | 0 | - | 仅内部/诊断 | 7 | plugin-manager,statusline | helix-js/src/api.rs → API[260] (helix.permissions) |
| `picker_state` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[248] (helix.picker_state) |
| `plugin` | function_object | 2 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,commandline,dapui,dashboard,filetree,picker,plugin-manager,statusline,terminal,tutor,which-key,widgets | helix-js/src/api.rs → API[303] (helix.plugin) |
| `plugins_dir` | fn | 0 | - | 仅内部/诊断 | 7 | filetree,plugin-manager | helix-js/src/api.rs → API[191] (helix.plugins_dir) |
| `popup_exists` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | arsenal | helix-js/src/api.rs → API[243] (helix.popup_exists) |
| `proc_stats` | fn | 0 | - | 仅内部/诊断 | 7 | statusline | helix-js/src/api.rs → API[300] (helix.proc_stats) |
| `quit` | fn | 0 | - | 保留(契约服务) | 7 | dashboard | helix-js/src/api.rs → API[175] (helix.quit) |
| `read_dir` | fn | 1 | fs_read | 保留(契约服务) | 7 | filetree,plugin-manager | helix-js/src/api.rs → API[184] (helix.read_dir) |
| `read_file` | fn | 1 | fs_read | 保留(契约服务) | 7 | dapui,filetree,plugin-manager,statusline | helix-js/src/api.rs → API[192] (helix.read_file) |
| `read_file_async` | fn | 1 | fs_read | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[198] (helix.read_file_async) |
| `read_tree` | fn | 2 | fs_read | 保留(契约服务) | 7 | filetree,picker | helix-js/src/api.rs → API[208] (helix.read_tree) |
| `register_command` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,dapui,dashboard,filetree,picker,plugin-manager,terminal,tutor,which-key | helix-js/src/api.rs → API[174] (helix.register_command) |
| `register_statusline_segment` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[254] (helix.register_statusline_segment) |
| `reload_plugins` | fn | 0 | - | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[176] (helix.reload_plugins) |
| `remove_plugin_file` | fn | 1 | fs_write | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[197] (helix.remove_plugin_file) |
| `reset_theme` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[266] (helix.reset_theme) |
| `resize_term` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[234] (helix.resize_term) |
| `revision` | fn | 0 | - | 仅内部/诊断 | 7 | - | helix-js/src/api.rs → API[247] (helix.revision) |
| `run` | fn | 1 | process | 删除(旧路径) | 4/5/6/7 | filetree,plugin-manager,terminal | helix-js/src/api.rs → API[183] (helix.run) |
| `run_async` | fn | 1 | process | 保留(契约服务) | 7 | filetree,picker,statusline | helix-js/src/api.rs → API[224] (helix.run_async) |
| `run_command` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree | helix-js/src/api.rs → API[182] (helix.run_command) |
| `runtime_path` | fn | 1 | - | 仅内部/诊断 | 7 | tutor | helix-js/src/api.rs → API[186] (helix.runtime_path) |
| `set_buffer_icon` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[214] (helix.set_buffer_icon) |
| `set_completion_icon` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[215] (helix.set_completion_icon) |
| `set_completion_render` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[250] (helix.set_completion_render) |
| `set_component_render` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[239] (helix.set_component_render) |
| `set_cursor` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | picker | helix-js/src/api.rs → API[216] (helix.set_cursor) |
| `set_diagnostic_icons` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[270] (helix.set_diagnostic_icons) |
| `set_highlight` | fn | 7 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[219] (helix.set_highlight) |
| `set_input_value` | fn | 3 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[252] (helix.set_input_value) |
| `set_keymap_hint` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | which-key | helix-js/src/api.rs → API[256] (helix.set_keymap_hint) |
| `set_option` | fn | 2 | editor | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[142] (helix.set_option) |
| `set_picker_render` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | picker | helix-js/src/api.rs → API[240] (helix.set_picker_render) |
| `set_prompt_render` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | commandline | helix-js/src/api.rs → API[241] (helix.set_prompt_render) |
| `set_readonly` | fn | 2 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[81] (helix.set_readonly) |
| `set_register` | fn | 2 | - | 保留(契约服务) | 7 | arsenal,dapui | helix-js/src/api.rs → API[80] (helix.set_register) |
| `set_selection` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[217] (helix.set_selection) |
| `set_statusline` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | statusline | helix-js/src/api.rs → API[253] (helix.set_statusline) |
| `set_terminal_mode` | fn | 2 | - | 保留(契约服务) | 7 | terminal | helix-js/src/api.rs → API[231] (helix.set_terminal_mode) |
| `set_theme` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[265] (helix.set_theme) |
| `set_theme_name` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[269] (helix.set_theme_name) |
| `set_virtual_text` | fn | 5 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[218] (helix.set_virtual_text) |
| `settings` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[264] (helix.settings) |
| `spawn` | fn | 1 | process | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[225] (helix.spawn) |
| `split` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[220] (helix.split) |
| `stat_async` | fn | 1 | fs_read | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[206] (helix.stat_async) |
| `statusline_segment` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | statusline | helix-js/src/api.rs → API[255] (helix.statusline_segment) |
| `term_clear` | fn | 1 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[232] (helix.term_clear) |
| `term_close` | fn | 1 | - | 保留(契约服务) | 7 | terminal | helix-js/src/api.rs → API[236] (helix.term_close) |
| `term_feed` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[229] (helix.term_feed) |
| `term_kill` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[227] (helix.term_kill) |
| `term_list` | fn | 0 | - | 保留(契约服务) | 7 | dapui,terminal | helix-js/src/api.rs → API[235] (helix.term_list) |
| `term_resize` | fn | 3 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[237] (helix.term_resize) |
| `term_save` | fn | 2 | - | 保留(契约服务) | 7 | terminal | helix-js/src/api.rs → API[233] (helix.term_save) |
| `term_show` | fn | 2 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[230] (helix.term_show) |
| `term_state` | fn | 3 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[223] (helix.term_state) |
| `term_write` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[226] (helix.term_write) |
| `theme_info` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[268] (helix.theme_info) |
| `unwatch` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[210] (helix.unwatch) |
| `viewport` | fn | 0 | - | 仅内部/诊断 | 7 | arsenal,dapui,dashboard,filetree,which-key | helix-js/src/api.rs → API[246] (helix.viewport) |
| `watch` | fn | 2 | fs_read | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[209] (helix.watch) |
| `write_file` | fn | 2 | fs_write | 保留(契约服务) | 7 | dapui,filetree,plugin-manager | helix-js/src/api.rs → API[193] (helix.write_file) |
| `write_file_async` | fn | 2 | fs_write | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[199] (helix.write_file_async) |
| `write_plugin_file` | fn | 2 | fs_write | 保留(契约服务) | 7 | filetree,plugin-manager | helix-js/src/api.rs → API[194] (helix.write_plugin_file) |
| `buffer.current` | fn | 0 | - | 保留(契约服务) | 7 | dapui,filetree,statusline | helix-js/src/api.rs → API[105] (helix.buffer.current) |
| `buffer.current_ref` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[115] (helix.buffer.current_ref) |
| `buffer.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[116] (helix.buffer.describe) |
| `buffer.focus` | fn | 1 | - | 保留(契约服务) | 7 | picker | helix-js/src/api.rs → API[106] (helix.buffer.focus) |
| `buffer.list` | fn | 0 | - | 保留(契约服务) | 7 | dapui,filetree,picker,statusline | helix-js/src/api.rs → API[104] (helix.buffer.list) |
| `buffer.move` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[113] (helix.buffer.move) |
| `buffer.ref` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[114] (helix.buffer.ref) |
| `buffer.save` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[118] (helix.buffer.save) |
| `buffer.set_readonly` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[119] (helix.buffer.set_readonly) |
| `buffer.set_selection` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[117] (helix.buffer.set_selection) |
| `buffer.text` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[120] (helix.buffer.text) |
| `command.advice_list` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[138] (helix.command.advice_list) |
| `command.advise` | fn | 2 | editor | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[135] (helix.command.advise) |
| `command.define` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[132] (helix.command.define) |
| `command.get` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[131] (helix.command.get) |
| `command.list` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | plugin-manager | helix-js/src/api.rs → API[130] (helix.command.list) |
| `command.override` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[133] (helix.command.override) |
| `command.override_native` | fn | 2 | editor | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[137] (helix.command.override_native) |
| `command.run` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[134] (helix.command.run) |
| `command.unadvise` | fn | 2 | editor | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[136] (helix.command.unadvise) |
| `content.buffer` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[286] (helix.content.buffer) |
| `content.close` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[290] (helix.content.close) |
| `content.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[289] (helix.content.describe) |
| `content.get` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[288] (helix.content.get) |
| `content.list` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[287] (helix.content.list) |
| `content.providers` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[285] (helix.content.providers) |
| `content.register_provider` | fn | 1 | - | 保留(契约服务) | 7 | filetree,terminal | helix-js/src/api.rs → API[283] (helix.content.register_provider) |
| `content.unregister_provider` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[284] (helix.content.unregister_provider) |
| `dap.attach` | fn | 3 | process | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[4] (helix.dap.attach) |
| `dap.breakpoint_locations` | fn | 3 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[31] (helix.dap.breakpoint_locations) |
| `dap.clear_breakpoints` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[37] (helix.dap.clear_breakpoints) |
| `dap.completions` | fn | 4 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[29] (helix.dap.completions) |
| `dap.configs` | fn | 0 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[1] (helix.dap.configs) |
| `dap.continue` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[9] (helix.dap.continue) |
| `dap.data_breakpoint_info` | fn | 4 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[22] (helix.dap.data_breakpoint_info) |
| `dap.disassemble` | fn | 5 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[19] (helix.dap.disassemble) |
| `dap.eval` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[18] (helix.dap.eval) |
| `dap.exception_info` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[30] (helix.dap.exception_info) |
| `dap.launch` | fn | 3 | process | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[3] (helix.dap.launch) |
| `dap.list_breakpoints` | fn | 1 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[2] (helix.dap.list_breakpoints) |
| `dap.loaded_sources` | fn | 1 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[27] (helix.dap.loaded_sources) |
| `dap.modules` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[26] (helix.dap.modules) |
| `dap.next` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[13] (helix.dap.next) |
| `dap.pause` | fn | 2 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[10] (helix.dap.pause) |
| `dap.read_memory` | fn | 4 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[20] (helix.dap.read_memory) |
| `dap.remove_breakpoint` | fn | 2 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[36] (helix.dap.remove_breakpoint) |
| `dap.reply_run_in_terminal` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[39] (helix.dap.reply_run_in_terminal) |
| `dap.request` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[40] (helix.dap.request) |
| `dap.restart` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[8] (helix.dap.restart) |
| `dap.reverse_continue` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[33] (helix.dap.reverse_continue) |
| `dap.scopes` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[16] (helix.dap.scopes) |
| `dap.sessions` | fn | 0 | - | 保留(契约服务) | 6d | dapui,statusline | helix-js/src/api.rs → API[0] (helix.dap.sessions) |
| `dap.set_breakpoint` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[35] (helix.dap.set_breakpoint) |
| `dap.set_data_breakpoints` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[23] (helix.dap.set_data_breakpoints) |
| `dap.set_exception_breakpoints` | fn | 1 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[38] (helix.dap.set_exception_breakpoints) |
| `dap.set_expression` | fn | 4 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[32] (helix.dap.set_expression) |
| `dap.set_function_breakpoints` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[24] (helix.dap.set_function_breakpoints) |
| `dap.set_instruction_breakpoints` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[25] (helix.dap.set_instruction_breakpoints) |
| `dap.set_variable` | fn | 4 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[28] (helix.dap.set_variable) |
| `dap.stack_frames` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[15] (helix.dap.stack_frames) |
| `dap.step_in` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[11] (helix.dap.step_in) |
| `dap.step_out` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[12] (helix.dap.step_out) |
| `dap.switch_frame` | fn | 1 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[7] (helix.dap.switch_frame) |
| `dap.switch_session` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[6] (helix.dap.switch_session) |
| `dap.terminate` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[5] (helix.dap.terminate) |
| `dap.terminate_threads` | fn | 2 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[34] (helix.dap.terminate_threads) |
| `dap.threads` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[14] (helix.dap.threads) |
| `dap.variables` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[17] (helix.dap.variables) |
| `dap.write_memory` | fn | 5 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[21] (helix.dap.write_memory) |
| `dialog.confirm` | fn | 1 | - | 保留(契约服务) | 7 | dapui,filetree | helix-js/src/api.rs → API[282] (helix.dialog.confirm) |
| `dialog.panel` | fn | 1 | - | 保留(契约服务) | 7 | arsenal | helix-js/src/api.rs → API[280] (helix.dialog.panel) |
| `dialog.prompt` | fn | 1 | - | 保留(契约服务) | 7 | dapui,filetree | helix-js/src/api.rs → API[279] (helix.dialog.prompt) |
| `dialog.select` | fn | 1 | - | 保留(契约服务) | 7 | arsenal,dapui | helix-js/src/api.rs → API[281] (helix.dialog.select) |
| `draw.braille` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[164] (helix.draw.braille) |
| `draw.done` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | commandline,dapui,filetree,picker | helix-js/src/api.rs → API[168] (helix.draw.done) |
| `draw.fill` | fn | 5 | - | 改造(声明/消息) | 4/5/6/7 | commandline,filetree,picker | helix-js/src/api.rs → API[160] (helix.draw.fill) |
| `draw.hline` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | commandline,dapui,filetree,picker | helix-js/src/api.rs → API[161] (helix.draw.hline) |
| `draw.pop` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | filetree,picker | helix-js/src/api.rs → API[167] (helix.draw.pop) |
| `draw.push_clip` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | picker | helix-js/src/api.rs → API[165] (helix.draw.push_clip) |
| `draw.push_scroll` | fn | 5 | - | 改造(声明/消息) | 4/5/6/7 | filetree | helix-js/src/api.rs → API[166] (helix.draw.push_scroll) |
| `draw.rect` | fn | 5 | - | 改造(声明/消息) | 4/5/6/7 | commandline,picker | helix-js/src/api.rs → API[159] (helix.draw.rect) |
| `draw.text` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | commandline,dapui,filetree,picker | helix-js/src/api.rs → API[163] (helix.draw.text) |
| `draw.vline` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | picker | helix-js/src/api.rs → API[162] (helix.draw.vline) |
| `fold.close` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[109] (helix.fold.close) |
| `fold.close_all` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[112] (helix.fold.close_all) |
| `fold.list` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[107] (helix.fold.list) |
| `fold.open` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[108] (helix.fold.open) |
| `fold.open_all` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[111] (helix.fold.open_all) |
| `fold.toggle` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[110] (helix.fold.toggle) |
| `fuzzy.drop` | fn | 1 | - | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[103] (helix.fuzzy.drop) |
| `fuzzy.run` | fn | 3 | - | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[102] (helix.fuzzy.run) |
| `fuzzy.session` | fn | 1 | - | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[101] (helix.fuzzy.session) |
| `icons.completion` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[277] (helix.icons.completion) |
| `icons.diagnostic` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | statusline | helix-js/src/api.rs → API[274] (helix.icons.diagnostic) |
| `icons.dir` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | filetree | helix-js/src/api.rs → API[272] (helix.icons.dir) |
| `icons.enabled` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[278] (helix.icons.enabled) |
| `icons.file` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | filetree,statusline | helix-js/src/api.rs → API[271] (helix.icons.file) |
| `icons.git` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[275] (helix.icons.git) |
| `icons.mode` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[273] (helix.icons.mode) |
| `icons.sys` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | statusline | helix-js/src/api.rs → API[276] (helix.icons.sys) |
| `keymap.active_scope` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | which-key | helix-js/src/api.rs → API[298] (helix.keymap.active_scope) |
| `keymap.hints` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | filetree,which-key | helix-js/src/api.rs → API[296] (helix.keymap.hints) |
| `keymap.layers` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[293] (helix.keymap.layers) |
| `keymap.list` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[291] (helix.keymap.list) |
| `keymap.lookup` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[292] (helix.keymap.lookup) |
| `keymap.resolve` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree | helix-js/src/api.rs → API[295] (helix.keymap.resolve) |
| `keymap.scope` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree | helix-js/src/api.rs → API[294] (helix.keymap.scope) |
| `keymap.scope_entries` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | which-key | helix-js/src/api.rs → API[297] (helix.keymap.scope_entries) |
| `keymap.unregister` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[299] (helix.keymap.unregister) |
| `layout.delete` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[98] (helix.layout.delete) |
| `layout.get` | fn | 0 | - | 保留(契约服务) | 7 | dapui,statusline,which-key | helix-js/src/api.rs → API[93] (helix.layout.get) |
| `layout.list` | fn | 0 | - | 保留(契约服务) | 7 | dashboard | helix-js/src/api.rs → API[97] (helix.layout.list) |
| `layout.load` | fn | 1 | - | 保留(契约服务) | 7 | dashboard | helix-js/src/api.rs → API[96] (helix.layout.load) |
| `layout.restore` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[94] (helix.layout.restore) |
| `layout.save` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[95] (helix.layout.save) |
| `lsp.code_actions` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[47] (helix.lsp.code_actions) |
| `lsp.completion` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[42] (helix.lsp.completion) |
| `lsp.document_symbols` | fn | 1 | - | 保留(契约服务) | 4/7 | picker | helix-js/src/api.rs → API[44] (helix.lsp.document_symbols) |
| `lsp.execute_code_action` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[48] (helix.lsp.execute_code_action) |
| `lsp.format` | fn | 0 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[45] (helix.lsp.format) |
| `lsp.goto_definition` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[43] (helix.lsp.goto_definition) |
| `lsp.hover` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[41] (helix.lsp.hover) |
| `lsp.register_server` | fn | 1 | editor | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[50] (helix.lsp.register_server) |
| `lsp.rename` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[46] (helix.lsp.rename) |
| `lsp.request` | fn | 2 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[49] (helix.lsp.request) |
| `lsp.unregister_server` | fn | 1 | editor | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[51] (helix.lsp.unregister_server) |
| `objects.alive` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[148] (helix.objects.alive) |
| `objects.current` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[146] (helix.objects.current) |
| `objects.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[147] (helix.objects.describe) |
| `objects.get` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[145] (helix.objects.get) |
| `objects.kinds` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[143] (helix.objects.kinds) |
| `objects.list` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[144] (helix.objects.list) |
| `objects.relations` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[149] (helix.objects.relations) |
| `pane.close` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[76] (helix.pane.close) |
| `pane.content` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[69] (helix.pane.content) |
| `pane.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[68] (helix.pane.describe) |
| `pane.embed` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[75] (helix.pane.embed) |
| `pane.equalize` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[91] (helix.pane.equalize) |
| `pane.fix` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[92] (helix.pane.fix) |
| `pane.float` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[74] (helix.pane.float) |
| `pane.focus` | fn | 1 | - | 保留(契约服务) | 7 | dapui,filetree | helix-js/src/api.rs → API[77] (helix.pane.focus) |
| `pane.focus_dir` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[84] (helix.pane.focus_dir) |
| `pane.focus_panel` | fn | 1 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[82] (helix.pane.focus_panel) |
| `pane.info` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[66] (helix.pane.info) |
| `pane.list` | fn | 0 | - | 保留(契约服务) | 7 | dapui,which-key | helix-js/src/api.rs → API[64] (helix.pane.list) |
| `pane.minimize` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[90] (helix.pane.minimize) |
| `pane.move` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[85] (helix.pane.move) |
| `pane.move_into` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[86] (helix.pane.move_into) |
| `pane.open` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[65] (helix.pane.open) |
| `pane.pin` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[73] (helix.pane.pin) |
| `pane.raise` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[72] (helix.pane.raise) |
| `pane.ref` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[67] (helix.pane.ref) |
| `pane.resize` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[87] (helix.pane.resize) |
| `pane.set_buffer` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[71] (helix.pane.set_buffer) |
| `pane.set_content` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[70] (helix.pane.set_content) |
| `pane.set_debug_keys` | fn | 2 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[83] (helix.pane.set_debug_keys) |
| `pane.unzoom` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[89] (helix.pane.unzoom) |
| `pane.zoom` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[88] (helix.pane.zoom) |
| `pane_mode.current` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[99] (helix.pane_mode.current) |
| `pane_mode.keymap` | fn | 0 | - | 保留(契约服务) | 7 | which-key | helix-js/src/api.rs → API[100] (helix.pane_mode.keymap) |
| `picker.define` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree,picker | helix-js/src/api.rs → API[52] (helix.picker.define) |
| `picker.run` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree,picker | helix-js/src/api.rs → API[53] (helix.picker.run) |
| `plugin.manifests` | fn | 0 | - | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[302] (helix.plugin.manifests) |
| `plugin.unload` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[301] (helix.plugin.unload) |
| `server.doctor` | fn | 1 | process | 保留(契约服务) | 6c | arsenal | helix-js/src/api.rs → API[60] (helix.server.doctor) |
| `server.install` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[56] (helix.server.install) |
| `server.list` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[54] (helix.server.list) |
| `server.log` | fn | 1 | process | 保留(契约服务) | 6c | arsenal | helix-js/src/api.rs → API[61] (helix.server.log) |
| `server.remove` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[58] (helix.server.remove) |
| `server.rows` | fn | 1 | process | 保留(契约服务) | 6c | arsenal | helix-js/src/api.rs → API[62] (helix.server.rows) |
| `server.search` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[55] (helix.server.search) |
| `server.status` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[59] (helix.server.status) |
| `server.task` | fn | 2 | process | 保留(契约服务) | 6c | arsenal | helix-js/src/api.rs → API[63] (helix.server.task) |
| `server.update` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[57] (helix.server.update) |
| `stack.activate` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[157] (helix.stack.activate) |
| `stack.create` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[156] (helix.stack.create) |
| `stack.list` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[155] (helix.stack.list) |
| `stack.remove` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[158] (helix.stack.remove) |
| `text.pad` | fn | 3 | - | 保留(契约服务) | 7 | arsenal,dapui | helix-js/src/api.rs → API[171] (helix.text.pad) |
| `text.truncate` | fn | 2 | - | 保留(契约服务) | 7 | arsenal,commandline,dapui,picker,which-key | helix-js/src/api.rs → API[170] (helix.text.truncate) |
| `text.width` | fn | 1 | - | 保留(契约服务) | 7 | arsenal,commandline,dapui,filetree,picker,which-key | helix-js/src/api.rs → API[169] (helix.text.width) |
| `var.get` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[150] (helix.var.get) |
| `var.list` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[153] (helix.var.list) |
| `var.ref` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[154] (helix.var.ref) |
| `var.set` | fn | 3 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[151] (helix.var.set) |
| `var.unset` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[152] (helix.var.unset) |
| `window.current` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[122] (helix.window.current) |
| `window.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[125] (helix.window.describe) |
| `window.focus` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[126] (helix.window.focus) |
| `window.get` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[124] (helix.window.get) |
| `window.list` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[121] (helix.window.list) |
| `window.ref` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[123] (helix.window.ref) |
| `window.selection` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[128] (helix.window.selection) |
| `window.set_buffer` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[127] (helix.window.set_buffer) |
| `window.set_selection` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[129] (helix.window.set_selection) |

## 2. 事件清单（43）

| 事件 | 分类 | 订阅插件(静态扫描) |
|---|---|---|
| `save` | 保留(订阅) | - |
| `mode-change` | 保留(订阅) | - |
| `cwd-change` | 保留(订阅) | filetree,statusline |
| `buffer-open` | 保留(订阅) | filetree,statusline,terminal |
| `buffer-close` | 保留(订阅) | filetree |
| `doc-change` | 保留(订阅) | - |
| `theme-change` | 保留(订阅) | dapui |
| `term-open` | 保留(订阅) | - |
| `term-activity` | 保留(订阅) | dapui |
| `term-mode-change` | 保留(订阅) | - |
| `term-exit` | 保留(订阅) | - |
| `term-close` | 保留(订阅) | - |
| `term-resize` | 保留(订阅) | - |
| `term-title` | 保留(订阅) | - |
| `term-key` | 保留(订阅) | - |
| `component-event` | 改造(合并进 surface_input) | - |
| `lsp-diagnostics` | 保留(订阅) | filetree |
| `cursor-move` | 保留(订阅) | - |
| `selection-change` | 保留(订阅) | - |
| `pane-mode-change` | 保留(订阅) | which-key |
| `content-open` | 保留(订阅) | - |
| `content-close` | 保留(订阅) | - |
| `content-focus` | 保留(订阅) | - |
| `content-blur` | 保留(订阅) | - |
| `pane-content-change` | 保留(订阅) | - |
| `layout-change` | 保留(订阅) | - |
| `workspace-change` | 保留(订阅) | dapui |
| `startup` | 保留(订阅) | dapui,dashboard |
| `dap-session` | 保留(订阅) | dapui |
| `dap-stopped` | 保留(订阅) | dapui |
| `dap-continued` | 保留(订阅) | dapui |
| `dap-exited` | 保留(订阅) | dapui |
| `dap-terminated` | 保留(订阅) | dapui |
| `dap-output` | 保留(订阅) | dapui |
| `dap-thread` | 保留(订阅) | - |
| `dap-breakpoint` | 保留(订阅) | - |
| `dap-breakpoints` | 保留(订阅) | dapui |
| `dap-progress` | 保留(订阅) | - |
| `dap-invalidated` | 保留(订阅) | dapui |
| `dap-process` | 保留(订阅) | dapui |
| `dap-module` | 保留(订阅) | dapui |
| `dap-loaded-source` | 保留(订阅) | dapui |
| `dap-run-in-terminal` | 保留(订阅) | dapui |

## 3. 协议 v1 消息变体处置

| 方向 | 变体 | v2 处置 |
|---|---|---|
| host→plugin | `Init` | 保留并扩展（v2 同一语义，双传输共用） |
| host→plugin | `Activate` | 保留并扩展（v2 同一语义，双传输共用） |
| host→plugin | `Command` | 保留并扩展（v2 同一语义，双传输共用） |
| host→plugin | `Event` | 保留并扩展（v2 同一语义，双传输共用） |
| host→plugin | `UiInput` | 合并为 `surface_input`（按键/粘贴/节点事件按帧打包） |
| host→plugin | `UiPaste` | 合并为 `surface_input`（按键/粘贴/节点事件按帧打包） |
| host→plugin | `Statusline` | 保留语义，并入声明式状态栏分段求值 |
| host→plugin | `RenderSurface` | 删除（宿主不再回调 render；改为插件 `surface.update` 推送 keyed 树） |
| host→plugin | `Deactivate` | 保留并扩展（v2 同一语义，双传输共用） |
| plugin→host | `CapRequest` | 保留（宿主侧能力检查不变） |
| plugin→host | `FsRead` | 保留（宿主侧能力检查不变） |
| plugin→host | `FsWrite` | 保留（宿主侧能力检查不变） |
| plugin→host | `ProcessRun` | 保留（宿主侧能力检查不变） |
| plugin→host | `UiPopup` | 改造为 `surface.declare` / `surface.update` 与 manifest `contributes.statusline` |
| plugin→host | `UiPanel` | 改造为 `surface.declare` / `surface.update` 与 manifest `contributes.statusline` |
| plugin→host | `UiStatusline` | 改造为 `surface.declare` / `surface.update` 与 manifest `contributes.statusline` |
| plugin→host | `KeymapBind` | 改造：静态键位走 manifest `contributes.keymaps`，运行期走 `keymap.bind` 消息 |
| plugin→host | `ConfigGet` | 保留（宿主侧能力检查不变） |
| plugin→host | `StateSnapshot` | 改造为 `subscribe` + `snapshot_delta`（按 revision 增量） |

新增 v2 消息：host→plugin `SnapshotDelta`；plugin→host `Subscribe` / `Unsubscribe` / `EditPropose` / `SurfaceDeclare` / `SurfaceUpdate` / `Log`；错误码新增 `StaleRevision`。

## 4. `plugin.json` 字段（v1 → v2）

| 字段 | 现状 | v2 处置 |
|---|---|---|
| `name` / `version` / `deps` / `runtime` / `permissions` | 12 个内置 manifest 均有（部分有 version） | 保留；`version` 必填建议 |
| `schema_version` | 全部为 1 | 升为 2；v1 拒绝并提示迁移 |
| `main` | 仅 tutor 有 `contributes`/`activationEvents`，其余无 | 正式字段，缺省 `plugin.js` |
| `min_editor` | 无 | 新增可选 |
| `activationEvents` | 仅 tutor 有 | 正式字段，白名单校验 |
| `contributes`（commands/events/keymaps/statusline/settings） | 仅 tutor 有简版；其余插件靠运行期 `helix.plugin()`/`helix.register_command`/`helix.map` | 启动唯一事实来源；运行期 `helix.plugin()` 降级为校验 |

## 5. 内置插件静态依赖摘要（按批次）

> 另：`helix.plugin.install/update/remove` 由 `plugins/plugin-manager/plugin.js` 提供，不在 IDL `members` 中（api-check 标注“插件提供”），归入 6a；`helix.setup` 为 bootstrap-only。

| 批次 | 插件 | 静态扫描到的旧 API 数量 | 迁入行 |
|---|---|---|---|
| 6a | `statusline` | 21 | 6a |
| 6a | `which-key` | 23 | 6a |
| 6a | `plugin-manager` | 21 | 6a |
| 6b | `filetree` | 56 | 6b |
| 6b | `terminal` | 14 | 6b |
| 6b | `tutor` | 5 | 6b |
| 6c | `picker` | 26 | 6c |
| 6c | `commandline` | 11 | 6c |
| 6c | `arsenal` | 18 | 6c |
| 不参与 | `dapui` | 78 | 用户 2026-12-19：不参与本次开发、后续删除 |
| 6d | `dashboard` | 18 | 6d |
| 6d | `widgets` | 6 | 6d |

## 6. 豁免清单

（行 7 收口时逐条填写；默认应为空。）

