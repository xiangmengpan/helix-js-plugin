use crate::host::HostState;
use anyhow::{anyhow, Result};
use boa_engine::builtins::promise::ResolvingFunctions;
use boa_engine::object::builtins::{JsArray, JsFunction, JsPromise};
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsError, JsNativeError, JsString, JsValue};

use crate::commands::emit_term_exit_in;
use crate::pty;

use crate::state::with_async_promises;
// `WakeSender` 两个平台都用（非 unix 的 worker 也要发事件）。
// `with_terms` 现在全部走全路径 `crate::state::with_terms(...)`（js_spawn 也跨平台了）⇒ 不再 import。
use crate::state::WakeSender;

/// worker 读块大小（`Pipe`(unix poll) 与非 unix 的 `read_stream` 线程都用）
const TERM_CHUNK_SIZE: usize = 4096;

use crate::types::*;

fn lock_output(output: &std::sync::Mutex<Vec<u8>>) -> std::sync::MutexGuard<'_, Vec<u8>> {
    output
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 一路管道（stdout 或 stderr）的 UTF-8 尾部状态。
///
/// 为什么按流各存一份:两条流是**独立字节流**,把它们的半截 UTF-8 拼在一起会造出假字符。
#[derive(Default)]
struct EmitState {
    /// 跨块的不完整 UTF-8 尾部（最长序列 3 字节）
    tail: Vec<u8>,
}

impl EmitState {
    /// 把刚读到的一块字节交给事件层（聚合模式只拼缓冲，不发事件）
    fn push(
        &mut self,
        bytes: &[u8],
        aggregate: bool,
        output: &mut Vec<u8>,
        id: u64,
        tx: &WakeSender<TermEvent>,
    ) -> bool {
        if aggregate {
            output.extend_from_slice(bytes);
            return true;
        }
        self.tail.extend_from_slice(bytes);
        match std::str::from_utf8(&self.tail) {
            Ok(s) => {
                if tx.send(TermEvent::Chunk(id, s.to_string())).is_err() {
                    return false;
                }
                self.tail.clear();
            }
            Err(e) => {
                let valid = e.valid_up_to();
                if e.error_len().is_some() {
                    // 硬性非法字节（非不完整尾部）：整段 lossy 输出，不留尾部
                    let chunk = String::from_utf8_lossy(&self.tail).into_owned();
                    if tx.send(TermEvent::Chunk(id, chunk)).is_err() {
                        return false;
                    }
                    self.tail.clear();
                } else if valid > 0 {
                    // 尾部是不完整序列：发出有效前缀，残留字节留到下一块
                    let chunk = String::from_utf8_lossy(&self.tail[..valid]).into_owned();
                    if tx.send(TermEvent::Chunk(id, chunk)).is_err() {
                        return false;
                    }
                    self.tail.drain(..valid);
                }
            }
        }
        true
    }

    /// EOF：残留的不完整尾部 lossy 输出（无后续字节可拼）
    fn finish(&mut self, aggregate: bool, id: u64, tx: &WakeSender<TermEvent>) {
        if !aggregate && !self.tail.is_empty() {
            let chunk = String::from_utf8_lossy(&self.tail).into_owned();
            let _ = tx.send(TermEvent::Chunk(id, chunk));
            self.tail.clear();
        }
    }
}

/// 阻塞读干一条流（PTY worker 用:master 是单 fd,不需要 poll）。
/// 与 [`EmitState`] 共用同一套 UTF-8 尾部语义，避免两份实现漂移。
///
/// 跨平台：非 unix 的 `spawn_worker` 也用它（每条流一个线程，见那里的说明）。
fn read_stream<R: std::io::Read>(
    mut stream: R,
    id: u64,
    aggregate: bool,
    output: &std::sync::Mutex<Vec<u8>>,
    tx: &WakeSender<TermEvent>,
) {
    let mut buf = [0u8; TERM_CHUNK_SIZE];
    let mut emit = EmitState::default();
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let ok = emit.push(&buf[..n], aggregate, &mut lock_output(output), id, tx);
        if !ok {
            return;
        }
    }
    emit.finish(aggregate, id, tx);
}

/// 一条管道的最小状态:fd + 对应的 Reader（EOF 后置 None）
#[cfg(unix)]
struct Pipe<R: std::io::Read + std::os::fd::AsRawFd> {
    stream: Option<R>,
    fd: libc::c_int,
    emit: EmitState,
}

#[cfg(unix)]
impl<R: std::io::Read + std::os::fd::AsRawFd> Pipe<R> {
    fn new(stream: R) -> Self {
        let fd = stream.as_raw_fd();
        set_nonblocking(fd);
        Self {
            stream: Some(stream),
            fd,
            emit: EmitState::default(),
        }
    }

    fn is_open(&self) -> bool {
        self.stream.is_some()
    }

