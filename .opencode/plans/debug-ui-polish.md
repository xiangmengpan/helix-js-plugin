# Debug UI / 手感优化

目标：在不改变现有工作区模型的前提下，提升“停下来时看得清、常用动作按得到、面板信息能快速消费”的体验。

## Batch 1：状态可见性与主流键位（先做）

- [x] 调试 HUD：状态栏显示 `#会话 状态 文件:行 函数 · 线程 · 停止原因`
  - `plugins/dapui/plugin.js` `statusline_segment`
  - 配置 `status_style = full | compact`
- [x] F5 / F10 / F11 / S-F11
  - F5：无会话 launch；暂停 continue；运行中提示
  - F10 = step over，F11 = step in，S-F11 = step out
  - 保留现有 F9 断点
- [x] F6 焦点循环：编辑器 → 变量树 → 底部 → 编辑器
  - dapui 注册 `dapui-focus-cycle` + `helix.map("normal","F6",...)`
  - 面板 `onKey` 也处理 F6（避免焦点在面板里失效）
- [x] `debug-switch-on-stop` 配置（默认 true）
  - 关闭后命中停止不强制切 debug workspace
- [x] Output 页 `/` 搜索、`C-l` 清空/清过滤、follow 状态显示

验收：
- 状态栏一眼看到停在哪个文件/函数/原因
- F5/F10/F11 在编辑器焦点下可用
- F6 可在编辑器、变量树、底部之间循环
- Output 可搜索和清空

## Batch 2：断点与求值

- [x] 断点启用/禁用
  - `Breakpoint.enabled` 默认 true
  - `source_breakpoints` 只发送 enabled
  - `apply_response` 只对 enabled 回填，避免错位
  - dapui 断点页 `Space`/`t` 切换；禁用显示独立符号
  - 新增 JS/核心 API 与测试
- [x] 断点持久化
  - 按工作区保存 `.helix/breakpoints.json`
  - 启动/打开工作区时加载；切换时保存
  - 条件/命中/日志/启用状态一并保存
- [x] 求值弹层
  - `K` / `:dapui-eval` 显示值 + 类型，可复制
  - 长值截断，Esc 关闭
- [x] Watch 编辑
  - 当前 `w` 添加、`W` 清空、`d` 删除；增加编辑当前表达式
- [x] 右侧面板自适应宽度
  - `panel_size` 支持百分比/小屏 clamp，保证编辑器至少 60 列

验收：
- 断点可以临时禁用而不删除，重启后仍在
- 光标下求值能在弹层里看完整结果
- Watch 可编辑
- 窄屏下 dapui 不把代码挤没

## Batch 3：细节与视觉

- [x] 栈帧预览：树里选中帧可预览源码位置
- [x] 异常信息：停止原因 `text/description` 进入 HUD/Output（可选 exceptionInfo）
- [x] 主题 scope：`dap.stopped` / `dap.running` / `dap.breakpoint.disabled`（未定义时回退）
- [x] 文档更新（`docs/dap-usage.md`、`docs/plugin-api.md`）
- [x] 回归：lib、node、integration；构建安装

## 约束

- 不修改 `docs/superpowers/**`、`docs/history/**`、`CHANGELOG.md`
- 每个 Batch 单独提交；文档随代码提交
- 保持现有 `space G` / `space B` / `F9` 行为兼容
