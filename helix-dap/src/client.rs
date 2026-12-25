use crate::{
    registry::DebugAdapterId,
    requests::{DisconnectArguments, TerminateArguments},
    transport::{Payload, Request, Response, Transport},
    Error, ProgressMap, ProgressState, Result,
};
use helix_core::syntax::config::{DebugAdapterConfig, DebuggerQuirks};
use helix_dap_types::*;

use serde_json::Value;

use anyhow::anyhow;
use std::sync::OnceLock;
use std::{
    collections::HashMap,
    future::Future,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    sync::Arc,
};
use tokio::{
    io::{AsyncBufRead, AsyncWrite, BufReader, BufWriter},
    net::TcpStream,
    process::{Child, Command},
    sync::mpsc::{channel, unbounded_channel, UnboundedReceiver, UnboundedSender},
    time,
};

/// 远程/容器源码路径映射。
///
/// `remote` 是 adapter 报告的路径，`local` 是本机工作区路径；断点发送时反向。
/// 只映射 DAP 源码路径，不碰 `program` / `cwd`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMapping {
    pub remote: String,
    pub local: String,
}

impl PathMapping {
    /// 从 launch/attach 参数里解析映射（会合并 `pathMappings` 与 `substitutePath`）。
    ///
    /// 支持：
    /// - 对象：`{ "/app": "${workspaceFolder}" }`（remote → local）
    /// - 数组：`[{ remote, local }]` / `[{ from, to }]` / `[{ remoteRoot, localRoot }]`
    pub fn from_launch_args(args: &Value) -> Vec<Self> {
        let mut out = Vec::new();
        for key in ["pathMappings", "substitutePath"] {
            if let Some(value) = args.get(key) {
                out.extend(Self::parse_value(value));
            }
        }
        // 最长前缀优先，避免 `/app` 抢在 `/app/src` 前面。
        out.sort_by(|a, b| b.remote.len().cmp(&a.remote.len()));
        out.dedup_by(|a, b| a.remote == b.remote);
        out
    }

    /// 子调试会话（DAP `startDebugging`）的映射：子配置显式给了
    /// `pathMappings` / `substitutePath` 就以子为准，否则继承父会话。
    pub fn inherit_for_child(parent: &[Self], child_args: &Value) -> Vec<Self> {
        let own = Self::from_launch_args(child_args);
        if own.is_empty() {
            parent.to_vec()
        } else {
            own
        }
    }

    /// 删掉编辑器侧映射字段，避免把非 DAP 标准字段原样塞给 adapter。
    pub fn strip_launch_args(args: &Value) -> Value {
        let mut clean = args.clone();
        if let Some(obj) = clean.as_object_mut() {
            obj.remove("pathMappings");
            obj.remove("substitutePath");
        }
        clean
    }