    /// 非阻塞地把本管道读干:返回 `Ok(true)` = 已 EOF,`Ok(false)` = 暂时没数据
    fn drain(
        &mut self,
        aggregate: bool,
        output: &mut Vec<u8>,
        id: u64,
        tx: &WakeSender<TermEvent>,
    ) -> bool {
        let mut buf = [0u8; TERM_CHUNK_SIZE];
        loop {
            let Some(stream) = self.stream.as_mut() else {
                return false;
            };
            match stream.read(&mut buf) {
                Ok(0) => break, // EOF
                Ok(n) => {
                    if !self.emit.push(&buf[..n], aggregate, output, id, tx) {
                        // 事件通道已断（应用退出）⇒ 当成 EOF，收尾
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return false,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        self.emit.finish(aggregate, id, tx);
        self.stream = None; // 关 fd（EOF）
        true
    }
}

/// 设 O_NONBLOCK（只为单线程 poll 服务；失败时退化成本线程阻塞读，行为不变）
#[cfg(unix)]
fn set_nonblocking(fd: std::os::fd::RawFd) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

/// 启动 worker 线程：sh -c 跑子进程，读线程逐块发 Chunk（或聚合进 stdout）；
/// 主线程轮询控制通道（写 stdin / kill）与读线程完成信号，全部读完才收尾发 Exit。
/// Flush queued stdin bytes to a nonblocking pipe without blocking the worker loop.
#[cfg(unix)]
fn flush_stdin(stdin: &mut Option<std::process::ChildStdin>, pending: &mut Vec<u8>) {
    use std::io::Write;
    loop {
        if pending.is_empty() {
            break;
        }
        let Some(s) = stdin.as_mut() else {
            pending.clear();
            break;
        };
        match s.write(pending) {
            Ok(0) => break,
            Ok(n) => {
                pending.drain(..n);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                *stdin = None;
                pending.clear();
                break;
            }
        }
    }
}

/// Kill the worker's whole process group on Unix so grandchildren do not
/// keep stdio open or stay alive after a pipe-mode kill.
fn kill_child_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    unsafe {
        let pid = child.id() as i32;
        if pid > 1 {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
}

/// 控制通道由 term_write/term_kill 发消息；无人发 Kill 且子进程不退出时 worker 一直存活（终端会话语义）。
#[cfg(unix)]
fn spawn_worker(
    id: u64,
    cmd: crate::platform::Cmd,
    aggregate: bool,
    tx: WakeSender<TermEvent>,
    stdin_rx: std::sync::mpsc::Receiver<TermCtrl>,
) {
    std::thread::spawn(move || {
        use std::process::Stdio;
        crate::state::js_dbg(format_args!("worker start id={id}"));
        // 两种形态的构造只有一处：`platform::Cmd::to_command`（过 shell / argv 不经 shell）
        let mut command = match cmd.to_command() {
            Ok(c) => c,
            Err(e) => {
                crate::state::js_dbg(format_args!("worker command FAILED id={id}: {e}"));
                let _ = tx.send(TermEvent::Exit(id, 127, None));
                return;
            }
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                // T7 诊断：spawn 失败（EAGAIN/ENOMEM 在高并发测试里真会撞上）会伪装成"事件没回来"
                crate::state::js_dbg(format_args!("worker spawn FAILED id={id}: {e}"));
                let _ = tx.send(TermEvent::Exit(id, 127, None));
                return;
            }
        };
        let mut out = child.stdout.take().map(Pipe::new);
        let mut err = child.stderr.take().map(Pipe::new);
        let mut stdin = child.stdin.take();
        if let Some(s) = stdin.as_ref() {
            use std::os::fd::AsRawFd;
            set_nonblocking(s.as_raw_fd());
        }
        let mut pending_stdin: Vec<u8> = Vec::new();
        const MAX_PENDING_STDIN: usize = 4 * 1024 * 1024;
        // 聚合缓冲存原始字节，EOF 后统一 lossy 解码：跨块多字节字符不损坏
        let mut output: Vec<u8> = Vec::new();

        // 单线程主循环：一次 `poll` 同时盯 stdout/stderr（外加 5ms 超时轮询控制通道）。
        // 为什么不再起读线程：每次 spawn 曾要 1 主 + 2 读共 **3 个线程**，在并行测试里
        // 直接把机器压到线程饥饿（worker 起得来却跑不完，实测见 T7 spec §9）。现在 1 个。
        loop {
            // ① 控制通道：写 stdin / kill
            while let Ok(msg) = stdin_rx.try_recv() {
                match msg {
                    TermCtrl::Write(text) => {
                        if stdin.is_some() {
                            let bytes = text.as_bytes();
                            if pending_stdin.len() + bytes.len() <= MAX_PENDING_STDIN {
                                pending_stdin.extend_from_slice(bytes);
                            }
                            flush_stdin(&mut stdin, &mut pending_stdin);
                        }
                    }
                    TermCtrl::Kill => {
                        kill_child_group(&mut child);
                    }
                }
            }

            let mut fds: Vec<libc::pollfd> = Vec::with_capacity(3);
            let mut slots: Vec<u8> = Vec::with_capacity(3); // 0 = stdout, 1 = stderr, 2 = stdin
            if let Some(p) = out.as_ref().filter(|p| p.is_open()) {
                fds.push(libc::pollfd {
                    fd: p.fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
                slots.push(0);
            }
            if let Some(p) = err.as_ref().filter(|p| p.is_open()) {
                fds.push(libc::pollfd {
                    fd: p.fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
                slots.push(1);
            }
            if !pending_stdin.is_empty() {
                if let Some(s) = stdin.as_ref() {
                    use std::os::fd::AsRawFd;
                    fds.push(libc::pollfd {
                        fd: s.as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    });
                    slots.push(2);
                }
            }
            if fds.is_empty() {
                break; // 两条输出流都 EOF 且没有待写 stdin
            }

            let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 5) };
            if rc <= 0 {
                continue; // 超时（顺便轮询控制通道）或 EINTR
            }
            for (i, pfd) in fds.iter().enumerate() {
                if pfd.revents == 0 {
                    continue;
                }
                let mask = if slots[i] == 2 {
                    libc::POLLOUT | libc::POLLHUP | libc::POLLERR
                } else {
                    libc::POLLIN | libc::POLLHUP | libc::POLLERR
                };
                if pfd.revents & mask == 0 {
                    continue;
                }
                match slots[i] {
                    0 => {
                        if let Some(p) = out.as_mut() {
                            p.drain(aggregate, &mut output, id, &tx);
                        }
                    }
                    1 => {
                        if let Some(p) = err.as_mut() {
                            p.drain(aggregate, &mut output, id, &tx);
                        }
                    }
                    _ => flush_stdin(&mut stdin, &mut pending_stdin),
                }
            }
        }
        flush_stdin(&mut stdin, &mut pending_stdin);
        drop(stdin); // 关 stdin → 仍等输入的子进程读到 EOF 后退出
                     // Keep servicing the control channel while waiting so Kill still works
                     // after the child closed its output streams.
        let code = loop {
            while let Ok(msg) = stdin_rx.try_recv() {
                if matches!(msg, TermCtrl::Kill) {
                    kill_child_group(&mut child);
                }
            }
            match child.try_wait() {
                Ok(Some(status)) => break status.code().unwrap_or(-1),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(_) => break -1,
            }
        };
        let stdout = if aggregate {
            // 全部原始字节统一 lossy 解码（跨块字符在整流上解码，不产生 U+FFFD）
            Some(String::from_utf8_lossy(&output).into_owned())
        } else {
            None
        };
        crate::state::js_dbg(format_args!("worker send Exit id={id} code={code}"));
        let _ = tx.send(TermEvent::Exit(id, code, stdout));
        crate::state::js_dbg(format_args!("worker end id={id}"));
    });
}

/// 非 unix 的 worker：**每条流一个阻塞读线程**。
///
/// 为什么与 unix 分开：unix 那边为了把「1 主 + 2 读」压成 1 个线程才用 `poll` + `O_NONBLOCK`；
/// 而 Windows 的匿名管道**无法设为非阻塞**（`O_NONBLOCK` 是 termios 概念），只能回到
/// 每流一个线程。所以这里是 unix 实现的孪生体，而不是同一个函数里的 cfg 分支
/// （共享的只有 `read_stream` / `EmitState` / `Cmd`）。
#[cfg(not(unix))]
fn spawn_worker(
    id: u64,
    cmd: crate::platform::Cmd,
    aggregate: bool,
    tx: WakeSender<TermEvent>,
    stdin_rx: std::sync::mpsc::Receiver<TermCtrl>,
) {
    std::thread::spawn(move || {
        use std::io::Write;
        use std::process::Stdio;
        use std::sync::{Arc, Mutex};

        let mut command = match cmd.to_command() {
            Ok(c) => c,
            Err(e) => {
                crate::state::js_dbg(format_args!("worker command FAILED id={id}: {e}"));
                let _ = tx.send(TermEvent::Exit(id, 127, None));
                return;
            }
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                crate::state::js_dbg(format_args!("worker spawn FAILED id={id}: {e}"));
                let _ = tx.send(TermEvent::Exit(id, 127, None));
                return;
            }
        };

        let mut stdin = child.stdin.take();
        // 聚合缓冲共享给两条读线程（聚合模式下顺序不保证，与 unix 的单线程读差别仅此）
        let output = Arc::new(Mutex::new(Vec::<u8>::new()));
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let mut readers = 0usize;
        let streams: [Option<Box<dyn std::io::Read + Send>>; 2] = [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        ];
        for stream in streams.into_iter().flatten() {
            readers += 1;
            let tx = tx.clone();
            let output = output.clone();
            let done_tx = done_tx.clone();
            std::thread::spawn(move || {
                read_stream(stream, id, aggregate, &output, &tx);
                let _ = done_tx.send(());
            });
        }
        drop(done_tx);

        let mut finished = 0usize;
        loop {
            while let Ok(msg) = stdin_rx.try_recv() {
                match msg {
                    TermCtrl::Write(text) => {
                        if let Some(s) = stdin.as_mut() {
                            let _ = s.write_all(text.as_bytes());
                            let _ = s.flush();
                        }
                    }
                    TermCtrl::Kill => {
                        let _ = child.kill();
                    }
                }
            }
            while done_rx.try_recv().is_ok() {
                finished += 1;
            }
            if finished >= readers {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        drop(stdin); // 关 stdin → 仍等输入的子进程读到 EOF 后退出
        let code = child.wait().map(|s| s.code().unwrap_or(-1)).unwrap_or(-1);
        let stdout = if aggregate {
            Some(String::from_utf8_lossy(&lock_output(&output)).into_owned())
        } else {
            None
        };
        let _ = tx.send(TermEvent::Exit(id, code, stdout));
        crate::state::js_dbg(format_args!("worker end id={id}"));
    });
}

/// 仅供线程数探针使用（单线程化前后对比）：转调私有 [`spawn_worker`]。
///
/// 判据必须与**用它的那条用例**一致（`target_os = "linux"`，它读 `/proc/self/status`）：
/// 写成 `cfg(unix)` 的话，macOS 上这个函数没人用 ⇒ `clippy -D warnings`（dead_code）直接红。
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn spawn_worker_for_test(
    id: u64,
    cmd: &str,
    aggregate: bool,
    tx: WakeSender<TermEvent>,
    stdin_rx: std::sync::mpsc::Receiver<TermCtrl>,
) {
    spawn_worker(
        id,
        crate::platform::Cmd::Shell(cmd.to_string()),
        aggregate,
        tx,
        stdin_rx,
    );
}

/// 起子进程并接到 pty 上（Unix：`setsid` + `TIOCSCTTY` 绑控制终端）。
///
/// **为什么单独一个函数**：ConPTY 那边必须自己调 `CreateProcessW` + 属性表
/// （`std::process::Command` 带不了 `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`），
/// 届时只需换掉这一个函数的实现，worker 的其余部分（读线程 / 主循环 / Kill / wait）一行不动。
///
/// 注意 `stdio.into_stdio()` **必须在这里调**（worker 线程内）：上一版把它提前到 `open()`，
/// Linux 的 pty 就拿不到真 tty（`pty_spawn`/`pty_resize` 挂）—— 这个时机是行为的一部分。
#[cfg(unix)]
fn spawn_pty_child(
    mut command: std::process::Command,
    stdio: pty::PtyChildStdio,
) -> anyhow::Result<Box<dyn pty::PtyChild>> {
    use std::os::unix::process::CommandExt;
    let (stdin, stdout, stderr) = stdio.into_stdio()?;
    command
        .env("TERM", "xterm-256color")
        .stdin(stdin)
        .stdout(stdout)
        .stderr(stderr);
    // setsid（新会话，子进程为会话头+组长）+ slave 设为控制终端：交互 bash 的
    // job control 需要，否则报 "cannot set terminal process group: Inappropriate ioctl for device"。
    // 不能用 process_group(0)——它先让子进程成组长，setsid 会 EPERM 失败。
    // setsid 后 PGID==PID，worker 里 kill(-pgid) 杀整组语义不变。
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // request 要显式转一次:**macOS/BSD 的 TIOCSCTTY 是 c_uint(u32),而 ioctl 的
            // request 形参是 c_ulong(u64)** ⇒ 编译器直接 E0308(只在 macOS runner 上暴露;
            // Linux 上两者同为 c_ulong,不转也能过 —— 这正是 CI 只红 macOS 的原因)。
            #[allow(clippy::unnecessary_cast)] // Linux 上该转换是恒等转换,但 macOS 必须
            if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as libc::c_ulong, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(Box::new(pty::UnixChild::new(command.spawn()?)))
}

/// 非 unix：**ConPTY**。与 Unix 的区别是没有 stdio 重定向 ——
/// `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE` 直接把会话交给子进程（见 `pty/windows.rs`）。
#[cfg(not(unix))]
fn spawn_pty_child(
    command: std::process::Command,
    stdio: pty::PtyChildStdio,
) -> anyhow::Result<Box<dyn pty::PtyChild>> {
    pty::spawn_windows_child(command, stdio)
}

/// PTY worker：子进程接 pty 的 stdio，父线程读 master 发 Chunk（流式），
/// `TermCtrl::Write` 写 master 当 stdin，`TermCtrl::Kill` 杀子进程。单读线程（pty 无 stderr 区分）。
///
/// 宿主端由 `Box<dyn PtyMaster>` 持有（Drop 时关闭）；子进程侧 stdio 由
/// `PtyChildStdio::into_stdio()` **在 worker 线程里**拆出来 —— 这个时机是行为的一部分。
pub(crate) struct PtyWorkerArgs {
    pub(crate) id: u64,
    pub(crate) cmd: crate::platform::Cmd,
    pub(crate) cwd: Option<String>,
    pub(crate) env: Vec<(String, Option<String>)>,
    pub(crate) tx: WakeSender<TermEvent>,
    pub(crate) ctrl_rx: std::sync::mpsc::Receiver<TermCtrl>,
    pub(crate) master: Box<dyn pty::PtyMaster>,
    pub(crate) slave: pty::PtyChildStdio,
}

#[cfg_attr(not(unix), allow(dead_code))] // 非 unix 暂无调用点（ConPTY 未落地），但保持编译
pub(crate) fn spawn_pty_worker(args: PtyWorkerArgs) {
    let PtyWorkerArgs {
        id,
        cmd,
        cwd,
        env,
        tx,
        ctrl_rx,
        master,
        slave,
    } = args;
    std::thread::spawn(move || {
        let mut master = master;
        // 先构造 Command（argv/shell + cwd/env），再把它交给平台相关的 spawn。
        let mut command = match cmd.to_command() {
            Ok(command) => command,
            Err(e) => {
                crate::state::js_dbg(format_args!("pty command FAILED id={id}: {e}"));
                let _ = tx.send(TermEvent::Exit(id, 127, None));
                return;
            }
        };
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        for (key, value) in env {
            match value {
                Some(value) => {
                    command.env(key, value);
                }
                None => {
                    command.env_remove(key);
                }
            }
        }
        // 起子进程 + 接到本 pty 上（`setsid`/`TIOCSCTTY`/stdio 拆分都在 `spawn_pty_child`；
        // ConPTY 落地时只换那个函数的实现）
        let mut child = match spawn_pty_child(command, slave) {
            Ok(c) => {
                // 先报 pid：runInTerminal 的 processId 必须在子进程刚起时就可用。
                let _ = tx.send(TermEvent::Spawn(id, c.id()));
                c
            }
            Err(e) => {
                crate::state::js_dbg(format_args!("pty spawn FAILED id={id}: {e}"));
                let _ = tx.send(TermEvent::Exit(id, 127, None));
                return;
            }
        };
        // 子进程设为 pty 前台进程组（交互 bash 的 job control；Windows 是空实现）
        master.set_foreground(child.id());
        // master 读端单独一份（读写两端并发：写线程主循环 + 读线程）
        let master_reader = match master.reader() {
            Ok(f) => f,
            Err(_) => {
                child.kill_tree();
                let _ = tx.send(TermEvent::Exit(id, 127, None));
                return;
            }
        };

        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        // pty 无聚合模式：output 缓冲不会被 read_stream 使用，占位传引用
        let output = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u8>::new()));
        {
            let tx = tx.clone();
            let done_tx = done_tx.clone();
            let output = output.clone();
            std::thread::spawn(move || {
                read_stream(master_reader, id, false, &output, &tx);
                let _ = done_tx.send(());
            });
        }
        drop(done_tx);

        // 主循环：写 master / kill；读线程 EOF（子进程退出关闭 slave → master 读 EIO）后收尾
        let mut pending_write: Vec<u8> = Vec::new();
        const MAX_PENDING_PTY_WRITE: usize = 4 * 1024 * 1024;
        let flush_pty = |master: &mut Box<dyn pty::PtyMaster>, pending: &mut Vec<u8>| {
            const CHUNK: usize = 1024;
            while !pending.is_empty() && master.is_writable() {
                let n = pending.len().min(CHUNK);
                if master.write_all(&pending[..n]).is_err() {
                    pending.clear();
                    break;
                }
                pending.drain(..n);
            }
        };
        loop {
            flush_pty(&mut master, &mut pending_write);
            while let Ok(msg) = ctrl_rx.try_recv() {
                match msg {
                    TermCtrl::Write(text) => {
                        let bytes = text.as_bytes();
                        if pending_write.len() + bytes.len() <= MAX_PENDING_PTY_WRITE {
                            pending_write.extend_from_slice(bytes);
                        }
                        flush_pty(&mut master, &mut pending_write);
                    }
                    TermCtrl::Kill => {
                        // 杀整棵进程树（Unix: kill(-pgid)；Windows: Job Object）
                        child.kill_tree();
                    }
                }
            }
            if done_rx.try_recv().is_ok() {
                break;
            }
            // 子进程退了就主动收尾。**这条不是清理细节，是 ConPTY 的行为要求**：
            // conhost 不会因为客户端进程退出而关闭输出管道（实测：`cmd /C echo` 退完
            // 20s 仍无 EOF）⇒ 不 `close()` 的话读线程永远阻塞在 `ReadFile`，worker 挂死。
            // Unix 侧 `close()` 是空操作，所以这行不改变 Linux 行为。
            if child.exited() {
                master.close();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let code = child.wait().unwrap_or(-1);
        let _ = tx.send(TermEvent::Exit(id, code, None));
        // master File drop → 关闭 fd（TERM_MASTERS 里的裸 fd 变陈旧，resize 报 EBADF，良性）
    });
}

/// runtime 执行进程效果：使用 JS API 阶段准备好的控制通道 / pty 资源起 worker 线程。
pub(crate) fn execute_process_effect(
    st: &HostState,
    effect: crate::session_runtime::ProcessEffect,
) {
    use crate::session_runtime::ProcessEffect;
    let (id, cmd, aggregate_or_pty) = match effect {
        ProcessEffect::RunAsync { id, cmd } => (id, cmd, (true, false)),
        ProcessEffect::Spawn { id, cmd, pty } => (id, cmd, (false, pty)),
    };
    let term_tx = st
        .term_events
        .borrow()
        .clone()
        .expect("TERM_EVENTS initialized");
    let Some(pending) = crate::session_runtime::take_pending_process(st, id) else {
        let _ = term_tx.send(TermEvent::Exit(id, 127, None));
        return;
    };
    let cmd = cmd.to_platform_cmd();
    let (aggregate, pty) = aggregate_or_pty;
    if pty {
        let Some(pty_pending) = pending.pty else {
            let _ = term_tx.send(TermEvent::Exit(id, 127, None));
            return;
        };
        spawn_pty_worker(PtyWorkerArgs {
            id,
            cmd,
            cwd: pty_pending.cwd,
            env: pty_pending.env,
            tx: term_tx,
            ctrl_rx: pending.ctrl_rx,
            master: pty_pending.master,
            slave: pty_pending.slave,
        });
    } else {
        spawn_worker(id, cmd, aggregate, term_tx, pending.ctrl_rx);
    }
}

pub(crate) fn js_run_async(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // `string | string[]`，与 `helix.run` 同一套校验（空数组/非字符串元素在这里就报错）
    let arg = args.first().cloned().unwrap_or(JsValue::undefined());
    let cmd = crate::commands::js_cmd("helix.run_async", &arg, context)?;
    // C-2 检查点:异步起进程同属 `process`(与 helix.run 同一能力)
    // 返回 promise：Exit 事件经 resolve_term_event 调 resolve/reject 兑现；.then/.catch 由 pump_jobs 泵
    let (promise, resolving) = JsPromise::new_pending(context);
    let st = crate::host::host_state_rc(context);
    let id = crate::state::next_term_id(st.as_ref());
    crate::permissions::bind_callback(
        crate::host::host_state(context),
        crate::permissions::CbKey::term(id),
    );
    crate::state::with_term_promises(st.as_ref(), |m| {
        m.insert(id, resolving);
    });
    let (tx, rx) = std::sync::mpsc::channel();
    st.term_workers.borrow_mut().insert(id, tx);
    crate::session_runtime::store_pending_process(
        st.as_ref(),
        id,
        crate::session_runtime::PendingProcess {
            ctrl_rx: rx,
            pty: None,
        },
    );
    crate::session_runtime::push_effect_in(
        st.as_ref(),
        crate::session_runtime::Effect::Process(crate::session_runtime::ProcessEffect::RunAsync {
            id,
            cmd: crate::session_runtime::ProcessCmd::from(&cmd),
        }),
    );
    Ok(promise.into())
}

pub(crate) fn js_spawn(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let opts = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .as_object()
        .ok_or_else(|| crate::js_err("helix.spawn: options object required"))?;
    // C-2 检查点:spawn 同属 `process`
    // `cmd` 与 `helix.run` 同一套形态：string（过平台 shell）或 string[]（argv，跨平台）。
    let cmd = crate::commands::js_cmd("helix.spawn", &opts.get(JsString::from("cmd"), ctx)?, ctx)?;
    let on_chunk = opts.get(JsString::from("onChunk"), ctx)?;
    if on_chunk.as_callable().is_none() {
        return Err(crate::js_err("helix.spawn: onChunk must be a function"));
    }
    let on_exit = opts.get(JsString::from("onExit"), ctx)?;
    let on_exit = on_exit.as_callable().map(|_| on_exit);
    // pty: bool，缺省 false（管道模式）。非布尔 → 报错
    let pty = {
        let v = opts.get(JsString::from("pty"), ctx)?;
        if v.is_null_or_undefined() {
            false
        } else {
            v.try_js_into::<bool>(ctx)
                .map_err(|_| crate::js_err("helix.spawn: 'pty' must be a boolean"))?
        }
    };
    let st = crate::host::host_state_rc(ctx);
    let id = crate::state::next_term_id(st.as_ref());
    // 注册期绑定属主：onChunk/onExit 由核心在进程事件里调用，执行期 owner 是 None，
    // 不绑定的话回调里的受保护 API 会被 fail-closed 拒绝。
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::term(id),
    );
    crate::state::with_terms(st.as_ref(), |m| {
        m.insert(
            id,
            TermCallbacks {
                on_chunk,
                on_exit,
                on_spawn: None,
            },
        )
    });
    let (tx, rx) = std::sync::mpsc::channel();
    st.term_workers.borrow_mut().insert(id, tx);
    if pty {
        // 能力查询而不是 `#[cfg(not(unix))]` 死分支：本函数已是 unix-only（见下方桩），
        // 那半永远编不进来；用 `is_supported()` 表达「这条路要求什么」，ConPTY 落地时
        // 只需让 `is_supported()` 变真。
        if !pty::is_supported() {
            return Err(crate::js_err(
                "helix.spawn: 本平台尚未实现伪终端（Windows 需要 ConPTY，Win10 1809+）",
            ));
        }
        let (master, slave) = pty::open(pty::TermSize { rows: 24, cols: 80 })
            .map_err(|e| crate::js_err(format!("helix.spawn: pty: {e}")))?;
        // 先注册 resize 句柄再入队效果：spawn 返回后 JS 立即可 term_resize
        st.term_masters
            .borrow_mut()
            .insert(id, master.resize_handle());
        crate::session_runtime::store_pending_process(
            st.as_ref(),
            id,
            crate::session_runtime::PendingProcess {
                ctrl_rx: rx,
                pty: Some(crate::session_runtime::PendingPty {
                    cwd: None,
                    env: Vec::new(),
                    master,
                    slave,
                }),
            },
        );
    } else {
        crate::session_runtime::store_pending_process(
            st.as_ref(),
            id,
            crate::session_runtime::PendingProcess {
                ctrl_rx: rx,
                pty: None,
            },
        );
    }
    crate::session_runtime::push_effect_in(
        st.as_ref(),
        crate::session_runtime::Effect::Process(crate::session_runtime::ProcessEffect::Spawn {
            id,
            cmd: crate::session_runtime::ProcessCmd::from(&cmd),
            pty,
        }),
    );
    Ok(JsValue::from(id))
}

pub(crate) fn js_term_write(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)?;
    let text: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)?;
    let st = crate::host::host_state_rc(context);
    term_write_with(st.as_ref(), id, &text).map_err(|e| crate::js_err(e.to_string()))?;
    Ok(JsValue::undefined())
}

/// 显式会话版本：向进程 stdin 写数据。
pub fn term_write_with(st: &HostState, id: u64, text: &str) -> Result<()> {
    let sender = st
        .term_workers
        .borrow()
        .get(&id)
        .cloned()
        .ok_or_else(|| anyhow!("term_write: unknown id"))?;
    sender
        .send(TermCtrl::Write(text.to_string()))
        .map_err(|_| anyhow!("term_write: worker gone"))?;
    Ok(())
}

/// 向进程 stdin 写数据（Rust 侧入口，PluginTerminal 按键直通用；js_term_write 转发到这里）。
/// 不调 init()：可能从渲染/事件循环（CONTEXT 未借用）触发，但保持与 term_kill 同款约束。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn term_write(id: u64, text: &str) -> Result<()> {
    crate::host::with_host_ref_or_init(|h| term_write_with(h.state(), id, text))
}

pub(crate) fn js_term_kill(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)?;
    let st = crate::host::host_state_rc(context);
    term_kill_with(st.as_ref(), id).map_err(|e| crate::js_err(e.to_string()))?;
    Ok(JsValue::undefined())
}

/// 杀进程（Rust 侧入口，helix-term 关闭终端面板时用；js_term_kill 转发到这里）。
/// 未知 id / worker 已退出 → Err。Kill 后 worker 的 Exit 事件照常发（回调幂等）。
/// 不调 init()：可能从命令执行（CONTEXT 已借用）里触发，且 TERM_WORKERS 是普通 thread_local。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn term_kill(id: u64) -> Result<()> {
    crate::host::with_state_or_init(|st| term_kill_with(st, id))
}

/// **显式变体**(L4-③):调用方自己有 `&HostState`(如 `PluginTerminal` 在构造时捕获的)。
pub fn term_kill_with(st: &HostState, id: u64) -> Result<()> {
    crate::state::unregister_term(st, id);
    let sender = st
        .term_workers
        .borrow_mut()
        .remove(&id)
        .ok_or_else(|| anyhow!("term_kill: unknown id"))?;
    sender
        .send(TermCtrl::Kill)
        .map_err(|_| anyhow!("term_kill: worker gone"))?;
    Ok(())
}

/// 调整 PTY 窗口尺寸（rows/cols）。
///
/// winsize 是 tty 设备属性（Unix 走 TIOCSWINSZ），spawn 后立即调用也在子进程启动前生效，
/// 无消息时序竞态。句柄与平台无关 ⇒ 本函数**跨平台**存在：非 pty worker / 未知 id / 本平台
/// 没有 pty（Windows）一律 Err，错误信息由具体实现给。
pub fn term_resize_with(st: &HostState, id: u64, rows: u16, cols: u16) -> Result<()> {
    let handle = st
        .term_masters
        .borrow()
        .get(&id)
        .cloned()
        .ok_or_else(|| anyhow!("term_resize: unknown id (not a pty worker)"))?;
    handle.resize(pty::TermSize { rows, cols })
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn term_resize(id: u64, rows: u16, cols: u16) -> Result<()> {
    crate::host::with_host_ref_or_init(|h| term_resize_with(h.state(), id, rows, cols))
}

pub(crate) fn js_term_resize(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.term_resize: id must be a number"))?;
    let rows: u16 = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.term_resize: rows must be a number"))?;
    let cols: u16 = args
        .get(2)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.term_resize: cols must be a number"))?;
    let st = crate::host::host_state_rc(ctx);
    term_resize_with(st.as_ref(), id, rows, cols)
        .map_err(|e| crate::js_err(format!("helix.term_resize: {e}")))?;
    Ok(JsValue::undefined())
}

/// 基础 glob：基目录 = 模式中首个元字符（`*`/`?`/`[`）之前的字面前缀递归 walk
/// （如 `dir/**/*.js` → `dir`，裸模式 `*.js` → `.`；无元字符 → 整模式为字面路径取父目录），
/// globset 匹配完整路径字符串。literal_separator(true)：`*`/`?` 不跨目录分隔符
/// （`**` 仍跨目录，含零层，globset 语义）。
/// 前导 `./` 归一化：globset 裸模式不匹配 `./x` 候选（`*` 不跨 `/`），模式与候选统一去掉。
pub(crate) fn glob_matches(pattern: &str) -> std::result::Result<Vec<String>, String> {
    use globset::GlobBuilder;
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let matcher = GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map_err(|e| format!("invalid glob '{pattern}': {e}"))?
        .compile_matcher();
    let base = match pattern.find(['*', '?', '[']) {
        Some(0) => std::path::PathBuf::from("."),
        Some(i) => std::path::PathBuf::from(&pattern[..i]),
        None => std::path::Path::new(pattern)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from(".")),
    };
    let mut out = Vec::new();
    walk_glob(&base, &matcher, &mut out).map_err(|e| format!("glob_async('{pattern}'): {e}"))?;
    out.sort();
    Ok(out)
}

/// 递归列出目录树(先序):目录先行、同级按名排序、depth 限制(Some(n) = 最多 n 层子目录)。
/// 返回 (name, is_dir, path);失败返回 Err 字符串。
pub(crate) fn tree_matches(
    root: &str,
    depth: Option<usize>,
) -> Result<Vec<(String, bool, String)>, String> {
    fn walk(
        dir: &std::path::Path,
        cur_depth: usize,
        depth: Option<usize>,
        out: &mut Vec<(String, bool, String)>,
    ) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("read_dir('{}'): {e}", dir.display()))?
            .filter_map(|e| e.ok())
            .map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let path = e.path().to_string_lossy().into_owned();
                (name, is_dir, path)
            })
            .collect();
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))); // 目录先行,同级按名
        for (name, is_dir, path) in entries {
            out.push((name, is_dir, path.clone()));
            if is_dir && depth.is_none_or(|d| cur_depth < d) {
                walk(std::path::Path::new(&path), cur_depth + 1, depth, out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(std::path::Path::new(root), 0, depth, &mut out)?;
    Ok(out)
}

/// 递归 walk 目录树，匹配完整路径字符串（含目录本身——glob 常规语义）
fn walk_glob(
    dir: &std::path::Path,
    matcher: &globset::GlobMatcher,
    out: &mut Vec<String>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        // ① 统一成正斜杠：Windows 的 `\` 会让 `literal_separator` 语义失效——
        //    裸模式 `*.js` 本该匹配"不含分隔符的文件名"，在 `dir\x.js` 上却因为反斜杠
        //    既不是分隔符也不是普通字符而匹配不到（实测：Windows 上 glob 返回空表）。
        //    返回给插件的路径因此也统一用 `/`（helix 在 Windows 上同样接受 `/`）。
        // ② 基目录为 `.` 时路径带前导 `./`，globset 裸模式不匹配 → 统一去掉
        let pstr = path.to_string_lossy().replace('\\', "/");
        let pstr = pstr.strip_prefix("./").unwrap_or(&pstr);
        if matcher.is_match(pstr) {
            out.push(pstr.to_owned());
        }
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            walk_glob(&path, matcher, out)?;
        }
    }
    Ok(())
}

