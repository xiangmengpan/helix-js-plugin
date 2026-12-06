#!/usr/bin/env node
/// 插件 JS 语法检查（可复跑）。
///
/// 由来：插件目录里有过“机械替换把函数签名改坏”的事故，靠人记得检查不可靠。
/// 现在统一对 `plugins/**/*.js` 做语法解析；图标兼容壳已删除，签名检查随之移除。
///
/// 用法：`node plugins/tools/check_signatures.mjs`（退出码 0 = 全绿）

import { readFileSync, readdirSync, statSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
let bad = 0;
const fail = (m) => { console.log("  ✗ " + m); bad++; };
const ok = (m) => console.log("  ✓ " + m);

const files = [];
(function walk(d) {
  for (const e of readdirSync(d)) {
    const p = join(d, e);
    if (statSync(p).isDirectory()) {
      if (e !== "node_modules" && e !== "tools") walk(p);
    } else if (e.endsWith(".js") || e.endsWith(".mjs")) {
      files.push(p);
    }
  }
})(root);

console.log(`① 语法（${files.length} 个文件）`);
for (const f of files) {
  try {
    new (async function () {}).constructor(readFileSync(f, "utf8"));
  } catch (e) {
    fail(`${f.replace(root + "/", "")}: ${e.message}`);
  }
}
if (!bad) ok(`${files.length} 个文件语法均可解析 ✓`);

process.exit(bad ? 1 : 0);
