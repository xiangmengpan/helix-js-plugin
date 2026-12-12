# 用 debug-workspace 重新设计 dapui

> 目标：dapui 不再寄生在用户布局，而是拥有 debug workspace 的固定布局。
> 默认 `full`：右侧单面板（sections）+ 底部 Console；不使用 rail。

## 1. 用户可见

```text
:debug-start
  → 切到 debug workspace
  → 首次 stop（默认）打开：
       代码 | 右侧 Sessions/Stack/Variables/Watch
       ───────────────────────────────
       Output / REPL / Breakpoints

:dapui-layout full|compact|console
  full      右栏 + 底部 Console
  compact   只有右栏
  console   只有底部 Console

space G w   原工作区 ⇄ 调试工作区
```

右栏：

```text
#1 ⏸ Thread 3
▾ Call Stack
  ▶ add hello.c:4
    main hello.c:7
▾ Variables
  ▾ Locals
      a = 2 :int
▾ Watch
      total = 5 :int
```

- `Tab`/`S-Tab` 切换 section；`j/k` 当前 section 内移动；`T` 折叠。
- `Enter` 展开/切会话/跳栈帧；`w/W/d/e/y` 保持。
- 底部默认 `Output`；`Tab` 切 `Output/REPL/Breakpoints`。

## 2. 配置

```js
helix.setup({
  plugins: {
    dapui: {
      layout: "full",        // full | compact | console
      open_on: "first_stop", // first_stop | start
      panel_size: 40,
      bottom_size: 12,
      bottom_page: "output", // output | repl | breakpoints
    },
  },
});
```

现有 `auto_open` / `auto_open_bottom` 保留兼容，但新布局优先看 `layout`。

## 3. 核心能力

- `layout.get()` 快照增加 `workspace: "user" | "debug"`。
- 新事件 `workspace-change`：`{ active: "user"|"debug", debug_exists: bool }`。
- dapui 在 debug workspace 激活时应用 layout preset；在 user 时不动布局。
- 没有会话时手动 `:dapui` 仍开普通 split；有会话但在 user 时先切 debug。

## 4. 实现步骤

1. 核心：`sync_layout_cache` 写入 `workspace`；`EVENT_WHITELIST` 加 `workspace-change`；在 ensure/switch/release 发事件。
2. d.ts：补 `workspace` 字段和事件签名。
3. dapui：
   - 新配置 + `layout` preset。
   - `apply_layout()`：按 full/compact/console 打开右栏/底部。
   - `:dapui-layout` 命令。
   - `workspace-change` 监听。
   - 右栏 section 渲染与 `Tab` 焦点。
4. 文档：`docs/dap-usage.md` / `docs/plugin-api.md`；`A-1/A-2/A-d` 标为示例。
5. 测试：node 单测（preset/命令/事件）+ 全量回归。

## 5. 风险

- 不用 rail，避免 filetree 冲突。
- 没有会话时不进 debug preset。
- 小屏必须能用 compact/console。
- 多会话不重建布局。