pub(crate) fn js_read_file_async(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("helix.read_file_async: path must be a string"))?;
    // C-2 检查点:异步读同属 `fs_read`
    // 返回 promise：worker 结果经 resolve_async_event 调 resolve/reject 兑现；.then/.catch 由 pump_jobs 泵
    let (promise, resolving) = JsPromise::new_pending(context);
    let st = crate::host::host_state_rc(context);
    let id = crate::state::next_async_id_in(st.as_ref());
    // 注册期绑定属主:.then/.catch 的续体在 resolve 时恢复这个属主
    crate::permissions::bind_callback(
        crate::host::host_state(context),
        crate::permissions::CbKey::async_promise(id),
    );
    with_async_promises(st.as_ref(), |m| {
        m.insert(id, resolving);
    });
    crate::session_runtime::push_effect_in(
        st.as_ref(),
        crate::session_runtime::Effect::Fs(crate::session_runtime::FsEffect::Read { id, path }),
    );
    Ok(promise.into())
}

pub(crate) fn js_write_file_async(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("helix.write_file_async: path must be a string"))?;
    // C-2 检查点:异步写同属 `fs_write`
    let content: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("helix.write_file_async: content must be a string"))?;
    let (promise, resolving) = JsPromise::new_pending(context);
    let st = crate::host::host_state_rc(context);
    let id = crate::state::next_async_id_in(st.as_ref());
    // 注册期绑定属主:.then/.catch 的续体在 resolve 时恢复这个属主
    crate::permissions::bind_callback(
        crate::host::host_state(context),
        crate::permissions::CbKey::async_promise(id),
    );
    with_async_promises(st.as_ref(), |m| {
        m.insert(id, resolving);
    });
    crate::session_runtime::push_effect_in(
        st.as_ref(),
        crate::session_runtime::Effect::Fs(crate::session_runtime::FsEffect::Write {
            id,
            path,
            content,
        }),
    );
    Ok(promise.into())
}