    fn parse_value(value: &Value) -> Vec<Self> {
        match value {
            Value::Object(map) => map
                .iter()
                .filter_map(|(remote, local)| {
                    local
                        .as_str()
                        .map(|local| Self::new(remote.clone(), local.to_string()))
                })
                .collect(),
            Value::Array(items) => items
                .iter()
                .filter_map(|item| {
                    let obj = item.as_object()?;
                    let remote = obj
                        .get("remote")
                        .or_else(|| obj.get("from"))
                        .or_else(|| obj.get("remoteRoot"))
                        .and_then(Value::as_str)?;
                    let local = obj
                        .get("local")
                        .or_else(|| obj.get("to"))
                        .or_else(|| obj.get("localRoot"))
                        .and_then(Value::as_str)?;
                    Some(Self::new(remote.to_string(), local.to_string()))
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn new(remote: String, local: String) -> Self {
        Self {
            remote: trim_trailing_sep(&remote),
            local: trim_trailing_sep(&local),
        }
    }
}

fn trim_trailing_sep(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    // 保留 `/` 与 `C:\` 这类根路径。
    if trimmed.is_empty() || trimmed.ends_with(':') {
        path.to_string()
    } else {
        trimmed.to_string()
    }
}

fn path_suffix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if path == prefix {
        return Some("");
    }
    let rest = path.strip_prefix(prefix)?;
    if rest.starts_with('/')
        || rest.starts_with('\\')
        || prefix.ends_with('/')
        || prefix.ends_with('\\')
    {
        Some(rest)
    } else {
        None
    }
}

fn map_path(path: &std::path::Path, mappings: &[PathMapping], to_local: bool) -> PathBuf {
    let raw = path.to_string_lossy();
    let mut best: Option<(&str, &str)> = None;
    for mapping in mappings {
        let (from, to) = if to_local {
            (&mapping.remote, &mapping.local)
        } else {
            (&mapping.local, &mapping.remote)
        };
        if path_suffix(&raw, from).is_some()
            && best.is_none_or(|(best_from, _)| from.len() > best_from.len())
        {
            best = Some((from, to));
        }
    }
    if let Some((from, to)) = best {
        let rest = path_suffix(&raw, from).unwrap_or("");
        if rest.is_empty() {
            return PathBuf::from(to);
        }
        if to.ends_with('/') || to.ends_with('\\') {
            return PathBuf::from(format!("{to}{}", rest.trim_start_matches(['/', '\\'])));
        }
        let trimmed = rest.trim_start_matches(['/', '\\']);
        if trimmed.is_empty() {
            return PathBuf::from(to);
        }
        let sep = if to.contains('\\') && !to.contains('/') {
            '\\'
        } else {
            '/'
        };
        return PathBuf::from(format!("{to}{sep}{trimmed}"));
    }
    path.to_path_buf()
}

/// 单条 DAP 请求的超时（默认 20s）。
///
/// 用环境变量而不是 editor 配置：`Client` 在 `helix-dap` 里，拿不到 `Editor`，
/// 而调试适配器卡住时用户最需要的是**不改配置就能调大**。
fn request_timeout() -> std::time::Duration {
    static TIMEOUT: OnceLock<std::time::Duration> = OnceLock::new();
    *TIMEOUT.get_or_init(|| {
        std::env::var("HELIX_DAP_TIMEOUT_SECS")
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .map(std::time::Duration::from_secs)
            .unwrap_or(std::time::Duration::from_secs(20))
    })
}

/// 递归合并 JSON 对象：`capabilities` 事件只带变化的字段，整包替换会清掉其余能力。
fn merge_json(base: &mut Value, patch: Value) {
    match (base, patch) {
        (Value::Object(base), Value::Object(patch)) => {
            for (key, value) in patch {
                match base.get_mut(&key) {
                    Some(slot) => merge_json(slot, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (slot, value) => *slot = value,
    }
}

#[derive(Debug)]
pub struct Client {
    id: DebugAdapterId,
    _process: Option<Child>,
    server_tx: UnboundedSender<Payload>,
    request_counter: Arc<AtomicU64>,
    connection_type: Option<ConnectionType>,
    starting_request_args: Option<Value>,
    /// 起会话时用的构建命令（`r` 重启时先重建，见 `remember_build`）
    starting_build: Option<String>,
    /// The socket address of the debugger, if using TCP transport.
    pub socket: Option<SocketAddr>,
    pub caps: Option<DebuggerCapabilities>,
    // thread_id -> frames
    pub stack_frames: HashMap<ThreadId, Vec<StackFrame>>,
    pub thread_states: ThreadStates,
    pub progress: ProgressMap,
    pub thread_id: Option<ThreadId>,
    /// Currently active frame for the current thread.
    pub active_frame: Option<usize>,
    pub quirks: DebuggerQuirks,
    /// The config which was used to start this debugger.
    pub config: Option<DebugAdapterConfig>,
    /// 启动配置的语言（`launch.toml`/`launch.json` 的 language，或当前文档语言）。
    pub language: Option<String>,
    /// 远程/容器源码路径映射；与 `DapHandle` 共享，句柄创建的异步任务也能映射断点路径。
    path_mappings: Arc<Vec<PathMapping>>,
    /// 单步粒度（`line` / `statement` / `instruction`；None = adapter 默认）。
    stepping_granularity: Option<String>,
    /// 当前启用的异常断点过滤器（核心状态）。
    pub exception_filters: Vec<String>,
}

impl Client {
    // Spawn a process and communicate with it by either TCP or stdio
    // The returned stream includes the Client ID so consumers can differentiate between multiple clients
    pub async fn process(
        transport: &str,
        command: &str,
        args: Vec<&str>,
        port_arg: Option<&str>,
        id: DebugAdapterId,
    ) -> Result<(Self, UnboundedReceiver<(DebugAdapterId, Payload)>)> {
        if command.is_empty() {
            // 说清"怎么修"，而不是只甩一句 Command not provided（真实现象：node 的
            // js-debug-dap 模板不带 command，用户按了 `:debug-start` 只看到这句，
            // 完全不知道要去 languages.toml 里配 argv）。
            return Result::Err(Error::Other(anyhow!(
                "这个语言的调试器没配 command：请在 languages.toml 的 `[language.debugger]` \
                 里补 `command` 和 `args`（例如 js-debug-dap 需要 `node` + dapDebugServer.js \
                 的路径），或在项目里用 `.helix/launch.toml` 显式指定；\
                 详见 docs/api/dap.md「语言模板 / 零配置」"
            )));
        }
        match (transport, port_arg) {
            ("tcp", Some(port_arg)) => Self::tcp_process(command, args, port_arg, id).await,
            ("stdio", _) => Self::stdio(command, args, id),
            _ => Result::Err(Error::Other(anyhow!("Incorrect transport {}", transport))),
        }
    }

    pub fn streams(
        rx: Box<dyn AsyncBufRead + Unpin + Send>,
        tx: Box<dyn AsyncWrite + Unpin + Send>,
        err: Option<Box<dyn AsyncBufRead + Unpin + Send>>,
        id: DebugAdapterId,
        process: Option<Child>,
    ) -> Result<(Self, UnboundedReceiver<(DebugAdapterId, Payload)>)> {
        let (server_rx, server_tx) = Transport::start(rx, tx, err, id);
        let (client_tx, client_rx) = unbounded_channel();

        let client = Self {
            id,
            _process: process,
            server_tx,
            request_counter: Arc::new(AtomicU64::new(0)),
            caps: None,
            connection_type: None,
            starting_request_args: None,
            starting_build: None,
            socket: None,
            stack_frames: HashMap::new(),
            thread_states: HashMap::new(),
            progress: HashMap::new(),
            thread_id: None,
            active_frame: None,
            quirks: DebuggerQuirks::default(),
            config: None,
            language: None,
            path_mappings: Arc::new(Vec::new()),
            stepping_granularity: None,
            exception_filters: Vec::new(),
        };

        tokio::spawn(Self::recv(id, server_rx, client_tx));

        Ok((client, client_rx))
    }

    pub async fn tcp(
        addr: std::net::SocketAddr,
        id: DebugAdapterId,
    ) -> Result<(Self, UnboundedReceiver<(DebugAdapterId, Payload)>)> {
        let stream = TcpStream::connect(addr).await?;
        let (rx, tx) = stream.into_split();
        Self::streams(Box::new(BufReader::new(rx)), Box::new(tx), None, id, None)
    }

    pub fn stdio(
        cmd: &str,
        args: Vec<&str>,
        id: DebugAdapterId,
    ) -> Result<(Self, UnboundedReceiver<(DebugAdapterId, Payload)>)> {
        // Resolve path to the binary
        let cmd = helix_stdx::env::which(cmd)?;

        let mut command = Command::new(cmd);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // make sure the process is reaped on drop
            .kill_on_drop(true);

        // **让 adapter 自成会话**（unix）。
        //
        // 为什么必须有:debugpy 会把被调试进程塞进 tty 的**前台进程组**
        // （`tcsetpgrp`）—— 之后我们（编辑器）变成后台进程组，读 tty 会拿 EIO/SIGTTIN
        // ⇒ 输入流彻底断掉（实测：python 命中后所有按键失效、CPU 空闲、DAP 日志正常）。
        // `setsid` 之后 adapter 没有控制终端，改不了我们的 tty。
        #[cfg(unix)]
        unsafe {
            command.pre_exec(|| {
                // 新会话 ⇒ 脱离控制终端（失败也不致命：至少不影响 DAP 通信）
                libc::setsid();
                Ok(())
            });
        }

        let process = command.spawn();

        let mut process = process?;

        // TODO: do we need bufreader/writer here? or do we use async wrappers on unblock?
        let stdin = process
            .stdin
            .take()
            .ok_or_else(|| Error::Other(anyhow!("debug adapter stdin was not piped")))?;
        let stdout = process
            .stdout
            .take()
            .ok_or_else(|| Error::Other(anyhow!("debug adapter stdout was not piped")))?;
        let stderr = process
            .stderr
            .take()
            .ok_or_else(|| Error::Other(anyhow!("debug adapter stderr was not piped")))?;
        let writer = BufWriter::new(stdin);
        let reader = BufReader::new(stdout);
        let stderr = BufReader::new(stderr);

        Self::streams(
            Box::new(reader),
            Box::new(writer),
            Some(Box::new(stderr)),
            id,
            Some(process),
        )
    }

    async fn get_port() -> Option<u16> {
        Some(
            tokio::net::TcpListener::bind(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
                0,
            ))
            .await
            .ok()?
            .local_addr()
            .ok()?
            .port(),
        )
    }

    pub fn starting_request_args(&self) -> Option<&Value> {
        self.starting_request_args.as_ref()
    }

    /// 记录"这条会话是怎么起的"（客户端重启要原样重放）。
    ///
    /// `launch`/`attach` 走 `DapHandle::call` 时**不会**设置这两个字段（只有 `Client::launch`
    /// 那条自用路径会）——而我们的命令路径正是用 handle ⇒ 必须显式补记，否则 `r`（重启）
    /// 会误判成"不是本编辑器起的会话"。
    /// 记住"起这个会话时的构建命令"（`:debug-start` 的自动构建/显式 build）。
    /// `r` 重启时用它重建产物 —— 否则改了代码按 `r` 跑的还是旧二进制。
    pub fn remember_build(&mut self, build: Option<String>) {
        self.starting_build = build;
    }

    pub fn starting_build(&self) -> Option<String> {
        self.starting_build.clone()
    }

    pub fn remember_start(&mut self, request: &str, args: &Value) {
        self.starting_request_args = Some(args.clone());
        self.connection_type = Some(match request {
            "attach" => ConnectionType::Attach,
            _ => ConnectionType::Launch,
        });
    }

    /// 安装源码路径映射。必须在 `handle()` 之前调用，句柄才会共享同一份映射。
    pub fn set_path_mappings(&mut self, mappings: Vec<PathMapping>) {
        self.path_mappings = Arc::new(mappings);
    }

    /// 当前会话的映射（`startDebugging` 子会话继承用）。
    pub fn path_mappings(&self) -> Vec<PathMapping> {
        self.path_mappings.as_ref().clone()
    }

    pub fn to_local_path(&self, path: &std::path::Path) -> PathBuf {
        map_path(path, &self.path_mappings, true)
    }

    pub fn to_remote_path(&self, path: &std::path::Path) -> PathBuf {
        map_path(path, &self.path_mappings, false)
    }

    fn map_frame_sources(&self, frames: &mut [StackFrame]) {
        for frame in frames {
            if let Some(source) = &mut frame.source {
                if let Some(path) = source.path.take() {
                    source.path = Some(self.to_local_path(&path));
                }
            }
        }
    }

    pub async fn tcp_process(
        cmd: &str,
        args: Vec<&str>,
        port_format: &str,
        id: DebugAdapterId,
    ) -> Result<(Self, UnboundedReceiver<(DebugAdapterId, Payload)>)> {
        let port = Self::get_port()
            .await
            .ok_or_else(|| Error::Other(anyhow!("failed to allocate local debug adapter port")))?;

        let mut process = Command::new(cmd)
            .args(args)
            .args(port_format.replace("{}", &port.to_string()).split(' '))
            // silence messages
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Do not kill debug adapter when leaving, it should exit automatically
            .spawn()?;

        // Wait for adapter to become ready for connection
        time::sleep(time::Duration::from_millis(500)).await;
        let socket = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), port);
        let stream = match TcpStream::connect(socket).await {
            Ok(stream) => stream,
            Err(err) => {
                let _ = process.kill().await;
                let _ = process.wait().await;
                return Err(err.into());
            }
        };

        let (rx, tx) = stream.into_split();
        let mut result = Self::streams(
            Box::new(BufReader::new(rx)),
            Box::new(tx),
            None,
            id,
            Some(process),
        );

        // Set the socket address for the client
        if let Ok((client, _)) = &mut result {
            client.socket = Some(socket);
        }

        result
    }

    async fn recv(
        id: DebugAdapterId,
        mut server_rx: UnboundedReceiver<Payload>,
        client_tx: UnboundedSender<(DebugAdapterId, Payload)>,
    ) {
        while let Some(msg) = server_rx.recv().await {
            match msg {
                Payload::Event(ev) => {
                    if client_tx.send((id, Payload::Event(ev))).is_err() {
                        break;
                    }
                }
                Payload::Response(res) => {
                    // 防御:transport 已经不再转发"无主响应",这里跳过而不是 `unreachable!()`
                    // —— 前者丢一条消息,后者掉整条事件流。
                    log::warn!(
                        "Dropping orphan DAP response for request #{}",
                        res.request_seq
                    );
                }
                Payload::Request(req) => {
                    if client_tx.send((id, Payload::Request(req))).is_err() {
                        break;
                    }
                }
                Payload::Cancel(_) => {}
            }
        }
    }

    pub fn id(&self) -> DebugAdapterId {
        self.id
    }

    pub fn connection_type(&self) -> Option<ConnectionType> {
        self.connection_type
    }

    fn next_request_id(&self) -> u64 {
        // > The `seq` for the first message sent by a client or debug adapter
        // > is 1, and for each subsequent message is 1 greater than the
        // > previous message sent by that actor
        // <https://microsoft.github.io/debug-adapter-protocol/specification#Base_Protocol_ProtocolMessage>
        self.request_counter.fetch_add(1, Ordering::Relaxed) + 1
    }

    // Internal, called by specific DAP commands when resuming
    pub fn resume_application(&mut self) {
        if let Some(thread_id) = self.thread_id {
            self.thread_states.insert(thread_id, "running".to_string());
            self.stack_frames.remove(&thread_id);
        }
        self.active_frame = None;
        self.thread_id = None;
    }

    /// 请求用的**廉价句柄**：`Clone` 一次 = 两个 `Arc`/`Rc` 克隆 + 一个 `Copy` 的 id。
    ///
    /// 为什么要它：命令层是**同步**的，而 `Client` 里带着子进程与可变会话状态，搬不进
    /// `jobs.callback` 的异步任务；句柄只带 `server_tx` + 序号计数器，`'static` 且 `Clone`，
    /// 于是"请求丢后台、结果回主线程"成为可能（`call` 的 20s 超时语义完全不变）。
    pub fn handle(&self) -> DapHandle {
        DapHandle {
            id: self.id,
            server_tx: self.server_tx.clone(),
            request_counter: Arc::clone(&self.request_counter),
            path_mappings: Arc::clone(&self.path_mappings),
        }
    }

    /// Execute a RPC request on the debugger.
    pub fn call<R: helix_dap_types::Request>(
        &self,
        arguments: R::Arguments,
    ) -> impl Future<Output = Result<Value>>
    where
        R::Arguments: serde::Serialize,
    {
        call_impl::<R>(
            self.server_tx.clone(),
            Some(Arc::clone(&self.request_counter)),
            self.next_request_id(),
            arguments,
        )
    }

    pub async fn request<R: helix_dap_types::Request>(
        &self,
        params: R::Arguments,
    ) -> Result<R::Result>
    where
        R::Arguments: serde::Serialize,
    {
        request_impl::<R>(
            self.server_tx.clone(),
            Some(Arc::clone(&self.request_counter)),
            self.next_request_id(),
            params,
        )
        .await
    }

    pub fn reply(
        &self,
        request_seq: u64,
        command: &str,
        result: core::result::Result<Value, Error>,
    ) -> impl Future<Output = Result<()>> {
        reply_impl(
            self.server_tx.clone(),
            request_seq,
            command.to_string(),
            result,
        )
    }

    pub fn capabilities(&self) -> DebuggerCapabilities {
        self.caps.clone().unwrap_or_default()
    }

    pub fn progress_start(&mut self, event: events::ProgressStartBody) -> String {
        let status = ProgressState::new(event.title, event.message, event.percentage);
        let status_line = status.status_line();
        self.progress.insert(event.progress_id, status);
        status_line
    }

    pub fn progress_update(&mut self, event: events::ProgressUpdateBody) -> Option<String> {
        let status = self.progress.get_mut(&event.progress_id)?;
        status.update(event.message, event.percentage);
        Some(status.status_line())
    }

    pub fn progress_end(&mut self, event: events::ProgressEndBody) -> Option<String> {
        let status = self.progress.remove(&event.progress_id)?;
        Some(status.end_status_line(event.message.as_deref()))
    }

    pub async fn initialize(&mut self, adapter_id: String) -> Result<()> {
        let args = initialize_arguments(&adapter_id);
        let response = self.request::<requests::Initialize>(args).await?;
        self.caps = Some(response);

        Ok(())
    }

    pub fn disconnect(
        &mut self,
        args: Option<DisconnectArguments>,
    ) -> impl Future<Output = Result<Value>> {
        self.connection_type = None;
        self.call::<requests::Disconnect>(args)
    }

    pub fn terminate(
        &mut self,
        args: Option<TerminateArguments>,
    ) -> impl Future<Output = Result<Value>> {
        self.connection_type = None;
        self.call::<requests::Terminate>(args)
    }

    pub fn launch(&mut self, args: serde_json::Value) -> impl Future<Output = Result<Value>> {
        self.connection_type = Some(ConnectionType::Launch);
        self.starting_request_args = Some(args.clone());
        self.call::<requests::Launch>(args)
    }

    pub fn attach(&mut self, args: serde_json::Value) -> impl Future<Output = Result<Value>> {
        self.connection_type = Some(ConnectionType::Attach);
        self.starting_request_args = Some(args.clone());
        self.call::<requests::Attach>(args)
    }

    pub fn restart(&self) -> impl Future<Output = Result<Value>> {
        let args = if let Some(args) = &self.starting_request_args {
            // 记录里可能带编辑器侧的 pathMappings；DAP restart 不认这个字段。
            PathMapping::strip_launch_args(args)
        } else {
            Value::Null
        };
        self.call::<requests::Restart>(args)
    }

    pub async fn set_breakpoints(
        &self,
        file: PathBuf,
        breakpoints: Vec<SourceBreakpoint>,
    ) -> Result<Option<Vec<Breakpoint>>> {
        let args = requests::SetBreakpointsArguments {
            source: Source {
                path: Some(self.to_remote_path(&file)),
                name: None,
                source_reference: None,
                presentation_hint: None,
                origin: None,
                sources: None,
                adapter_data: None,
                checksums: None,
            },
            breakpoints: Some(breakpoints),
            source_modified: Some(false),
        };

        let response = self.request::<requests::SetBreakpoints>(args).await?;

        Ok(response.breakpoints)
    }

    pub async fn configuration_done(&self) -> Result<()> {
        if !self
            .caps
            .as_ref()
            .and_then(|caps| caps.supports_configuration_done_request)
            .unwrap_or(false)
        {
            return Ok(());
        }

        self.call::<requests::ConfigurationDone>(Some(requests::ConfigurationDoneArguments {}))
            .await?;

        Ok(())
    }

    pub fn continue_thread(&self, thread_id: ThreadId) -> impl Future<Output = Result<Value>> {
        let args = requests::ContinueArguments { thread_id };

        self.call::<requests::Continue>(args)
    }

    pub async fn stack_trace(
        &self,
        thread_id: ThreadId,
    ) -> Result<(Vec<StackFrame>, Option<usize>)> {
        let args = requests::StackTraceArguments {
            thread_id,
            start_frame: None,
            levels: None,
            format: None,
        };

        let response = self.request::<requests::StackTrace>(args).await?;
        let mut frames = response.stack_frames;
        for frame in &mut frames {
            frame.name = clean_symbol(&frame.name);
        }
        self.map_frame_sources(&mut frames);
        Ok((frames, response.total_frames))
    }

    pub fn threads(&self) -> impl Future<Output = Result<Value>> {
        self.call::<requests::Threads>(Some(requests::ThreadsArguments {}))
    }

    pub async fn scopes(&self, frame_id: usize) -> Result<Vec<Scope>> {
        let args = requests::ScopesArguments { frame_id };

        let response = self.request::<requests::Scopes>(args).await?;
        Ok(response.scopes)
    }

    pub async fn variables(&self, variables_reference: usize) -> Result<Vec<Variable>> {
        self.variables_paged(variables_reference, None, None).await
    }

    /// 分页取变量（`start`/`count`）。巨大数组（`indexedVariables` 上万）靠它按需加载，
    /// 而不是一次全塞进树里。
    pub async fn variables_paged(
        &self,
        variables_reference: usize,
        start: Option<usize>,
        count: Option<usize>,
    ) -> Result<Vec<Variable>> {
        let args = requests::VariablesArguments {
            variables_reference,
            filter: None,
            start,
            count,
            format: None,
        };

        let response = self.request::<requests::Variables>(args).await?;
        Ok(response.variables)
    }

    /// 设置单步粒度；`None` = 用 adapter 默认。
    pub fn set_stepping_granularity(&mut self, granularity: Option<String>) {
        self.stepping_granularity = granularity;
    }

    pub fn stepping_granularity(&self) -> Option<String> {
        self.stepping_granularity.clone()
    }

    pub fn step_in(&self, thread_id: ThreadId) -> impl Future<Output = Result<Value>> {
        self.step_in_with_target(thread_id, None)
    }

    /// `stepIn` + 可选 target（Step-In Targets）。
    pub fn step_in_with_target(
        &self,
        thread_id: ThreadId,
        target_id: Option<usize>,
    ) -> impl Future<Output = Result<Value>> {
        let args = requests::StepInArguments {
            thread_id,
            target_id,
            granularity: self.stepping_granularity.clone(),
        };

        self.call::<requests::StepIn>(args)
    }

    pub fn step_in_targets(&self, frame_id: usize) -> impl Future<Output = Result<Value>> {
        self.call::<requests::StepInTargets>(requests::StepInTargetsArguments { frame_id })
    }

    pub fn step_out(&self, thread_id: ThreadId) -> impl Future<Output = Result<Value>> {
        let args = requests::StepOutArguments {
            thread_id,
            granularity: self.stepping_granularity.clone(),
        };

        self.call::<requests::StepOut>(args)
    }

    pub fn next(&self, thread_id: ThreadId) -> impl Future<Output = Result<Value>> {
        let args = requests::NextArguments {
            thread_id,
            granularity: self.stepping_granularity.clone(),
        };

        self.call::<requests::Next>(args)
    }

    pub fn goto_targets(
        &self,
        path: &std::path::Path,
        line: usize,
    ) -> impl Future<Output = Result<Value>> {
        let args = requests::GotoTargetsArguments {
            source: Source {
                path: Some(self.to_remote_path(path)),
                ..Source::default()
            },
            line,
            column: None,
        };

        self.call::<requests::GotoTargets>(args)
    }

    /// `goto` 到某个 Goto Target。
    pub fn goto(
        &self,
        thread_id: ThreadId,
        target_id: usize,
    ) -> impl Future<Output = Result<Value>> {
        self.call::<requests::Goto>(requests::GotoArguments {
            thread_id,
            target_id,
        })
    }

    pub fn pause(&self, thread_id: ThreadId) -> impl Future<Output = Result<Value>> {
        let args = requests::PauseArguments { thread_id };

        self.call::<requests::Pause>(args)
    }

    pub async fn eval(
        &self,
        expression: String,
        frame_id: Option<usize>,
    ) -> Result<requests::EvaluateResponse> {
        let args = requests::EvaluateArguments {
            expression,
            frame_id,
            context: None,
            format: None,
        };

        self.request::<requests::Evaluate>(args).await
    }

    /// 给表达式赋值（`setExpression`）：监视表达式、`obj.field` 等没有
    /// `variablesReference` 的 lvalue 只能走它。
    pub async fn set_expression(
        &self,
        expression: String,
        value: String,
        frame_id: Option<usize>,
    ) -> Result<requests::SetExpressionResponse> {
        let args = requests::SetExpressionArguments {
            expression,
            value,
            frame_id,
            format: None,
        };
        self.request::<requests::SetExpression>(args).await
    }

    /// 查询某行可能的断点位置（`breakpointLocations`，模板/内联代码可能有多处）。
    pub async fn breakpoint_locations(
        &self,
        file: PathBuf,
        line: usize,
        column: Option<usize>,
        end_line: Option<usize>,
        end_column: Option<usize>,
    ) -> Result<Vec<requests::BreakpointLocation>> {
        let args = requests::BreakpointLocationsArguments {
            source: Source {
                path: Some(self.to_remote_path(&file)),
                name: None,
                source_reference: None,
                presentation_hint: None,
                origin: None,
                sources: None,
                adapter_data: None,
                checksums: None,
            },
            line,
            column,
            end_line,
            end_column,
        };
        let response = self.request::<requests::BreakpointLocations>(args).await?;
        Ok(response.breakpoints)
    }

    /// 取 adapter 提供的源码（`source` 请求）。
    pub async fn source(
        &self,
        source: Source,
        line: Option<usize>,
        column: Option<usize>,
    ) -> Result<requests::SourceResponse> {
        let args = requests::SourceArguments {
            source_reference: source.source_reference,
            source,
            line,
            column,
        };
        self.request::<requests::SourceRequest>(args).await
    }

    /// 反向继续（`reverseContinue`，与 `stepBack` 共用 `supportsStepBack`）。
    pub fn reverse_continue(&self, thread_id: ThreadId) -> impl Future<Output = Result<Value>> {
        self.call::<requests::ReverseContinue>(requests::ReverseContinueArguments { thread_id })
    }

    /// 结束单个/多个线程（`terminateThreads`）。
    pub fn terminate_threads(
        &self,
        thread_ids: Vec<ThreadId>,
    ) -> impl Future<Output = Result<Value>> {
        self.call::<requests::TerminateThreads>(requests::TerminateThreadsArguments { thread_ids })
    }

    /// 合并 adapter 中途发来的 `capabilities` 事件（增量字段，不能整包替换）。
    pub fn merge_capabilities(&mut self, patch: DebuggerCapabilities) {
        let previous = self.caps.clone();
        let mut base = match self.caps.take() {
            Some(caps) => {
                serde_json::to_value(caps).unwrap_or_else(|_| Value::Object(Default::default()))
            }
            None => Value::Object(Default::default()),
        };
        if let Ok(patch) = serde_json::to_value(patch) {
            merge_json(&mut base, patch);
        }
        self.caps = match serde_json::from_value(base) {
            Ok(caps) => Some(caps),
            Err(_) => previous,
        };
    }

    pub fn set_exception_breakpoints(
        &self,
        filters: Vec<String>,
    ) -> impl Future<Output = Result<Value>> {
        let args = requests::SetExceptionBreakpointsArguments { filters };

        self.call::<requests::SetExceptionBreakpoints>(args)
    }

    /// 会话是否处于**暂停**（有活动栈帧）。gdb 式按键只在暂停时接管 —— 运行中按 `n`
    /// 应该是编辑器的"下一个匹配"，不是"单步"。
    pub fn is_paused(&self) -> bool {
        self.active_frame.is_some()
    }

    pub fn current_stack_frame(&self) -> Option<&StackFrame> {
        self.stack_frames
            .get(&self.thread_id?)?
            .get(self.active_frame?)
    }
}

/// `initialize` 请求的载荷（`Client::initialize` 与"后台起会话"路径**共用**这一份）。
///
/// 关键字段：`lines_start_at_one` / `columns_start_at_one` —— 它们决定断点行号能不能 +1，
/// 以及 `DapBreakpoint.line` 回填时要不要 -1（`BreakpointStore::apply_response`）。
/// 线上名是 `linesStartAt1`（DAP 规范），与 Rust 字段名不同。
pub fn initialize_arguments(adapter_id: &str) -> requests::InitializeArguments {
    requests::InitializeArguments {
        client_id: Some("hx".to_owned()),
        client_name: Some("helix".to_owned()),
        adapter_id: adapter_id.to_owned(),
        locale: Some("en-us".to_owned()),
        lines_start_at_one: Some(true),
        columns_start_at_one: Some(true),
        path_format: Some("path".to_owned()),
        supports_variable_type: Some(true),
        supports_variable_paging: Some(true),
        supports_run_in_terminal_request: Some(true),
        supports_memory_references: Some(false),
        supports_progress_reporting: Some(true),
        supports_invalidated_event: Some(false),
    }
}

/// 请求句柄（见 [`Client::handle`]）。
#[derive(Clone)]
pub struct DapHandle {
    id: DebugAdapterId,
    server_tx: UnboundedSender<Payload>,
    request_counter: Arc<AtomicU64>,
    path_mappings: Arc<Vec<PathMapping>>,
}

impl std::fmt::Debug for DapHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DapHandle").field("id", &self.id).finish()
    }
}

impl DapHandle {
    pub fn id(&self) -> DebugAdapterId {
        self.id
    }

    pub fn to_local_path(&self, path: &std::path::Path) -> PathBuf {
        map_path(path, &self.path_mappings, true)
    }

    pub fn to_remote_path(&self, path: &std::path::Path) -> PathBuf {
        map_path(path, &self.path_mappings, false)
    }

    fn map_frame_sources(&self, frames: &mut [StackFrame]) {
        for frame in frames {
            if let Some(source) = &mut frame.source {
                if let Some(path) = source.path.take() {
                    source.path = Some(self.to_local_path(&path));
                }
            }
        }
    }

    fn next_request_id(&self) -> u64 {
        self.request_counter.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// 与 [`Client::call`] 同一实现（同一个 `server_tx`，序号共享）。
    pub fn call<R: helix_dap_types::Request>(
        &self,
        arguments: R::Arguments,
    ) -> impl Future<Output = Result<Value>>
    where
        R::Arguments: serde::Serialize,
    {
        call_impl::<R>(
            self.server_tx.clone(),
            Some(Arc::clone(&self.request_counter)),
            self.next_request_id(),
            arguments,
        )
    }

    pub async fn request<R: helix_dap_types::Request>(
        &self,
        params: R::Arguments,
    ) -> Result<R::Result>
    where
        R::Arguments: serde::Serialize,
    {
        request_impl::<R>(
            self.server_tx.clone(),
            Some(Arc::clone(&self.request_counter)),
            self.next_request_id(),
            params,
        )
        .await
    }

    /// 任意 DAP 请求（命令 + 原始参数）：`helix.dap.request` 的逃生口。
    ///
    /// 原理上就是 `call_impl` 的无类型版 —— 新能力不必每次改核心。代价是对 adapter 乱回
    /// 零容错，所以文档里标注为**进阶用法**。
    pub fn call_raw(
        &self,
        command: &str,
        arguments: Option<Value>,
    ) -> impl Future<Output = Result<Value>> {
        call_raw_impl(
            self.server_tx.clone(),
            Some(Arc::clone(&self.request_counter)),
            self.next_request_id(),
            command.to_string(),
            arguments,
        )
    }

    /// 只把请求塞进发送队列、**不等回包**（fire-and-forget，非阻塞）。
    ///
    /// 用途：`pause` / `continue` 这类"结果由 `stopped`/`continued` 事件告知"的请求 ——
    /// 以前为了拿一个没人看的响应，在 UI 线程上 `block_on` 等 adapter 回包。
    /// 回包会被 transport 当作"无主响应"丢掉（见 `transport.rs`）。
    pub fn send_only<R: helix_dap_types::Request>(&self, arguments: R::Arguments) -> Result<()>
    where
        R::Arguments: serde::Serialize,
    {
        let req = Request {
            back_ch: None,
            seq: self.next_request_id(),
            command: R::COMMAND.to_string(),
            arguments: Some(serde_json::to_value(arguments)?),
        };
        self.server_tx
            .send(Payload::Request(req))
            .map_err(|e| Error::Other(e.into()))
    }

    /// 取作用域（后台任务用句柄版；与 [`Client::scopes`] 同一载荷）。
    pub async fn scopes(&self, frame_id: usize) -> Result<Vec<Scope>> {
        let response = self
            .request::<requests::Scopes>(requests::ScopesArguments { frame_id })
            .await?;
        Ok(response.scopes)
    }

    /// 取变量（后台任务用句柄版）。
    pub async fn variables(&self, variables_reference: usize) -> Result<Vec<Variable>> {
        self.variables_paged(variables_reference, None, None).await
    }

    /// 分页取变量（`start`/`count`）——巨大数组按需加载。
    pub async fn variables_paged(
        &self,
        variables_reference: usize,
        start: Option<usize>,
        count: Option<usize>,
    ) -> Result<Vec<Variable>> {
        let args = requests::VariablesArguments {
            variables_reference,
            filter: None,
            start,
            count,
            format: None,
        };
        let response = self.request::<requests::Variables>(args).await?;
        Ok(response.variables)
    }

    /// 给表达式赋值（后台任务用句柄版）。
    pub async fn set_expression(
        &self,
        expression: String,
        value: String,
        frame_id: Option<usize>,
    ) -> Result<requests::SetExpressionResponse> {
        let args = requests::SetExpressionArguments {
            expression,
            value,
            frame_id,
            format: None,
        };
        self.request::<requests::SetExpression>(args).await
    }

    /// 查询断点位置（后台任务用句柄版）。
    pub async fn breakpoint_locations(
        &self,
        file: PathBuf,
        line: usize,
        column: Option<usize>,
        end_line: Option<usize>,
        end_column: Option<usize>,
    ) -> Result<Vec<requests::BreakpointLocation>> {
        let args = requests::BreakpointLocationsArguments {
            source: Source {
                path: Some(self.to_remote_path(&file)),
                name: None,
                source_reference: None,
                presentation_hint: None,
                origin: None,
                sources: None,
                adapter_data: None,
                checksums: None,
            },
            line,
            column,
            end_line,
            end_column,
        };
        let response = self.request::<requests::BreakpointLocations>(args).await?;
        Ok(response.breakpoints)
    }

    /// 模块列表（后台任务用句柄版）；路径按 `pathMappings` 映射回本地。
    pub async fn modules(&self, start: Option<usize>, count: Option<usize>) -> Result<Vec<Module>> {
        let response = self
            .request::<requests::Modules>(requests::ModulesArguments {
                start_module: start,
                module_count: count,
            })
            .await?;
        let mut modules = response.modules;
        for module in &mut modules {
            if let Some(path) = module.path.take() {
                module.path = Some(self.to_local_path(&path));
            }
            if let Some(path) = module.symbol_file_path.take() {
                let mapped = self.to_local_path(std::path::Path::new(&path));
                module.symbol_file_path = Some(mapped.to_string_lossy().into_owned());
            }
        }
        Ok(modules)
    }

    /// 已加载源码（后台任务用句柄版）。
    pub async fn loaded_sources(&self) -> Result<Vec<Source>> {
        let response = self
            .request::<requests::LoadedSources>(requests::LoadedSourcesArguments {})
            .await?;
        let mut sources = response.sources;
        for source in &mut sources {
            if let Some(path) = source.path.take() {
                source.path = Some(self.to_local_path(&path));
            }
        }
        Ok(sources)
    }

    /// 设置变量值。
    pub async fn set_variable(
        &self,
        variables_reference: usize,
        name: String,
        value: String,
    ) -> Result<requests::SetVariableResponse> {
        let args = requests::SetVariableArguments {
            variables_reference,
            name,
            value,
            format: None,
        };
        self.request::<requests::SetVariable>(args).await
    }

    /// 表达式补全。
    pub async fn completions(
        &self,
        text: String,
        column: usize,
        frame_id: Option<usize>,
    ) -> Result<Vec<requests::CompletionItem>> {
        let args = requests::CompletionsArguments {
            text,
            column,
            frame_id,
            line: None,
        };
        let response = self.request::<requests::Completions>(args).await?;
        Ok(response.targets)
    }

    /// 异常详情。
    pub async fn exception_info(
        &self,
        thread_id: ThreadId,
    ) -> Result<requests::ExceptionInfoResponse> {
        self.request::<requests::ExceptionInfo>(requests::ExceptionInfoArguments { thread_id })
            .await
    }

    /// 反汇编（后台任务用句柄版）。
    pub async fn disassemble(
        &self,
        memory_reference: String,
        instruction_count: usize,
        offset: Option<usize>,
        instruction_offset: Option<i64>,
    ) -> Result<Vec<requests::DisassembledInstruction>> {
        let response = self
            .request::<requests::Disassemble>(requests::DisassembleArguments {
                memory_reference,
                offset,
                instruction_offset,
                instruction_count,
                resolve_symbols: Some(true),
            })
            .await?;
        let mut instructions = response.instructions;
        for ins in &mut instructions {
            if let Some(location) = &mut ins.location {
                if let Some(path) = location.path.take() {
                    location.path = Some(self.to_local_path(&path));
                }
            }
        }
        Ok(instructions)
    }

    /// 读内存（后台任务用句柄版）。
    pub async fn read_memory(
        &self,
        memory_reference: String,
        count: usize,
        offset: Option<usize>,
    ) -> Result<requests::ReadMemoryResponse> {
        self.request::<requests::ReadMemory>(requests::ReadMemoryArguments {
            memory_reference,
            offset,
            count,
        })
        .await
    }

    /// 写内存（后台任务用句柄版）。
    pub async fn write_memory(
        &self,
        memory_reference: String,
        data: String,
        offset: Option<usize>,
        allow_partial: Option<bool>,
    ) -> Result<requests::WriteMemoryResponse> {
        self.request::<requests::WriteMemory>(requests::WriteMemoryArguments {
            memory_reference,
            offset,
            data,
            allow_partial,
        })
        .await
    }

    /// 数据断点信息。
    pub async fn data_breakpoint_info(
        &self,
        variables_reference: Option<usize>,
        name: String,
        frame_id: Option<usize>,
    ) -> Result<requests::DataBreakpointInfoResponse> {
        self.request::<requests::DataBreakpointInfo>(requests::DataBreakpointInfoArguments {
            variables_reference,
            name,
            frame_id,
        })
        .await
    }

    /// 设置数据断点（整表替换）。
    pub async fn set_data_breakpoints(
        &self,
        breakpoints: Vec<requests::DataBreakpoint>,
    ) -> Result<Vec<Breakpoint>> {
        let response = self
            .request::<requests::SetDataBreakpoints>(requests::SetDataBreakpointsArguments {
                breakpoints,
            })
            .await?;
        Ok(response.breakpoints)
    }

    /// 设置函数断点（整表替换）。
    pub async fn set_function_breakpoints(
        &self,
        breakpoints: Vec<requests::FunctionBreakpoint>,
    ) -> Result<Vec<Breakpoint>> {
        let response = self
            .request::<requests::SetFunctionBreakpoints>(
                requests::SetFunctionBreakpointsArguments { breakpoints },
            )
            .await?;
        Ok(response.breakpoints)
    }

    /// 设置指令断点（整表替换）。
    pub async fn set_instruction_breakpoints(
        &self,
        breakpoints: Vec<requests::InstructionBreakpoint>,
    ) -> Result<Vec<Breakpoint>> {
        let response = self
            .request::<requests::SetInstructionBreakpoints>(
                requests::SetInstructionBreakpointsArguments { breakpoints },
            )
            .await?;
        Ok(response.breakpoints)
    }

    /// 取 adapter 源码（后台任务用句柄版）。
    pub async fn source(
        &self,
        source: Source,
        line: Option<usize>,
        column: Option<usize>,
    ) -> Result<requests::SourceResponse> {
        let args = requests::SourceArguments {
            source_reference: source.source_reference,
            source,
            line,
            column,
        };
        self.request::<requests::SourceRequest>(args).await
    }

    /// 反向继续（后台任务用句柄版）。
    pub fn reverse_continue(&self, thread_id: ThreadId) -> impl Future<Output = Result<Value>> {
        self.call::<requests::ReverseContinue>(requests::ReverseContinueArguments { thread_id })
    }

    /// 结束线程（后台任务用句柄版）。
    pub fn terminate_threads(
        &self,
        thread_ids: Vec<ThreadId>,
    ) -> impl Future<Output = Result<Value>> {
        self.call::<requests::TerminateThreads>(requests::TerminateThreadsArguments { thread_ids })
    }

    /// 取线程栈帧（后台任务用句柄版）。
    pub async fn stack_trace(
        &self,
        thread_id: ThreadId,
    ) -> Result<(Vec<StackFrame>, Option<usize>)> {
        let args = requests::StackTraceArguments {
            thread_id,
            start_frame: None,
            levels: None,
            format: None,
        };
        let response = self.request::<requests::StackTrace>(args).await?;
        let mut frames = response.stack_frames;
        for frame in &mut frames {
            frame.name = clean_symbol(&frame.name);
        }
        self.map_frame_sources(&mut frames);
        Ok((frames, response.total_frames))
    }

    /// 设断点（与 [`Client::set_breakpoints`] 同一载荷；后台任务用句柄版）。
    pub async fn set_breakpoints(
        &self,
        file: PathBuf,
        breakpoints: Vec<SourceBreakpoint>,
    ) -> Result<Option<Vec<Breakpoint>>> {
        let args = requests::SetBreakpointsArguments {
            source: Source {
                path: Some(self.to_remote_path(&file)),
                name: None,
                source_reference: None,
                presentation_hint: None,
                origin: None,
                sources: None,
                adapter_data: None,
                checksums: None,
            },
            breakpoints: Some(breakpoints),
            source_modified: Some(false),
        };

        let response = self.request::<requests::SetBreakpoints>(args).await?;

        Ok(response.breakpoints)
    }

    /// 回一个反向请求（`runInTerminal` 之类）。
    pub fn reply(
        &self,
        request_seq: u64,
        command: &str,
        result: core::result::Result<Value, Error>,
    ) -> impl Future<Output = Result<()>> {
        reply_impl(
            self.server_tx.clone(),
            request_seq,
            command.to_string(),
            result,
        )
    }
}

/// 超时后发一条 DAP `cancel`（无回包通道；响应由 transport 丢弃）。
fn send_cancel(server_tx: &UnboundedSender<Payload>, counter: &Arc<AtomicU64>, request_id: u64) {
    let seq = counter.fetch_add(1, Ordering::Relaxed) + 1;
    let arguments = Some(serde_json::json!({ "requestId": request_id }));
    let req = Request {
        back_ch: None,
        seq,
        command: "cancel".to_string(),
        arguments: arguments.clone(),
    };
    if server_tx.send(Payload::Request(req)).is_ok() {
        crate::transcript::record(
            "->",
            "cancel",
            seq,
            &arguments.map(|a| a.to_string()).unwrap_or_default(),
        );
    }
}

/// `Client::call` / `DapHandle::call` 的**唯一实现**。
///
/// 只吃自有的值（`server_tx`/`seq`）⇒ 返回的 future 不借用 `self`，因此可以 `'static` 地
/// 丢进 `jobs.callback`（命令层去 `block_on` 的关键；见 `helix-term/src/commands/dap.rs`）。
async fn call_impl<R: helix_dap_types::Request>(
    server_tx: UnboundedSender<Payload>,
    request_counter: Option<Arc<AtomicU64>>,
    id: u64,
    arguments: R::Arguments,
) -> Result<Value>
where
    R::Arguments: serde::Serialize,
{
    {
        use tokio::time::timeout;

        let arguments = Some(serde_json::to_value(arguments)?);

        // 协议面可视化：`-vv` 就能看到每条请求/响应。排查过「断点没生效」这类问题时，
        // 没有这个只能靠抓包——而 DAP 走 stdio，抓包成本很高。
        log::debug!("dap -> {} (#{id}) {:?}", R::COMMAND, arguments);
        // `:debug-log` 用：同样一份流水留最近 500 条在内存里（`-vv` 才落盘，来不及看）
        crate::transcript::record(
            "->",
            R::COMMAND,
            id,
            &arguments
                .as_ref()
                .map(|a| a.to_string())
                .unwrap_or_default(),
        );

        let (callback_tx, mut callback_rx) = channel(1);

        let req = Request {
            back_ch: Some(callback_tx),
            seq: id,
            command: R::COMMAND.to_string(),
            arguments,
        };

        server_tx
            .send(Payload::Request(req))
            .map_err(|e| Error::Other(e.into()))?;

        // 超时后给 adapter 发 `cancel`：否则卡住的请求会让后续请求一直排在它后面。
        let response = match timeout(request_timeout(), callback_rx.recv()).await {
            Ok(res) => res.ok_or(Error::StreamClosed)??,
            Err(_) => {
                if let Some(counter) = request_counter.as_ref() {
                    send_cancel(&server_tx, counter, id);
                }
                let _ = server_tx.send(Payload::Cancel(id));
                return Err(Error::Timeout(id));
            }
        };

        if !response.success {
            let message = response
                .message
                .clone()
                .unwrap_or_else(|| "DAP request failed".to_string());
            log::debug!("dap <- {} (#{id}) 失败: {message}", R::COMMAND);
            crate::transcript::record("!!", R::COMMAND, id, &message);
            return Err(Error::Other(anyhow!(message)));
        }

        log::debug!("dap <- {} (#{id}) ok {:?}", R::COMMAND, response.body);
        crate::transcript::record(
            "<-",
            R::COMMAND,
            id,
            &response
                .body
                .as_ref()
                .map(|b| b.to_string())
                .unwrap_or_default(),
        );
        Ok(response.body.unwrap_or_default())
    }
}

async fn request_impl<R: helix_dap_types::Request>(
    server_tx: UnboundedSender<Payload>,
    request_counter: Option<Arc<AtomicU64>>,
    id: u64,
    params: R::Arguments,
) -> Result<R::Result>
where
    R::Arguments: serde::Serialize,
{
    let json = call_impl::<R>(server_tx, request_counter, id, params).await?;
    let response = serde_json::from_value(json)?;
    Ok(response)
}

async fn reply_impl(
    server_tx: UnboundedSender<Payload>,
    request_seq: u64,
    command: String,
    result: core::result::Result<Value, Error>,
) -> Result<()> {
    {
        let record = match &result {
            Ok(result) => result.to_string(),
            Err(error) => format!("error={error}"),
        };
        let response = match result {
            Ok(result) => Response {
                request_seq,
                command: command.clone(),
                success: true,
                message: None,
                body: Some(result),
            },
            Err(error) => Response {
                request_seq,
                command: command.clone(),
                success: false,
                message: Some(error.to_string()),
                body: None,
            },
        };
        crate::transcript::record("->", &command, request_seq, &record);

        server_tx
            .send(Payload::Response(response))
            .map_err(|e| Error::Other(e.into()))?;

        Ok(())
    }
}

/// `DapHandle::call_raw` 的实现（无类型请求；与 `call_impl` 同一套回包/超时语义）。
async fn call_raw_impl(
    server_tx: UnboundedSender<Payload>,
    request_counter: Option<Arc<AtomicU64>>,
    id: u64,
    command: String,
    arguments: Option<Value>,
) -> Result<Value> {
    use tokio::time::timeout;

    let (callback_tx, mut callback_rx) = channel(1);
    let req = Request {
        back_ch: Some(callback_tx),
        seq: id,
        command,
        arguments,
    };
    server_tx
        .send(Payload::Request(req))
        .map_err(|e| Error::Other(e.into()))?;

    let response = match timeout(request_timeout(), callback_rx.recv()).await {
        Ok(res) => res.ok_or(Error::StreamClosed)??,
        Err(_) => {
            if let Some(counter) = request_counter.as_ref() {
                send_cancel(&server_tx, counter, id);
            }
            return Err(Error::Timeout(id));
        }
    };

    if !response.success {
        let message = response
            .message
            .clone()
            .unwrap_or_else(|| "DAP request failed".to_string());
        return Err(Error::Other(anyhow!(message)));
    }

    Ok(response.body.unwrap_or_default())
}

/// 把调试器给的符号名清理成**人能读**的样子。
///
/// 三件事：
/// 1. 去掉 lldb 加的修饰：`[inlined] ` 前缀、` at file.rs:12:3` 尾巴；
/// 2. Rust：`_RNv…`（v0）/ `_ZN…`（legacy）用 `rustc-demangle` 解，`{:#}` 还会去掉
///    `::h1a2b3c…` 那串 hash（lldb 自己只解得动 legacy，v0 原样返回 —— 这就是
///    "Rust 栈帧名很怪"的根因）；
/// 3. C/C++ 的动态符号版本尾巴 `@@GLIBC_2.34` / 单 `@` 版本也去掉。
///
/// 解不出来就**原样返回**（`objc_msgSend`、`??`、`0x1234` 之类不该被我们猜）。
pub fn clean_symbol(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(rest) = s.strip_prefix("[inlined] ") {
        s = rest;
    }
    // "foo at src/main.rs:12:3" → "foo"
    if let Some(idx) = s.find(" at ") {
        s = &s[..idx];
    }
    // 符号版本尾巴：`@@GLIBC_2.34`（默认版本）或 `@GLIBC_2.2.5`（单 @ 版本）
    let version = s.find("@@").or_else(|| {
        // 单 `@`：只在后面看起来像版本号时才切（别把 `foo@bar` 这种名字砍掉）
        s.match_indices('@')
            .find(|(i, _)| {
                s.get(i + 1..)
                    .is_some_and(|rest| rest.chars().next().is_some_and(|c| c.is_ascii_uppercase()))
            })
            .map(|(i, _)| i)
    });
    if let Some(idx) = version {
        if idx > 0 {
            s = &s[..idx];
        }
    }
    let demangled = if s.starts_with("_R") || s.starts_with("_ZN") {
        rustc_demangle::try_demangle(s)
            .ok()
            .map(|d| format!("{d:#}"))
    } else {
        None
    };
    demangled.unwrap_or_else(|| s.to_string())
}

#[cfg(test)]
mod path_mapping_tests {
    use super::{map_path, PathMapping};
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn mapping(remote: &str, local: &str) -> PathMapping {
        PathMapping {
            remote: remote.to_string(),
            local: local.to_string(),
        }
    }

    #[test]
    fn parses_object_and_array_forms() {
        let object = json!({
            "pathMappings": { "/app": "/home/me/proj" },
            "substitutePath": [{ "from": "/srv", "to": "/work" }]
        });
        let list = PathMapping::from_launch_args(&object);
        assert!(list.contains(&mapping("/app", "/home/me/proj")));
        assert!(list.contains(&mapping("/srv", "/work")));

        let array = json!({
            "pathMappings": [
                { "remote": "/a", "local": "/b" },
                { "remoteRoot": "/c", "localRoot": "/d" }
            ]
        });
        let list = PathMapping::from_launch_args(&array);
        assert!(list.contains(&mapping("/a", "/b")));
        assert!(list.contains(&mapping("/c", "/d")));
    }

    #[test]
    fn maps_both_directions_with_longest_prefix() {
        let list = vec![
            mapping("/app", "/home/me/proj"),
            mapping("/app/src", "/home/me/proj/client"),
        ];
        let remote = Path::new("/app/src/main.rs");
        assert_eq!(
            map_path(remote, &list, true),
            PathBuf::from("/home/me/proj/client/main.rs")
        );
        let local = Path::new("/home/me/proj/src/main.rs");
        assert_eq!(
            map_path(local, &list, false),
            PathBuf::from("/app/src/main.rs")
        );
    }

    #[test]
    fn joining_root_does_not_double_separator() {
        let list = vec![mapping("/app", "/")];
        assert_eq!(
            map_path(Path::new("/app/src/main.rs"), &list, true),
            PathBuf::from("/src/main.rs")
        );
    }

    #[test]
    fn respects_path_boundaries() {
        let list = vec![mapping("/app", "/work")];
        assert_eq!(
            map_path(Path::new("/application/main.rs"), &list, true),
            PathBuf::from("/application/main.rs"),
            "/app 不能匹配 /application"
        );
    }

    #[test]
    fn child_sessions_inherit_or_override_mappings() {
        let parent = vec![mapping("/app", "/home/me/proj")];

        // 子会话没写映射 ⇒ 继承父会话
        let inherited = PathMapping::inherit_for_child(&parent, &json!({ "program": "/app/a" }));
        assert_eq!(inherited, parent);

        // 子会话显式写了 ⇒ 以子为准（不合并）
        let own = PathMapping::inherit_for_child(
            &parent,
            &json!({ "pathMappings": { "/other": "/tmp/other" } }),
        );
        assert_eq!(own, vec![mapping("/other", "/tmp/other")]);

        // 两边都没有 ⇒ 空（行为不变）
        assert!(PathMapping::inherit_for_child(&[], &json!({})).is_empty());
    }

    #[test]
    fn strips_non_dap_fields() {
        let args = json!({
            "program": "/tmp/a",
            "pathMappings": { "/app": "/work" },
            "substitutePath": [{ "from": "/a", "to": "/b" }],
        });
        let clean = PathMapping::strip_launch_args(&args);
        assert_eq!(
            clean.get("program").and_then(|v| v.as_str()),
            Some("/tmp/a")
        );
        assert!(clean.get("pathMappings").is_none());
        assert!(clean.get("substitutePath").is_none());
    }
}

#[cfg(test)]
mod clean_symbol_tests {
    use super::clean_symbol;

    #[test]
    fn demangles_rust_v0_and_drops_hash() {
        assert_eq!(clean_symbol("_RNvCs1TQt3UJmI7b_5rsdbg4main"), "rsdbg::main");
        // 带 hash 的 legacy 名字：`{:#}` 会把 `::h1234…` 去掉
        let legacy = "_ZN5rsdbg3add17h1234567890abcdefE";
        assert_eq!(clean_symbol(legacy), "rsdbg::add");
    }

    #[test]
    fn strips_lldb_decorations() {
        assert_eq!(clean_symbol("[inlined] foo at src/main.rs:12:3"), "foo");
        assert_eq!(clean_symbol("main at main.c:5"), "main");
    }

    #[test]
    fn strips_symbol_version_suffix() {
        assert_eq!(
            clean_symbol("__libc_start_main@@GLIBC_2.34"),
            "__libc_start_main"
        );
        assert_eq!(clean_symbol("foo@GLIBC_2.2.5"), "foo");
    }

    #[test]
    fn leaves_unknown_names_alone() {
        assert_eq!(clean_symbol("objc_msgSend"), "objc_msgSend");
        assert_eq!(clean_symbol("??"), "??");
        assert_eq!(clean_symbol("_RNvBROKEN"), "_RNvBROKEN");
    }
}
