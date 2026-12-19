// tutor/plugin.js — `:tutor`（教程），声明式 SDK 版本。
//
// 内容在 runtime/tutor；`runtime_file` effect 以 scratch 打开（不绑定路径），
// 用户 `:w` 不会覆盖随软件分发的原文件。
definePlugin({
  name: "tutor",
  commands: {
    tutor: {
      doc: "打开教程",
      run: () => [
        {
          type: "runtime_file",
          name: "tutor",
          scratch: true,
          missing: "找不到 runtime/tutor(安装不完整?)",
        },
      ],
    },
  },
});