/// `helix.mkdir_async(path)` —— 递归建目录（等价 `mkdir -p`，已存在不算错）。
///
/// 为什么要有它：插件建目录此前只能起 shell（`mkdir -p` / `mkdir`）—— 那是**只有 Unix 成立**
/// 的写法，Windows 上没有 `mkdir -p`。碰文件系统的动作应当由核心给（与 `write_file_async` 同级）。
pub(crate) fn js_mkdir_async(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // C-2 检查点:建目录同属 `fs_write`
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("helix.mkdir_async: path must be a string"))?;
    let (promise, resolving) = JsPromise::new_pending(context);
    let st = crate::host::host_state_rc(context);
    let id = crate::state::next_async_id_in(st.as_ref());
    // 注册期绑定属主:.then/.catch 的续体在 resolve 时恢复这个属主
    crate::permissions::bind_callback(
        crate::host::host_state(context),
        crate::permissions::CbKey::async_promise(id),
    );
    with_async_promises(st.as_ref(), |m| {
        m.insert(id, resolving);
    });
    crate::session_runtime::push_effect_in(
        st.as_ref(),
        crate::session_runtime::Effect::Fs(crate::session_runtime::FsEffect::Mkdir { id, path }),
    );
    Ok(promise.into())
}

pub(crate) fn js_stat_async(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // C-2 检查点:读文件系统元信息/枚举同属 `fs_read`(此前漏在检查点之外)
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("helix.stat_async: path must be a string"))?;
    let (promise, resolving) = JsPromise::new_pending(context);
    let st = crate::host::host_state_rc(context);
    let id = crate::state::next_async_id_in(st.as_ref());
    // 注册期绑定属主:.then/.catch 的续体在 resolve 时恢复这个属主
    crate::permissions::bind_callback(
        crate::host::host_state(context),
        crate::permissions::CbKey::async_promise(id),
    );
    with_async_promises(st.as_ref(), |m| {
        m.insert(id, resolving);
    });
    crate::session_runtime::push_effect_in(
        st.as_ref(),
        crate::session_runtime::Effect::Fs(crate::session_runtime::FsEffect::Stat { id, path }),
    );
    Ok(promise.into())
}

