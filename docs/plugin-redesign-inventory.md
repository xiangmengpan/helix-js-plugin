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

| ID | kind | arity | caps | 分类 | 建议处理行 | 内置调用方(静态扫描) | 原实现位置 | 状态 |
|---|---|---|---|---|---|---|---|---|
| `TABBAR_ID` | const | 0 | - | 仅内部/诊断 | 7 | - | helix-js/src/api.rs → API[305] (TABBAR_ID) | 完成 |
| `begin_edit` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[211] (helix.begin_edit) | 完成 |
| `buffer_open` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[221] (helix.buffer_open) | 完成 |
| `by_path` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[213] (helix.by_path) | 完成 |
| `cancel_defer` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | filetree | helix-js/src/api.rs → API[201] (helix.cancel_defer) | 完成 |
| `close_panel` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree | helix-js/src/api.rs → API[245] (helix.close_panel) | 完成 |
| `close_popup` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,which-key | helix-js/src/api.rs → API[242] (helix.close_popup) | 完成 |
| `cmd` | fn | 2 | editor | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[139] (helix.cmd) | 完成 |
| `command_args` | fn | 0 | - | 仅内部/诊断 | 7 | dapui,filetree,picker,plugin-manager,which-key | helix-js/src/api.rs → API[187] (helix.command_args) | 完成 |
| `config_dir` | fn | 0 | - | 仅内部/诊断 | 7 | dashboard | helix-js/src/api.rs → API[188] (helix.config_dir) | 完成 |
| `copy_plugin_file` | fn | 2 | fs_read,fs_write | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[195] (helix.copy_plugin_file) | 完成 |
| `cwd` | fn | 0 | - | 保留(契约服务) | 7 | dapui,filetree,picker | helix-js/src/api.rs → API[189] (helix.cwd) | 完成 |
| `defer` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | filetree,plugin-manager | helix-js/src/api.rs → API[200] (helix.defer) | 完成 |
| `define_config` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | commandline,dapui,dashboard,filetree,statusline,terminal,which-key | helix-js/src/api.rs → API[261] (helix.define_config) | 完成 |
| `diagnostics` | fn | 0 | - | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[259] (helix.diagnostics) | 完成 |
| `echo` | fn | 1 | - | 保留(契约服务) | 7 | arsenal,dapui,dashboard,filetree,picker,plugin-manager,terminal,tutor,which-key,widgets | helix-js/src/api.rs → API[172] (helix.echo) | 完成 |
| `el` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,dapui,filetree,which-key,widgets | helix-js/src/api.rs → API[251] (helix.el) | 完成 |
| `end_edit` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[212] (helix.end_edit) | 完成 |
| `export` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree,which-key,widgets | helix-js/src/api.rs → API[180] (helix.export) | 完成 |
| `get_component_state` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[222] (helix.get_component_state) | 完成 |
| `get_config` | fn | 2 | - | 保留(契约服务) | 7 | commandline,dapui,dashboard,filetree,statusline,terminal,which-key | helix-js/src/api.rs → API[262] (helix.get_config) | 完成 |
| `get_config_docs` | fn | 1 | - | 保留(契约服务) | 7 | statusline | helix-js/src/api.rs → API[263] (helix.get_config_docs) | 完成 |
| `get_option` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[141] (helix.get_option) | 完成 |
| `get_style` | fn | 1 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[267] (helix.get_style) | 完成 |
| `glob_async` | fn | 1 | fs_read | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[207] (helix.glob_async) | 完成 |
| `home_dir` | fn | 0 | - | 仅内部/诊断 | 7 | dapui | helix-js/src/api.rs → API[190] (helix.home_dir) | 完成 |
| `input_badges` | fn | 0 | - | 仅内部/诊断 | 7 | statusline,which-key | helix-js/src/api.rs → API[79] (helix.input_badges) | 完成 |
| `key` | fn | 1 | editor | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[140] (helix.key) | 完成 |
| `key_frecency` | fn | 0 | - | 仅内部/诊断 | 7 | which-key | helix-js/src/api.rs → API[78] (helix.key_frecency) | 完成 |
| `layout_resize` | fn | 3 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[257] (helix.layout_resize) | 完成 |
| `layout_swap` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[258] (helix.layout_swap) | 完成 |
| `lazy` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[181] (helix.lazy) | 完成 |
| `load` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,dapui,filetree,widgets | helix-js/src/api.rs → API[179] (helix.load) | 完成 |
| `loaded_plugins` | fn | 0 | - | 仅内部/诊断 | 7 | dapui,plugin-manager | helix-js/src/api.rs → API[196] (helix.loaded_plugins) | 完成 |
| `log` | fn | 1 | - | 保留(契约服务) | 7 | statusline | helix-js/src/api.rs → API[173] (helix.log) | 完成 |
| `map` | fn | 3 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree,terminal | helix-js/src/api.rs → API[178] (helix.map) | 完成 |
| `mkdir_async` | fn | 1 | fs_write | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[205] (helix.mkdir_async) | 完成 |
| `move_panel` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[249] (helix.move_panel) | 完成 |
| `on` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree,statusline,terminal,which-key | helix-js/src/api.rs → API[177] (helix.on) | 完成 |
| `open_file` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree,picker,tutor | helix-js/src/api.rs → API[185] (helix.open_file) | 完成 |
| `open_panel` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree,widgets | helix-js/src/api.rs → API[244] (helix.open_panel) | 完成 |
| `open_popup` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,dapui,dashboard,filetree,which-key | helix-js/src/api.rs → API[238] (helix.open_popup) | 完成 |
| `open_terminal` | fn | 1 | process | 保留(契约服务) | 7 | dapui,terminal | helix-js/src/api.rs → API[228] (helix.open_terminal) | 完成 |
| `path_join` | fn | 2 | - | 仅内部/诊断 | 7 | dashboard,filetree,picker,plugin-manager | helix-js/src/api.rs → API[202] (helix.path_join) | 完成 |
| `path_name` | fn | 1 | - | 仅内部/诊断 | 7 | filetree,plugin-manager | helix-js/src/api.rs → API[204] (helix.path_name) | 完成 |
| `path_parent` | fn | 1 | - | 仅内部/诊断 | 7 | filetree,statusline | helix-js/src/api.rs → API[203] (helix.path_parent) | 完成 |
| `permissions` | fn | 0 | - | 仅内部/诊断 | 7 | plugin-manager,statusline | helix-js/src/api.rs → API[260] (helix.permissions) | 完成 |
| `picker_state` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[248] (helix.picker_state) | 完成 |
| `plugin` | function_object | 2 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,commandline,dapui,dashboard,filetree,picker,plugin-manager,statusline,terminal,tutor,which-key,widgets | helix-js/src/api.rs → API[303] (helix.plugin) | 完成 |
| `plugins_dir` | fn | 0 | - | 仅内部/诊断 | 7 | filetree,plugin-manager | helix-js/src/api.rs → API[191] (helix.plugins_dir) | 完成 |
| `popup_exists` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | arsenal | helix-js/src/api.rs → API[243] (helix.popup_exists) | 完成 |
| `proc_stats` | fn | 0 | - | 仅内部/诊断 | 7 | statusline | helix-js/src/api.rs → API[300] (helix.proc_stats) | 完成 |
| `quit` | fn | 0 | - | 保留(契约服务) | 7 | dashboard | helix-js/src/api.rs → API[175] (helix.quit) | 完成 |
| `read_dir` | fn | 1 | fs_read | 保留(契约服务) | 7 | filetree,plugin-manager | helix-js/src/api.rs → API[184] (helix.read_dir) | 完成 |
| `read_file` | fn | 1 | fs_read | 保留(契约服务) | 7 | dapui,filetree,plugin-manager,statusline | helix-js/src/api.rs → API[192] (helix.read_file) | 完成 |
| `read_file_async` | fn | 1 | fs_read | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[198] (helix.read_file_async) | 完成 |
| `read_tree` | fn | 2 | fs_read | 保留(契约服务) | 7 | filetree,picker | helix-js/src/api.rs → API[208] (helix.read_tree) | 完成 |
| `register_command` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | arsenal,dapui,dashboard,filetree,picker,plugin-manager,terminal,tutor,which-key | helix-js/src/api.rs → API[174] (helix.register_command) | 完成 |
| `register_statusline_segment` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[254] (helix.register_statusline_segment) | 完成 |
| `reload_plugins` | fn | 0 | - | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[176] (helix.reload_plugins) | 完成 |
| `remove_plugin_file` | fn | 1 | fs_write | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[197] (helix.remove_plugin_file) | 完成 |
| `reset_theme` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[266] (helix.reset_theme) | 完成 |
| `resize_term` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[234] (helix.resize_term) | 完成 |
| `revision` | fn | 0 | - | 仅内部/诊断 | 7 | - | helix-js/src/api.rs → API[247] (helix.revision) | 完成 |
| `run` | fn | 1 | process | 删除(旧路径) | 4/5/6/7 | filetree,plugin-manager,terminal | helix-js/src/api.rs → API[183] (helix.run) | 豁免 |
| `run_async` | fn | 1 | process | 保留(契约服务) | 7 | filetree,picker,statusline | helix-js/src/api.rs → API[224] (helix.run_async) | 完成 |
| `run_command` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree | helix-js/src/api.rs → API[182] (helix.run_command) | 完成 |
| `runtime_path` | fn | 1 | - | 仅内部/诊断 | 7 | tutor | helix-js/src/api.rs → API[186] (helix.runtime_path) | 完成 |
| `set_buffer_icon` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[214] (helix.set_buffer_icon) | 完成 |
| `set_completion_icon` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[215] (helix.set_completion_icon) | 完成 |
| `set_completion_render` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[250] (helix.set_completion_render) | 完成 |
| `set_component_render` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[239] (helix.set_component_render) | 完成 |
| `set_cursor` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | picker | helix-js/src/api.rs → API[216] (helix.set_cursor) | 完成 |
| `set_diagnostic_icons` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[270] (helix.set_diagnostic_icons) | 完成 |
| `set_highlight` | fn | 7 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[219] (helix.set_highlight) | 完成 |
| `set_input_value` | fn | 3 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[252] (helix.set_input_value) | 完成 |
| `set_keymap_hint` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | which-key | helix-js/src/api.rs → API[256] (helix.set_keymap_hint) | 完成 |
| `set_option` | fn | 2 | editor | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[142] (helix.set_option) | 完成 |
| `set_picker_render` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | picker | helix-js/src/api.rs → API[240] (helix.set_picker_render) | 完成 |
| `set_prompt_render` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | commandline | helix-js/src/api.rs → API[241] (helix.set_prompt_render) | 完成 |
| `set_readonly` | fn | 2 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[81] (helix.set_readonly) | 完成 |
| `set_register` | fn | 2 | - | 保留(契约服务) | 7 | arsenal,dapui | helix-js/src/api.rs → API[80] (helix.set_register) | 完成 |
| `set_selection` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[217] (helix.set_selection) | 完成 |
| `set_statusline` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | statusline | helix-js/src/api.rs → API[253] (helix.set_statusline) | 完成 |
| `set_terminal_mode` | fn | 2 | - | 保留(契约服务) | 7 | terminal | helix-js/src/api.rs → API[231] (helix.set_terminal_mode) | 完成 |
| `set_theme` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[265] (helix.set_theme) | 完成 |
| `set_theme_name` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[269] (helix.set_theme_name) | 完成 |
| `set_virtual_text` | fn | 5 | - | 改造(声明/消息) | 4/5/6/7 | dapui | helix-js/src/api.rs → API[218] (helix.set_virtual_text) | 完成 |
| `settings` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[264] (helix.settings) | 完成 |
| `spawn` | fn | 1 | process | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[225] (helix.spawn) | 完成 |
| `split` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[220] (helix.split) | 完成 |
| `stat_async` | fn | 1 | fs_read | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[206] (helix.stat_async) | 完成 |
| `statusline_segment` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | statusline | helix-js/src/api.rs → API[255] (helix.statusline_segment) | 完成 |
| `term_clear` | fn | 1 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[232] (helix.term_clear) | 完成 |
| `term_close` | fn | 1 | - | 保留(契约服务) | 7 | terminal | helix-js/src/api.rs → API[236] (helix.term_close) | 完成 |
| `term_feed` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[229] (helix.term_feed) | 完成 |
| `term_kill` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[227] (helix.term_kill) | 完成 |
| `term_list` | fn | 0 | - | 保留(契约服务) | 7 | dapui,terminal | helix-js/src/api.rs → API[235] (helix.term_list) | 完成 |
| `term_resize` | fn | 3 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[237] (helix.term_resize) | 完成 |
| `term_save` | fn | 2 | - | 保留(契约服务) | 7 | terminal | helix-js/src/api.rs → API[233] (helix.term_save) | 完成 |
| `term_show` | fn | 2 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[230] (helix.term_show) | 完成 |
| `term_state` | fn | 3 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[223] (helix.term_state) | 完成 |
| `term_write` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[226] (helix.term_write) | 完成 |
| `theme_info` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[268] (helix.theme_info) | 完成 |
| `unwatch` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[210] (helix.unwatch) | 完成 |
| `viewport` | fn | 0 | - | 仅内部/诊断 | 7 | arsenal,dapui,dashboard,filetree,which-key | helix-js/src/api.rs → API[246] (helix.viewport) | 完成 |
| `watch` | fn | 2 | fs_read | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[209] (helix.watch) | 完成 |
| `write_file` | fn | 2 | fs_write | 保留(契约服务) | 7 | dapui,filetree,plugin-manager | helix-js/src/api.rs → API[193] (helix.write_file) | 完成 |
| `write_file_async` | fn | 2 | fs_write | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[199] (helix.write_file_async) | 完成 |
| `write_plugin_file` | fn | 2 | fs_write | 保留(契约服务) | 7 | filetree,plugin-manager | helix-js/src/api.rs → API[194] (helix.write_plugin_file) | 完成 |
| `buffer.current` | fn | 0 | - | 保留(契约服务) | 7 | dapui,filetree,statusline | helix-js/src/api.rs → API[105] (helix.buffer.current) | 完成 |
| `buffer.current_ref` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[115] (helix.buffer.current_ref) | 完成 |
| `buffer.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[116] (helix.buffer.describe) | 完成 |
| `buffer.focus` | fn | 1 | - | 保留(契约服务) | 7 | picker | helix-js/src/api.rs → API[106] (helix.buffer.focus) | 完成 |
| `buffer.list` | fn | 0 | - | 保留(契约服务) | 7 | dapui,filetree,picker,statusline | helix-js/src/api.rs → API[104] (helix.buffer.list) | 完成 |
| `buffer.move` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[113] (helix.buffer.move) | 完成 |
| `buffer.ref` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[114] (helix.buffer.ref) | 完成 |
| `buffer.save` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[118] (helix.buffer.save) | 完成 |
| `buffer.set_readonly` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[119] (helix.buffer.set_readonly) | 完成 |
| `buffer.set_selection` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[117] (helix.buffer.set_selection) | 完成 |
| `buffer.text` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[120] (helix.buffer.text) | 完成 |
| `command.advice_list` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[138] (helix.command.advice_list) | 完成 |
| `command.advise` | fn | 2 | editor | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[135] (helix.command.advise) | 完成 |
| `command.define` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[132] (helix.command.define) | 完成 |
| `command.get` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[131] (helix.command.get) | 完成 |
| `command.list` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | plugin-manager | helix-js/src/api.rs → API[130] (helix.command.list) | 完成 |
| `command.override` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[133] (helix.command.override) | 完成 |
| `command.override_native` | fn | 2 | editor | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[137] (helix.command.override_native) | 完成 |
| `command.run` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[134] (helix.command.run) | 完成 |
| `command.unadvise` | fn | 2 | editor | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[136] (helix.command.unadvise) | 完成 |
| `content.buffer` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[286] (helix.content.buffer) | 完成 |
| `content.close` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[290] (helix.content.close) | 完成 |
| `content.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[289] (helix.content.describe) | 完成 |
| `content.get` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[288] (helix.content.get) | 完成 |
| `content.list` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[287] (helix.content.list) | 完成 |
| `content.providers` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[285] (helix.content.providers) | 完成 |
| `content.register_provider` | fn | 1 | - | 保留(契约服务) | 7 | filetree,terminal | helix-js/src/api.rs → API[283] (helix.content.register_provider) | 完成 |
| `content.unregister_provider` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[284] (helix.content.unregister_provider) | 完成 |
| `dap.attach` | fn | 3 | process | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[4] (helix.dap.attach) | 完成 |
| `dap.breakpoint_locations` | fn | 3 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[31] (helix.dap.breakpoint_locations) | 完成 |
| `dap.clear_breakpoints` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[37] (helix.dap.clear_breakpoints) | 完成 |
| `dap.completions` | fn | 4 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[29] (helix.dap.completions) | 完成 |
| `dap.configs` | fn | 0 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[1] (helix.dap.configs) | 完成 |
| `dap.continue` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[9] (helix.dap.continue) | 完成 |
| `dap.data_breakpoint_info` | fn | 4 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[22] (helix.dap.data_breakpoint_info) | 完成 |
| `dap.disassemble` | fn | 5 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[19] (helix.dap.disassemble) | 完成 |
| `dap.eval` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[18] (helix.dap.eval) | 完成 |
| `dap.exception_info` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[30] (helix.dap.exception_info) | 完成 |
| `dap.launch` | fn | 3 | process | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[3] (helix.dap.launch) | 完成 |
| `dap.list_breakpoints` | fn | 1 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[2] (helix.dap.list_breakpoints) | 完成 |
| `dap.loaded_sources` | fn | 1 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[27] (helix.dap.loaded_sources) | 完成 |
| `dap.modules` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[26] (helix.dap.modules) | 完成 |
| `dap.next` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[13] (helix.dap.next) | 完成 |
| `dap.pause` | fn | 2 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[10] (helix.dap.pause) | 完成 |
| `dap.read_memory` | fn | 4 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[20] (helix.dap.read_memory) | 完成 |
| `dap.remove_breakpoint` | fn | 2 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[36] (helix.dap.remove_breakpoint) | 完成 |
| `dap.reply_run_in_terminal` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[39] (helix.dap.reply_run_in_terminal) | 完成 |
| `dap.request` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[40] (helix.dap.request) | 完成 |
| `dap.restart` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[8] (helix.dap.restart) | 完成 |
| `dap.reverse_continue` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[33] (helix.dap.reverse_continue) | 完成 |
| `dap.scopes` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[16] (helix.dap.scopes) | 完成 |
| `dap.sessions` | fn | 0 | - | 保留(契约服务) | 6d | dapui,statusline | helix-js/src/api.rs → API[0] (helix.dap.sessions) | 完成 |
| `dap.set_breakpoint` | fn | 3 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[35] (helix.dap.set_breakpoint) | 完成 |
| `dap.set_data_breakpoints` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[23] (helix.dap.set_data_breakpoints) | 完成 |
| `dap.set_exception_breakpoints` | fn | 1 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[38] (helix.dap.set_exception_breakpoints) | 完成 |
| `dap.set_expression` | fn | 4 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[32] (helix.dap.set_expression) | 完成 |
| `dap.set_function_breakpoints` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[24] (helix.dap.set_function_breakpoints) | 完成 |
| `dap.set_instruction_breakpoints` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[25] (helix.dap.set_instruction_breakpoints) | 完成 |
| `dap.set_variable` | fn | 4 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[28] (helix.dap.set_variable) | 完成 |
| `dap.stack_frames` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[15] (helix.dap.stack_frames) | 完成 |
| `dap.step_in` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[11] (helix.dap.step_in) | 完成 |
| `dap.step_out` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[12] (helix.dap.step_out) | 完成 |
| `dap.switch_frame` | fn | 1 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[7] (helix.dap.switch_frame) | 完成 |
| `dap.switch_session` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[6] (helix.dap.switch_session) | 完成 |
| `dap.terminate` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[5] (helix.dap.terminate) | 完成 |
| `dap.terminate_threads` | fn | 2 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[34] (helix.dap.terminate_threads) | 完成 |
| `dap.threads` | fn | 1 | - | 保留(契约服务) | 6d | - | helix-js/src/api.rs → API[14] (helix.dap.threads) | 完成 |
| `dap.variables` | fn | 2 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[17] (helix.dap.variables) | 完成 |
| `dap.write_memory` | fn | 5 | - | 保留(契约服务) | 6d | dapui | helix-js/src/api.rs → API[21] (helix.dap.write_memory) | 完成 |
| `dialog.confirm` | fn | 1 | - | 保留(契约服务) | 7 | dapui,filetree | helix-js/src/api.rs → API[282] (helix.dialog.confirm) | 完成 |
| `dialog.panel` | fn | 1 | - | 保留(契约服务) | 7 | arsenal | helix-js/src/api.rs → API[280] (helix.dialog.panel) | 完成 |
| `dialog.prompt` | fn | 1 | - | 保留(契约服务) | 7 | dapui,filetree | helix-js/src/api.rs → API[279] (helix.dialog.prompt) | 完成 |
| `dialog.select` | fn | 1 | - | 保留(契约服务) | 7 | arsenal,dapui | helix-js/src/api.rs → API[281] (helix.dialog.select) | 完成 |
| `draw.braille` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[164] (helix.draw.braille) | 完成 |
| `draw.done` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | commandline,dapui,filetree,picker | helix-js/src/api.rs → API[168] (helix.draw.done) | 完成 |
| `draw.fill` | fn | 5 | - | 改造(声明/消息) | 4/5/6/7 | commandline,filetree,picker | helix-js/src/api.rs → API[160] (helix.draw.fill) | 完成 |
| `draw.hline` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | commandline,dapui,filetree,picker | helix-js/src/api.rs → API[161] (helix.draw.hline) | 完成 |
| `draw.pop` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | filetree,picker | helix-js/src/api.rs → API[167] (helix.draw.pop) | 完成 |
| `draw.push_clip` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | picker | helix-js/src/api.rs → API[165] (helix.draw.push_clip) | 完成 |
| `draw.push_scroll` | fn | 5 | - | 改造(声明/消息) | 4/5/6/7 | filetree | helix-js/src/api.rs → API[166] (helix.draw.push_scroll) | 完成 |
| `draw.rect` | fn | 5 | - | 改造(声明/消息) | 4/5/6/7 | commandline,picker | helix-js/src/api.rs → API[159] (helix.draw.rect) | 完成 |
| `draw.text` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | commandline,dapui,filetree,picker | helix-js/src/api.rs → API[163] (helix.draw.text) | 完成 |
| `draw.vline` | fn | 4 | - | 改造(声明/消息) | 4/5/6/7 | picker | helix-js/src/api.rs → API[162] (helix.draw.vline) | 完成 |
| `fold.close` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[109] (helix.fold.close) | 完成 |
| `fold.close_all` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[112] (helix.fold.close_all) | 完成 |
| `fold.list` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[107] (helix.fold.list) | 完成 |
| `fold.open` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[108] (helix.fold.open) | 完成 |
| `fold.open_all` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[111] (helix.fold.open_all) | 完成 |
| `fold.toggle` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[110] (helix.fold.toggle) | 完成 |
| `fuzzy.drop` | fn | 1 | - | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[103] (helix.fuzzy.drop) | 完成 |
| `fuzzy.run` | fn | 3 | - | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[102] (helix.fuzzy.run) | 完成 |
| `fuzzy.session` | fn | 1 | - | 保留(契约服务) | 7 | filetree | helix-js/src/api.rs → API[101] (helix.fuzzy.session) | 完成 |
| `icons.completion` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[277] (helix.icons.completion) | 完成 |
| `icons.diagnostic` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | statusline | helix-js/src/api.rs → API[274] (helix.icons.diagnostic) | 完成 |
| `icons.dir` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | filetree | helix-js/src/api.rs → API[272] (helix.icons.dir) | 完成 |
| `icons.enabled` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[278] (helix.icons.enabled) | 完成 |
| `icons.file` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | filetree,statusline | helix-js/src/api.rs → API[271] (helix.icons.file) | 完成 |
| `icons.git` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[275] (helix.icons.git) | 完成 |
| `icons.mode` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[273] (helix.icons.mode) | 完成 |
| `icons.sys` | dynamic | 1 | - | 改造(声明/消息) | 4/5/6/7 | statusline | helix-js/src/api.rs → API[276] (helix.icons.sys) | 完成 |
| `keymap.active_scope` | fn | 0 | - | 改造(声明/消息) | 4/5/6/7 | which-key | helix-js/src/api.rs → API[298] (helix.keymap.active_scope) | 完成 |
| `keymap.hints` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | filetree,which-key | helix-js/src/api.rs → API[296] (helix.keymap.hints) | 完成 |
| `keymap.layers` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[293] (helix.keymap.layers) | 完成 |
| `keymap.list` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[291] (helix.keymap.list) | 完成 |
| `keymap.lookup` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[292] (helix.keymap.lookup) | 完成 |
| `keymap.resolve` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree | helix-js/src/api.rs → API[295] (helix.keymap.resolve) | 完成 |
| `keymap.scope` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui,filetree | helix-js/src/api.rs → API[294] (helix.keymap.scope) | 完成 |
| `keymap.scope_entries` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | which-key | helix-js/src/api.rs → API[297] (helix.keymap.scope_entries) | 完成 |
| `keymap.unregister` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | - | helix-js/src/api.rs → API[299] (helix.keymap.unregister) | 完成 |
| `layout.delete` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[98] (helix.layout.delete) | 完成 |
| `layout.get` | fn | 0 | - | 保留(契约服务) | 7 | dapui,statusline,which-key | helix-js/src/api.rs → API[93] (helix.layout.get) | 完成 |
| `layout.list` | fn | 0 | - | 保留(契约服务) | 7 | dashboard | helix-js/src/api.rs → API[97] (helix.layout.list) | 完成 |
| `layout.load` | fn | 1 | - | 保留(契约服务) | 7 | dashboard | helix-js/src/api.rs → API[96] (helix.layout.load) | 完成 |
| `layout.restore` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[94] (helix.layout.restore) | 完成 |
| `layout.save` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[95] (helix.layout.save) | 完成 |
| `lsp.code_actions` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[47] (helix.lsp.code_actions) | 完成 |
| `lsp.completion` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[42] (helix.lsp.completion) | 完成 |
| `lsp.document_symbols` | fn | 1 | - | 保留(契约服务) | 4/7 | picker | helix-js/src/api.rs → API[44] (helix.lsp.document_symbols) | 完成 |
| `lsp.execute_code_action` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[48] (helix.lsp.execute_code_action) | 完成 |
| `lsp.format` | fn | 0 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[45] (helix.lsp.format) | 完成 |
| `lsp.goto_definition` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[43] (helix.lsp.goto_definition) | 完成 |
| `lsp.hover` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[41] (helix.lsp.hover) | 完成 |
| `lsp.register_server` | fn | 1 | editor | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[50] (helix.lsp.register_server) | 完成 |
| `lsp.rename` | fn | 1 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[46] (helix.lsp.rename) | 完成 |
| `lsp.request` | fn | 2 | - | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[49] (helix.lsp.request) | 完成 |
| `lsp.unregister_server` | fn | 1 | editor | 保留(契约服务) | 4/7 | - | helix-js/src/api.rs → API[51] (helix.lsp.unregister_server) | 完成 |
| `objects.alive` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[148] (helix.objects.alive) | 完成 |
| `objects.current` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[146] (helix.objects.current) | 完成 |
| `objects.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[147] (helix.objects.describe) | 完成 |
| `objects.get` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[145] (helix.objects.get) | 完成 |
| `objects.kinds` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[143] (helix.objects.kinds) | 完成 |
| `objects.list` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[144] (helix.objects.list) | 完成 |
| `objects.relations` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[149] (helix.objects.relations) | 完成 |
| `pane.close` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[76] (helix.pane.close) | 完成 |
| `pane.content` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[69] (helix.pane.content) | 完成 |
| `pane.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[68] (helix.pane.describe) | 完成 |
| `pane.embed` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[75] (helix.pane.embed) | 完成 |
| `pane.equalize` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[91] (helix.pane.equalize) | 完成 |
| `pane.fix` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[92] (helix.pane.fix) | 完成 |
| `pane.float` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[74] (helix.pane.float) | 完成 |
| `pane.focus` | fn | 1 | - | 保留(契约服务) | 7 | dapui,filetree | helix-js/src/api.rs → API[77] (helix.pane.focus) | 完成 |
| `pane.focus_dir` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[84] (helix.pane.focus_dir) | 完成 |
| `pane.focus_panel` | fn | 1 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[82] (helix.pane.focus_panel) | 完成 |
| `pane.info` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[66] (helix.pane.info) | 完成 |
| `pane.list` | fn | 0 | - | 保留(契约服务) | 7 | dapui,which-key | helix-js/src/api.rs → API[64] (helix.pane.list) | 完成 |
| `pane.minimize` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[90] (helix.pane.minimize) | 完成 |
| `pane.move` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[85] (helix.pane.move) | 完成 |
| `pane.move_into` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[86] (helix.pane.move_into) | 完成 |
| `pane.open` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[65] (helix.pane.open) | 完成 |
| `pane.pin` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[73] (helix.pane.pin) | 完成 |
| `pane.raise` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[72] (helix.pane.raise) | 完成 |
| `pane.ref` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[67] (helix.pane.ref) | 完成 |
| `pane.resize` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[87] (helix.pane.resize) | 完成 |
| `pane.set_buffer` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[71] (helix.pane.set_buffer) | 完成 |
| `pane.set_content` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[70] (helix.pane.set_content) | 完成 |
| `pane.set_debug_keys` | fn | 2 | - | 保留(契约服务) | 7 | dapui | helix-js/src/api.rs → API[83] (helix.pane.set_debug_keys) | 完成 |
| `pane.unzoom` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[89] (helix.pane.unzoom) | 完成 |
| `pane.zoom` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[88] (helix.pane.zoom) | 完成 |
| `pane_mode.current` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[99] (helix.pane_mode.current) | 完成 |
| `pane_mode.keymap` | fn | 0 | - | 保留(契约服务) | 7 | which-key | helix-js/src/api.rs → API[100] (helix.pane_mode.keymap) | 完成 |
| `picker.define` | fn | 2 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree,picker | helix-js/src/api.rs → API[52] (helix.picker.define) | 完成 |
| `picker.run` | fn | 1 | - | 改造(声明/消息) | 4/5/6/7 | dapui,dashboard,filetree,picker | helix-js/src/api.rs → API[53] (helix.picker.run) | 完成 |
| `plugin.manifests` | fn | 0 | - | 保留(契约服务) | 7 | plugin-manager | helix-js/src/api.rs → API[302] (helix.plugin.manifests) | 完成 |
| `plugin.unload` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[301] (helix.plugin.unload) | 完成 |
| `server.doctor` | fn | 1 | process | 保留(契约服务) | 6c | arsenal | helix-js/src/api.rs → API[60] (helix.server.doctor) | 完成 |
| `server.install` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[56] (helix.server.install) | 完成 |
| `server.list` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[54] (helix.server.list) | 完成 |
| `server.log` | fn | 1 | process | 保留(契约服务) | 6c | arsenal | helix-js/src/api.rs → API[61] (helix.server.log) | 完成 |
| `server.remove` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[58] (helix.server.remove) | 完成 |
| `server.rows` | fn | 1 | process | 保留(契约服务) | 6c | arsenal | helix-js/src/api.rs → API[62] (helix.server.rows) | 完成 |
| `server.search` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[55] (helix.server.search) | 完成 |
| `server.status` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[59] (helix.server.status) | 完成 |
| `server.task` | fn | 2 | process | 保留(契约服务) | 6c | arsenal | helix-js/src/api.rs → API[63] (helix.server.task) | 完成 |
| `server.update` | fn | 1 | process | 保留(契约服务) | 6c | - | helix-js/src/api.rs → API[57] (helix.server.update) | 完成 |
| `stack.activate` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[157] (helix.stack.activate) | 完成 |
| `stack.create` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[156] (helix.stack.create) | 完成 |
| `stack.list` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[155] (helix.stack.list) | 完成 |
| `stack.remove` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[158] (helix.stack.remove) | 完成 |
| `text.pad` | fn | 3 | - | 保留(契约服务) | 7 | arsenal,dapui | helix-js/src/api.rs → API[171] (helix.text.pad) | 完成 |
| `text.truncate` | fn | 2 | - | 保留(契约服务) | 7 | arsenal,commandline,dapui,picker,which-key | helix-js/src/api.rs → API[170] (helix.text.truncate) | 完成 |
| `text.width` | fn | 1 | - | 保留(契约服务) | 7 | arsenal,commandline,dapui,filetree,picker,which-key | helix-js/src/api.rs → API[169] (helix.text.width) | 完成 |
| `var.get` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[150] (helix.var.get) | 完成 |
| `var.list` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[153] (helix.var.list) | 完成 |
| `var.ref` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[154] (helix.var.ref) | 完成 |
| `var.set` | fn | 3 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[151] (helix.var.set) | 完成 |
| `var.unset` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[152] (helix.var.unset) | 完成 |
| `window.current` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[122] (helix.window.current) | 完成 |
| `window.describe` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[125] (helix.window.describe) | 完成 |
| `window.focus` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[126] (helix.window.focus) | 完成 |
| `window.get` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[124] (helix.window.get) | 完成 |
| `window.list` | fn | 0 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[121] (helix.window.list) | 完成 |
| `window.ref` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[123] (helix.window.ref) | 完成 |
| `window.selection` | fn | 1 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[128] (helix.window.selection) | 完成 |
| `window.set_buffer` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[127] (helix.window.set_buffer) | 完成 |
| `window.set_selection` | fn | 2 | - | 保留(契约服务) | 7 | - | helix-js/src/api.rs → API[129] (helix.window.set_selection) | 完成 |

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
| `library` | 无 | 新增可选；`true` ⇒ 库插件在调用方 Realm 加载 `exports`（如 `widgets`）；普通插件走协议运行时 |

