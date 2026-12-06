# API:进程执行与异步文件系统

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。

## 工作目录

### `helix.cwd()` — 当前工作目录（绝对路径，每次现取）

```js
const cwd = helix.cwd();   // 不缓存：:cd 之后立即变
```

- **不要**用 `helix.run("pwd")` 取 cwd：那需要 `process` 能力，而且旧习惯把它在加载时缓存一次 ⇒ `:cd` 之后永远陈旧。
- 需要**跟随**变更时监听 `cwd-change`（见 [`events.md`](events.md)）。
- 不要求任何能力（纯元信息，与 `helix.plugins_dir()` 同级）。
- 要**家目录**用 `helix.home_dir()`（跨平台：Unix `$HOME` / Windows `USERPROFILE`，定位不到返回 `null`）——
  **不要**写 `helix.run('printf %s "$HOME"')`：那只有 Unix 成立，Windows 上既没有 `printf` 也没有 `$HOME`。
- 相对路径（`read_dir(".")` / `read_tree(".")` / `run("rg …")` / `open_file("a.txt")`）一律基于**当前** cwd。

## 进程执行

### `helix.run(cmd)` — 同步（慎用）

同步执行并返回 stdout。**阻塞编辑器主线程**——只用于短命令。

**两种形态**，选错形是跨平台翻车的头号原因：

```js
// ① argv 形态：[可执行名, ...参数]，**不经 shell**。跨平台插件只用这种。
const out = helix.run(["git", "status", "--short"]);

// ② 字符串形态：过平台 shell（Unix `sh -c` / Windows `cmd /C`）
const out2 = helix.run("git status --short | head -5");
```

| 形态 | 行为 | 什么时候用 |
|---|---|---|
| `string[]` | `Command::new(argv[0]).args(argv[1..])`；**参数不拆词、不转义**；`argv[0]` 走 `PATH`（Windows 自动 PATHEXT） | **默认选它**，尤其要传含空格/引号/`%`/`$` 的字符串时 |
| `string` | Unix `sh -c <str>` / Windows `cmd /C <str>`。**语法随平台变**（`$VAR` vs `%VAR%`、引号/管道/重定向转义规则全不同） | 只在**确实需要 shell 语法**且**只在单个平台**跑时 |

- 空数组 `[]` → throw（不静默成功）；数组里有非字符串 → throw，消息点名 `argv[i]`。
- 非 0 退出码 → throw（消息含 exit code；被信号杀死时为 `signal`）。

**优缺点**：优点：结果即用，argv 形态跨平台安全。局限：**阻塞主线程**，重命令卡 UI；stdout 截断 65536 **字符**（不是字节）。

### `helix.run_async(cmd)` — 异步（返回 Promise）

worker 线程执行,不阻塞;Promise 恢复(`.then`/`.catch`/`await`)回到主线程事件循环。

```js
const out = await helix.run_async("git status --short");
helix.echo(out.trim());
```

- 成功 resolve stdout(字符串);非 0 退出码 reject `Error`(`e.message` 含 exit code)。

**优缺点**：优点：不阻塞;await 语法自然。局限：无流式输出(等命令结束);子进程无超时(挂死命令一直占 worker)。

参数与 `helix.run` **同一套**语义与校验（`string | string[]`；空数组抛错；argv 不经 shell）：

```js
const out = await helix.run_async(["git", "status", "--short"]);
```

> ⚠ `helix.spawn({ cmd })` 的 `cmd` **仍然只接字符串**：它要走 pty/流式路径，
> 与 argv 一起做才有意义（`docs/superpowers/specs/2026-10-30-cross-platform-design.md` N3）。

### `helix.spawn({ cmd, pty?, onChunk, onExit })` — 流式进程

逐块输出(可 pty);返回进程 id,`helix.term_kill(id)` 可杀。

```js
const id = helix.spawn({
  cmd: "tail -f /var/log/syslog",
  pty: true,
  onChunk: (chunk) => { /* 增量显示 */ },
  onExit: (code) => { /* 清理 */ },
});
```

**优缺点**：优点：流式/pty;长跑命令友好。局限：需自己拼块;无超时;Unix-only。

## 异步文件系统

worker 线程执行,不阻塞编辑器。均返回 Promise:成功 resolve 值,失败 reject `Error`(`e.message` 可取消息)。

```js
helix.read_dir(path)                              // 同步!返回 [{name, is_dir, path}](不递归,按名排序)
                                                  // **传文件 → []**(没有子项);非法路径才 throw
helix.read_file_async(path)                       // Promise → 文件内容(UTF-8 lossy)
helix.write_file_async(path, content)             // Promise → undefined
helix.copy_plugin_file(src, rel)                  // 同步:字节级复制到插件根内(限域;fs_read+fs_write)
helix.stat_async(path)                            // Promise → {is_dir, size, mtime}(mtime 为 Unix 秒)
helix.glob_async(pattern)                         // Promise → paths[](* / ** / ?,相对 CWD;** 跨目录)
helix.read_tree(path, { depth? })                 // Promise → [{name, is_dir, path}](递归;目录先行同级按名排序;depth 限深度,默认全递归)
helix.mkdir_async(path)                           // Promise → undefined(递归建目录;已存在不算错)
```

### 路径工具（跨平台插件必须用）

```js
helix.path_join("C:\\a", "b", "c.txt")   // 用**平台分隔符**拼;C:\\a\\b\\c.txt
helix.path_parent(path)                // 上一级;到根 → null
helix.path_name(path)                  // 最后一段(带扩展名);根 → null
```

**别自己拼路径**：`dir + "/" + name` 在 Windows 上得到 `C:\\a/b`，而 `p.split("/")` 这种"路径数学"
在 Windows 上直接错 —— `C:\\Users\\x` 只有一个分量，于是 `basename` 变成整条路径、`reveal` 的
`startsWith` 永远不成立（`plugins/filetree` 栽的就是这个坑）。

```js
helix.read_dir("/tmp").forEach(e => {
  helix.echo((e.is_dir ? "[d] " : "    ") + e.name);
});
```

**优缺点**
- 优点：全部异步不阻塞;read_tree 递归 + 排序 + 深度限制(files 源基础);glob 支持 `**` 跨目录。
- 局限：`read_dir` 是同步的(不递归,列表短时可用);`read_file_async` UTF-8 lossy;glob 相对 CWD;read_tree 一次性返回(万级目录有延迟)。

## 能力声明（fail-closed）

本页所有碰文件系统/进程的 API 都受 `permissions` 门控（见
[`plugin-api.md` §3](../plugin-api.md#3-三种情形行为不同)）：

| 能力 | 本页覆盖的 API |
|---|---|
| `process` | `helix.run` / `run_async` / `spawn` / `open_terminal` / `server.*` |
| `fs_read` | `read_file` / `read_file_async` / `read_dir` / `stat_async` / `glob_async` / `read_tree` / `watch` / `copy_plugin_file` |
| `fs_write` | `write_file` / `write_file_async` / `write_plugin_file` / `copy_plugin_file` / `remove_plugin_file` |

```js
helix.plugin("my-plugin", {
  deps: [],
  // 只声明真正用到的：没写 permissions = 空能力集 = **拒绝**
  permissions: { process: true, fs_read: true },
});
```

- **没写 `permissions` 不再是"放行"**（2026-10-21 起的 fail-closed）：调用会报错并进入
  `:js-permission list` 的待授权项，用户 `allow` 一次后即可用。
- 17 个内置插件全部显式声明（不用能力的写 `permissions: {}`）。
- 没有属主的调用（不属于任何脚本/回调）一律拒绝。