pub(crate) fn js_glob_async(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // C-2 检查点:读文件系统元信息/枚举同属 `fs_read`(此前漏在检查点之外)
    let pattern: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("helix.glob_async: pattern must be a string"))?;
    let (promise, resolving) = JsPromise::new_pending(context);
    let st = crate::host::host_state_rc(context);
    let id = crate::state::next_async_id_in(st.as_ref());
    // 注册期绑定属主:.then/.catch 的续体在 resolve 时恢复这个属主
    crate::permissions::bind_callback(
        crate::host::host_state(context),
        crate::permissions::CbKey::async_promise(id),
    );
    with_async_promises(st.as_ref(), |m| {
        m.insert(id, resolving);
    });
    crate::session_runtime::push_effect_in(
        st.as_ref(),
        crate::session_runtime::Effect::Fs(crate::session_runtime::FsEffect::Glob { id, pattern }),
    );
    Ok(promise.into())
}

/// helix.read_tree:异步递归文件列表(path, {depth?}) → Promise<[{name,is_dir,path}]>
pub(crate) fn js_read_tree(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // C-2 检查点:读文件系统元信息/枚举同属 `fs_read`(此前漏在检查点之外)
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("read_tree: path must be a string"))?;
    let depth = match args.get(1).and_then(|v| v.as_object()) {
        Some(o) => o
            .get(JsString::from("depth"), context)?
            .as_number()
            .map(|n| n as usize),
        None => None,
    };
    let (promise, resolving) = JsPromise::new_pending(context);
    let st = crate::host::host_state_rc(context);
    let id = crate::state::next_async_id_in(st.as_ref());
    // 注册期绑定属主:.then/.catch 的续体在 resolve 时恢复这个属主
    crate::permissions::bind_callback(
        crate::host::host_state(context),
        crate::permissions::CbKey::async_promise(id),
    );
    crate::state::with_async_promises(st.as_ref(), |m| m.insert(id, resolving));
    crate::session_runtime::push_effect_in(
        st.as_ref(),
        crate::session_runtime::Effect::Fs(crate::session_runtime::FsEffect::ReadTree {
            id,
            path,
            depth,
        }),
    );
    Ok(promise.into())
}