## 5. 内置插件静态依赖摘要（按批次）

> 另：`helix.plugin.install/update/remove` 由 `plugins/plugin-manager/plugin.js` 提供，不在 IDL `members` 中（api-check 标注“插件提供”），归入 6a；`helix.setup` 为 bootstrap-only。

| 批次 | 插件 | 静态扫描到的旧 API 数量 | 迁入行 | 状态 |
|---|---|---|---|---|
| 6a | `statusline` | 21 | 6a | 完成 |
| 6a | `which-key` | 23 | 6a | 完成 |
| 6a | `plugin-manager` | 21 | 6a | 完成 |
| 6b | `filetree` | 56 | 6b | 完成 |
| 6b | `terminal` | 14 | 6b | 完成 |
| 6b | `tutor` | 5 | 6b | 完成 |
| 6c | `picker` | 26 | 6c | 完成 |
| 6c | `commandline` | 11 | 6c | 完成 |
| 6c | `arsenal` | 18 | 6c | 完成（含 server/dialog 协议桥与契约集成测试） |
| 不参与 | `dapui` | 78 | 用户 2026-12-19：不参与本次开发、后续删除 | 豁免 |
| 6d | `dashboard` | 18 | 6d | 完成 |
| 6d | `widgets` | 6 | 6d | 完成（`library: true` 调用方 Realm 加载） |