/// 显式会话版本：当前是否在泵里。
pub(crate) fn in_pump_in(st: &HostState) -> bool {
    st.in_pump.get()
}

/// 当前是否在泵里（`resolve` 侧据此决定"泵一次"还是"只请求重绘"）。
/// 状态存 `HostState.in_pump`（原 thread_local，按会话隔离）。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn in_pump() -> bool {
    crate::host::with_host_ref_or_init(|h| in_pump_in(h.state()))
}

/// 显式会话版本：泵 boa promise job 队列。
pub fn pump_jobs_in(st: &HostState) -> Result<()> {
    crate::host::invalidate_render_hook_caches(st);
    if in_pump_in(st) {
        // 重入：本次不泵，交给外层那次循环（`run_jobs` 会一直排空到队列空）
        return Ok(());
    }
    st.in_pump.set(true);
    let res = (|| {
        // 先跑到期的 `helix.defer` 任务（它们可能再排 promise，下面的 run_jobs 会接着泵）。
        crate::defer::pump_due(st)?;
        crate::state::with_engine_in(st, |engine| {
            engine
                .run_jobs()
                .map_err(|e| anyhow!("promise job queue: {e}"))
        })
    })();
    st.in_pump.set(false);
    res
}

/// 泵 boa promise job 队列（.then/.catch/await 恢复）。主线程每帧调用；空队列即返回。
///
/// 带**重入保护**：已经在泵里时直接返回（外层那次 `run_jobs` 会排空队列）。
/// 重入 boa 的 job 队列会挂死事件循环（实测：调试会话停止后 `.then` 里再触发一次泵）。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn pump_jobs() -> Result<()> {
    crate::host::with_host_ref_or_init(|h| pump_jobs_in(h.state()))
}

/// Whether any awaited process/filesystem promise or queued effect is still
/// outstanding. Contract workers use this to wait for async command work before
/// returning their response batch.
pub fn has_pending_promises_in(st: &HostState) -> bool {
    // `terms` holds long-lived spawn/PTY callbacks, not pending promises;
    // counting them makes every RPC wait for the full 2s settle budget.
    !st.term_promises.borrow().is_empty()
        || !st.async_promises.borrow().is_empty()
        || !st.pending_effects.borrow().is_empty()
}

/// Like [`has_pending_promises_in`], but ignores promise ids the caller expects
/// to settle later through an external host round trip (e.g. `BufferText`).
pub fn has_pending_promises_except_in(
    st: &HostState,
    ignored: &std::collections::HashSet<u64>,
) -> bool {
    !st.term_promises.borrow().is_empty()
        || st
            .async_promises
            .borrow()
            .keys()
            .any(|id| !ignored.contains(id))
        || !st.pending_effects.borrow().is_empty()
}

/// 显式会话版本：取走全部待处理进程事件。
pub fn drain_term_events_in(st: &HostState) -> Vec<TermEvent> {
    let has_rx = st.term_events_rx.borrow().is_some();
    let mut events = Vec::new();
    if let Some(rx) = st.term_events_rx.borrow_mut().as_mut() {
        while let Ok(e) = rx.try_recv() {
            events.push(e);
        }
    }
    // 只在"有事件"或"本线程还没建过通道"时打印：否则每帧一行会把日志淹掉
    if !events.is_empty() || !has_rx {
        crate::state::js_dbg(format_args!(
            "drain term rx_present={has_rx} n={}",
            events.len()
        ));
    }
    events
}

/// 取走全部待处理进程事件（主线程轮询用）
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn drain_term_events() -> Vec<TermEvent> {
    crate::host::with_host_ref_or_init(|h| drain_term_events_in(h.state()))
}

/// 把一条进程事件投递到对应 id 的 JS 回调。
/// Chunk → onChunk(chunk)；Exit → spawn 调 onExit(code)；run_async 调 promise resolve/reject；
/// 进程结束（Exit）后清理回调/worker 注册，防止重复回调。
/// **L4-④**:状态由调用方给出(`JsHost::resolve_term_event` 经 `pump` 传入)。
pub fn resolve_term_event(st: &HostState, id: u64, event: TermEvent) -> Result<()> {
    // 非 JS 调用方的 spawn 结果回调：Spawn → Ok(pid)；未 spawn 就 Exit → Err(code)。
    match &event {
        TermEvent::Spawn(_, pid) => {
            let hook = st.term_spawn_hooks.borrow_mut().remove(&id);
            if let Some(hook) = hook {
                hook(Ok(*pid));
            }
        }
        TermEvent::Exit(_, code, _) => {
            let hook = st.term_spawn_hooks.borrow_mut().remove(&id);
            if let Some(hook) = hook {
                hook(Err(*code));
            }
        }
        TermEvent::Chunk(..) => {}
    }
    // term-exit 钩子在 engine 上下文之外触发（显式 st 版本，避免 RefCell 嵌套）
    if let TermEvent::Exit(_, code, _) = &event {
        emit_term_exit_in(st, id, *code);
    }
    // 终端/进程回调(含 run_async 的 .then)执行时的属主
    crate::permissions::with_callback_owner(st, &crate::permissions::CbKey::term(id), || {
        crate::state::with_engine_in(st, |engine| {
            // run_async 的 promise 分支：resolve/reject 后立即清理并返回（无 TermCallbacks 注册）
            if let Some(resolving) = crate::state::with_term_promises(st, |m| m.remove(&id)) {
                match event {
                    TermEvent::Spawn(..) | TermEvent::Chunk(..) => {} // run_async 只关心 Exit
                    TermEvent::Exit(_, code, stdout) => {
                        let out = stdout.unwrap_or_default();
                        let f = if code == 0 {
                            &resolving.resolve
                        } else {
                            &resolving.reject
                        };
                        let args: Vec<JsValue> = if code == 0 {
                            vec![JsValue::from(JsString::from(out))]
                        } else {
                            // 截断到 200 字符(防失败命令巨量输出膨胀 e.message,与 js_run 截断风格一致)
                            let out = out.trim();
                            let mut msg: String = out.chars().take(200).collect();
                            if out.chars().count() > 200 {
                                msg.push_str("…(truncated)");
                            }
                            let err = JsNativeError::error()
                                .with_message(format!("exit {code}: {msg}"))
                                .into_opaque(engine);
                            vec![err.into()]
                        };
                        let _: JsValue = f
                            .call(&JsValue::undefined(), &args, engine)
                            .map_err(|e| anyhow!("term {id} promise settle failed: {e}"))?;
                    }
                }
                st.term_workers.borrow_mut().remove(&id);
                #[cfg(unix)]
                st.term_masters.borrow_mut().remove(&id);
                crate::permissions::forget_callback(st, &crate::permissions::CbKey::term(id));
                return Ok(());
            }
            let callbacks = crate::state::with_terms(st, |m| {
                m.get(&id).map(|c| TermCallbacks {
                    on_chunk: c.on_chunk.clone(),
                    on_exit: c.on_exit.clone(),
                    on_spawn: c.on_spawn.clone(),
                })
            });
            let Some(callbacks) = callbacks else {
                return Ok(());
            };
            let undefined = JsValue::undefined();
            match event {
                TermEvent::Spawn(_, pid) => {
                    if let Some(on_spawn) = callbacks.on_spawn {
                        let func = on_spawn
                            .as_callable()
                            .and_then(JsFunction::from_object)
                            .ok_or_else(|| anyhow!("term {id} onSpawn not callable"))?;
                        let _: JsValue = func
                            .call(&undefined, &[JsValue::from(pid)], engine)
                            .map_err(|e| anyhow!("term {id} onSpawn failed: {e}"))?;
                    }
                }
                TermEvent::Chunk(_, chunk) => {
                    let func = callbacks
                        .on_chunk
                        .as_callable()
                        .and_then(JsFunction::from_object)
                        .ok_or_else(|| anyhow!("term {id} onChunk not callable"))?;
                    let _: JsValue = func
                        .call(&undefined, &[JsValue::from(JsString::from(chunk))], engine)
                        .map_err(|e| anyhow!("term {id} onChunk failed: {e}"))?;
                }
                TermEvent::Exit(_, code, _stdout) => {
                    let exit_result = if let Some(on_exit) = callbacks.on_exit {
                        let func = on_exit
                            .as_callable()
                            .and_then(JsFunction::from_object)
                            .ok_or_else(|| anyhow!("term {id} onExit not callable"));
                        match func {
                            Ok(func) => func
                                .call(&undefined, &[JsValue::from(code)], engine)
                                .map(|_| ())
                                .map_err(|e| anyhow!("term {id} onExit failed: {e}")),
                            Err(err) => Err(err),
                        }
                    } else {
                        Ok(())
                    };
                    crate::state::with_terms(st, |m| m.remove(&id));
                    st.term_workers.borrow_mut().remove(&id);
                    #[cfg(unix)]
                    st.term_masters.borrow_mut().remove(&id);
                    crate::permissions::forget_callback(st, &crate::permissions::CbKey::term(id));
                    exit_result?;
                }
            }
            Ok(())
        })
    })
}