## 6. 豁免清单

| 项目 | 理由 | 处置/证据 |
|---|---|---|
| `dapui` | 用户 2026-12-19 明确不参与本次开发、后续删除 | 不改其 manifest/源码；豁免清单保留，旧加载路径保留 |
| `widgets` 库插件 | 导出同步构造函数，无法跨协议边界传递可调用函数 | manifest `"library": true`；调用方 Realm 经 `helix.load("widgets")` 加载 `definePlugin` exports；`builtin_manifests_align_and_load_inprocess` 通过 |
| `helix.run`（inventory 分类“删除(旧路径)”） | 仍是同步调试后门，且既有测试与 SDK `plugin.process.run` 封装在使用 | 标 `豁免`；新插件优先 `plugin.process.runAsync` |
| 无 manifest 的 `:plugin-load <file.js>` / `helix.load("legacy")` | 既有集成/单元测试夹具大量直接加载临时 `.js`（304 处 `plugin-load` 调用），删除会大范围删弱断言，按 spec §5 记录 | 内置插件已不经该路径（内置 manifest 走协议运行时）；新第三方插件必须带 `plugin.json` |
| 协议 v1 诊断变体（`UiInput` / `UiPaste` / `RenderSurface`、`UiPopup` / `UiPanel` / `UiStatusline` / `StateSnapshot`） | proxy 表面输入与兼容单测仍在使用；删除需新增 v2 surface 渲染请求语义 | 暂标豁免，后续单列跟进 |

## 7. 收口状态（行 7）

- 11 个内置插件（除 `dapui`）均带 manifest `schema_version: 2`，旧 API 直接调用静态扫描为 0；除 `widgets` 库插件外均由协议运行时加载（内置 `inprocess` 传输）。
- `docs/plugin-api.md` 顶部加入 breaking-change 提示；新增 [`plugin-migration-v2.md`](plugin-migration-v2.md)（manifest/API 替换表与迁移步骤）；更新 `plugin-isolation.md`、`plugin-layout.md`、`plugin-vs-core.md`、`docs/README.md` 索引。
- 协议 schema/TS 已由 `cargo xtask protocol-schema` 重新生成；`plugins/helix.d.ts` 由 `cargo xtask api-idl` 生成/校验。
- 豁免项见 §6；完整 F1–F4 门禁与独立复核见最终验证回执。