/// 显式会话版本：取走全部待处理异步 fs 事件。
pub fn drain_async_events_in(st: &HostState) -> Vec<AsyncEvent> {
    let has_rx = st.async_events_rx.borrow().is_some();
    let mut events = Vec::new();
    if let Some(rx) = st.async_events_rx.borrow_mut().as_mut() {
        while let Ok(e) = rx.try_recv() {
            if let crate::session_runtime::Event::Fs(event) = e {
                events.push(event);
            }
        }
    }
    if !events.is_empty() || !has_rx {
        crate::state::js_dbg(format_args!(
            "drain async rx_present={has_rx} n={}",
            events.len()
        ));
    }
    events
}

/// 取走全部待处理异步 fs 事件（主线程轮询用）
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn drain_async_events() -> Vec<AsyncEvent> {
    crate::host::with_host_ref_or_init(|h| drain_async_events_in(h.state()))
}

/// stat 快照 → JS 对象 { size, is_dir, mtime }
fn stat_to_js(st: &FsStat, ctx: &mut Context) -> boa_engine::JsResult<JsValue> {
    Ok(JsValue::from(
        ObjectInitializer::new(ctx)
            .property(
                JsString::from("size"),
                JsValue::from(st.size as f64),
                Attribute::all(),
            )
            .property(
                JsString::from("is_dir"),
                JsValue::from(st.is_dir),
                Attribute::all(),
            )
            .property(
                JsString::from("mtime"),
                JsValue::from(st.mtime as f64),
                Attribute::all(),
            )
            .build(),
    ))
}

/// 把一条异步 fs 事件投递到对应 id 的 JS 回调。
/// 回调签名：read → (err, content)；write → (err)；stat → (err, {size,is_dir,mtime})；glob → (err, paths[])。
/// 把一条异步 fs 事件投递到对应 id 的 promise（resolve/reject）。
/// 成功 resolve 值：read → content；write → undefined；stat → {size,is_dir,mtime}；glob → paths[]。
/// 失败 reject Error 对象（e.message 可用）。一次性语义：settle 后从注册表移除。
pub fn resolve_async_event(st: &HostState, id: u64, event: AsyncEvent) -> Result<()> {
    // .then/.catch 的续体在 `resolve` 里跑 ⇒ 属主必须是**注册这个 promise 的插件**
    crate::permissions::with_callback_owner(
        st,
        &crate::permissions::CbKey::async_promise(id),
        || {
            crate::state::with_engine_in(st, |engine| {
                let resolving = crate::state::with_async_promises(st, |m| m.remove(&id));
                let Some(resolving) = resolving else {
                    return Ok(());
                }; // 已 resolve / 未知 id → no-op（幂等）
                let undefined = JsValue::undefined();
                let result: Result<(), JsError> = match event {
                    AsyncEvent::FsRead(_, Ok(content)) => resolving
                        .resolve
                        .call(
                            &undefined,
                            &[JsValue::from(JsString::from(content))],
                            engine,
                        )
                        .map(|_| ()),
                    AsyncEvent::FsRead(_, Err(e)) => reject_msg(&resolving, &e, engine),
                    AsyncEvent::FsWrite(_, Ok(())) => {
                        resolving.resolve.call(&undefined, &[], engine).map(|_| ())
                    }
                    AsyncEvent::FsWrite(_, Err(e)) => reject_msg(&resolving, &e, engine),
                    AsyncEvent::FsStat(_, Ok(st)) => resolving
                        .resolve
                        .call(
                            &undefined,
                            &[stat_to_js(&st, engine)
                                .map_err(|e| anyhow!("async fs {id} stat result failed: {e}"))?],
                            engine,
                        )
                        .map(|_| ()),
                    AsyncEvent::FsStat(_, Err(e)) => reject_msg(&resolving, &e, engine),
                    AsyncEvent::FsGlob(_, Ok(paths)) => {
                        let arr = paths
                            .iter()
                            .map(|p| JsValue::from(JsString::from(p.clone())))
                            .collect::<Vec<_>>();
                        let js_arr = JsArray::from_iter(arr, engine);
                        resolving
                            .resolve
                            .call(&undefined, &[js_arr.into()], engine)
                            .map(|_| ())
                    }
                    AsyncEvent::FsGlob(_, Err(e)) => reject_msg(&resolving, &e, engine),
                    AsyncEvent::FsTree(_, Ok(entries)) => {
                        let arr = entries
                            .into_iter()
                            .map(|(name, is_dir, path)| {
                                let obj = ObjectInitializer::new(engine)
                                    .property(
                                        JsString::from("name"),
                                        JsValue::from(JsString::from(name)),
                                        Attribute::all(),
                                    )
                                    .property(
                                        JsString::from("is_dir"),
                                        JsValue::from(is_dir),
                                        Attribute::all(),
                                    )
                                    .property(
                                        JsString::from("path"),
                                        JsValue::from(JsString::from(path)),
                                        Attribute::all(),
                                    )
                                    .build();
                                JsValue::from(obj)
                            })
                            .collect::<Vec<_>>();
                        let js_arr = JsArray::from_iter(arr, engine);
                        resolving
                            .resolve
                            .call(&undefined, &[js_arr.into()], engine)
                            .map(|_| ())
                    }
                    AsyncEvent::FsTree(_, Err(e)) => reject_msg(&resolving, &e, engine),
                    AsyncEvent::BufferText(_, Ok(text)) => resolving
                        .resolve
                        .call(&undefined, &[JsValue::from(JsString::from(text))], engine)
                        .map(|_| ()),
                    AsyncEvent::BufferText(_, Err(e)) => reject_msg(&resolving, &e, engine),
                };
                result.map_err(|e| anyhow!("async fs {id} settle failed: {e}"))
            })
        },
    )
}

/// reject 一个 Error 对象（错误字符串 → e.message），使 .catch 能读到消息
fn reject_msg(
    resolving: &ResolvingFunctions,
    msg: &str,
    engine: &mut Context,
) -> Result<(), JsError> {
    let err = JsNativeError::error()
        .with_message(msg.to_string())
        .into_opaque(engine);
    resolving
        .reject
        .call(&JsValue::undefined(), &[err.into()], engine)
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    #[test]
    fn tree_matches_recursive_sorted() {
        let dir = std::env::temp_dir().join(format!("hx_tree_test_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "").unwrap();
        std::fs::write(dir.join("sub/b.txt"), "").unwrap();
        let entries = super::tree_matches(dir.to_str().unwrap(), None).unwrap();
        // 目录先行、同级按名排序:sub 在 a.txt 前,且 sub 的子树在 sub 之后
        let names: Vec<String> = entries.iter().map(|e| e.0.clone()).collect();
        assert_eq!(names[0], "sub");
        assert!(names.contains(&"a.txt".to_string()));
        assert!(names.contains(&"b.txt".to_string()));
        // b.txt 在 a.txt 之前(sub 子树先序,紧跟在 sub 之后)
        let ia = names.iter().position(|n| n == "a.txt").unwrap();
        let ib = names.iter().position(|n| n == "b.txt").unwrap();
        assert!(ib < ia);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn tree_matches_depth_limit() {
        let dir = std::env::temp_dir().join(format!("hx_tree_depth_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("s1/s2")).unwrap();
        std::fs::write(dir.join("s1/s2/c.txt"), "").unwrap();
        let entries = super::tree_matches(dir.to_str().unwrap(), Some(1)).unwrap();
        // depth=1 只到 s1 一层,c.txt 不可见
        assert!(!entries.iter().any(|e| e.0 == "c.txt"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
