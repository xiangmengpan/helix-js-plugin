//! 阶段 2 的会话协议类型：命令 / 事件 / 效果。
//!
//! 这里先放在现有的跨边界协议模块 `helix-js` 中，避免在阶段 2 提前拆 crate；
//! 阶段 5/6 抽 `helix-protocol` 时整体上移，形状保持不变。
//!
//! - [`Command`]：插件侧发起、需要会话/主线程应用的类型化操作。
//! - [`Effect`]：reducer 返回的效果描述，由对应 runtime 执行（UI 效果在主线程，
//!   fs/process 效果在异步 runtime）。
//! - [`Event`]：runtime 执行结果回灌给会话/插件的统一事件形状。

use crate::host::HostState;
use crate::types::{
    AsyncEvent, CacheLayoutReq, CloseLeafReq, ClosePanelReq, EqualizeLeafReq, FocusLeafDirReq,
    FocusLeafReq, FocusPanelReq, LayoutFixReq, MinimizeLeafReq, MovePanelReq, OpenPanelReq,
    OpenTerminalReq, PaneEmbedReq, PaneFloatReq, PaneMoveIntoReq, PanePinReq, PaneRaiseReq,
    ResizeLeafDirReq, ResizeLeafReq, SetReadonlyReq, SetRegisterReq, SplitLeafReq,
    StackActivateReq, StackCreateReq, StackRemoveReq, SwapLeafDirReq, SwapLeavesReq, TermClearReq,
    TermCloseReq, TermFeedReq, TermResizeReq, TermSaveReq, TermShowReq, ZoomLeafReq,
};
use std::cell::RefCell;
use std::collections::HashMap;

/// 拆分布局方向（与 helix-term `SplitDir` 同值；term 侧重导出为 `SplitDir`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneDir {
    /// 水平切分：左右两列
    H,
    /// 垂直切分：上下两行
    V,
}

/// 面板停靠边（与 helix-term `PanelSide` 同值；term 侧重导出为 `PanelSide`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneSide {
    Right,
    Left,
    Bottom,
}

/// `split` 的落点：切当前窗口 / 整窗 / 指定组（容器节点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitAt {
    /// 当前活动窗口（叶子）
    Active,
    /// 整窗切一刀：新窗口跨满整个区域的宽/高
    Root,
    /// 在指定组（容器节点）的整块区域上切
    Node(u64),
}

/// 一次已验证的 UI/布局变更描述（原 `helix-term::ui_op::UiOp` 的数据部分）。
#[derive(Debug, Clone, PartialEq)]
pub enum PaneOp {
    OpenPanel {
        id: u64,
        side: PaneSide,
        size: u16,
        focusable: bool,
        rail: bool,
        at: SplitAt,
        scope: Option<String>,
        owner: Option<String>,
    },
    ClosePanel {
        id: u64,
    },
    MovePanel {
        id: u64,
        side: PaneSide,
    },
    FocusPanel {
        id: u64,
    },
    SetReadonly {
        on: bool,
        all: bool,
    },
    SetRegister {
        text: String,
        register: Option<String>,
    },
    SplitLeaf {
        id: u64,
        dir: PaneDir,
        first: bool,
        size: u16,
        kind: String,
        cmd: Option<String>,
        at: SplitAt,
        owner: Option<String>,
    },
    MoveInto {
        id: u64,
        at: SplitAt,
        dir: PaneDir,
        first: bool,
        size: u16,
    },
    CloseLeaf {
        id: u64,
    },
    SetFloat {
        id: u64,
    },
    StackCreate {
        id: u64,
    },
    StackActivate {
        id: u64,
        member: u64,
    },
    StackRemove {
        id: u64,
    },
    RaiseLeaf {
        id: u64,
    },
    PinLeaf {
        id: u64,
        on: bool,
    },
    EmbedLeaf {
        id: u64,
    },
    Zoom {
        id: u64,
    },
    Unzoom,
    ResizeLeaf {
        id: u64,
        ratio: f32,
    },
    ResizeLeafDir {
        id: u64,
        dir: PaneDir,
        delta: f32,
    },
    SwapLeaves {
        id1: u64,
        id2: u64,
    },
    Minimize {
        id: u64,
        minimized: bool,
    },
    SetFixed {
        id: u64,
        fixed: bool,
    },
    FocusLeafDir {
        id: u64,
        dir: PaneDir,
        first: bool,
    },
    SwapLeafDir {
        id: u64,
        dir: PaneDir,
        first: bool,
    },
    Equalize {
        id: u64,
    },
    FocusLeaf {
        id: u64,
    },
    RestoreLayout {
        json: String,
    },
}

/// pane 族的未校验请求（边界解码用；校验在 term reducer/handler 中）。
#[derive(Debug)]
pub enum PaneCommand {
    OpenPanel(OpenPanelReq),
    ClosePanel(ClosePanelReq),
    MovePanel(MovePanelReq),
    FocusPanel(FocusPanelReq),
    SetReadonly(SetReadonlyReq),
    SetRegister(SetRegisterReq),
    SplitLeaf(SplitLeafReq),
    MoveInto(PaneMoveIntoReq),
    CloseLeaf(CloseLeafReq),
    PaneFloat(PaneFloatReq),
    PaneEmbed(PaneEmbedReq),
    PaneRaise(PaneRaiseReq),
    PanePin(PanePinReq),
    StackCreate(StackCreateReq),
    StackActivate(StackActivateReq),
    StackRemove(StackRemoveReq),
    ZoomLeaf(ZoomLeafReq),
    Unzoom,
    ResizeLeaf(ResizeLeafReq),
    ResizeLeafDir(ResizeLeafDirReq),
    FocusLeafDir(FocusLeafDirReq),
    SwapLeafDir(SwapLeafDirReq),
    EqualizeLeaf(EqualizeLeafReq),
    SwapLeaves(SwapLeavesReq),
    MinimizeLeaf(MinimizeLeafReq),
    LayoutFix(LayoutFixReq),
    FocusLeaf(FocusLeafReq),
    CacheLayout(CacheLayoutReq),
}

/// 终端 UI 族的请求（边界解码用；校验/执行在 term runtime）。
#[derive(Debug)]
pub enum TerminalCommand {
    Open(OpenTerminalReq),
    Feed(TermFeedReq),
    Show(TermShowReq),
    Clear(TermClearReq),
    Save(TermSaveReq),
    Resize(TermResizeReq),
    Close(TermCloseReq),
}

/// 类型化会话命令。
#[derive(Debug)]
pub enum Command {
    Pane(PaneCommand),
    Terminal(TerminalCommand),
}

/// 跨线程命令的纯数据形态（避免把平台 Command 放进协议类型）。
#[derive(Debug, Clone)]
pub enum ProcessCmd {
    Shell(String),
    Argv(Vec<String>),
}

/// 异步文件系统效果（由 async runtime 执行，结果以 [`Event::Fs`] 回灌）。
#[derive(Debug, Clone)]
pub enum FsEffect {
    Read {
        id: u64,
        path: String,
    },
    Write {
        id: u64,
        path: String,
        content: String,
    },
    Mkdir {
        id: u64,
        path: String,
    },
    Stat {
        id: u64,
        path: String,
    },
    Glob {
        id: u64,
        pattern: String,
    },
    ReadTree {
        id: u64,
        path: String,
        depth: Option<usize>,
    },
}

/// 异步进程效果（由 async runtime 执行，结果以 TermEvent 回灌）。
#[derive(Debug, Clone)]
pub enum ProcessEffect {
    RunAsync { id: u64, cmd: ProcessCmd },
    Spawn { id: u64, cmd: ProcessCmd, pty: bool },
}

/// reducer 返回的效果描述。
#[derive(Debug)]
pub enum Effect {
    Pane(PaneOp),
    Terminal(TerminalCommand),
    Fs(FsEffect),
    Process(ProcessEffect),
}

/// runtime 回灌的事件（fs 事件已接入现有异步事件通道；term 事件沿用现有进程通道）。
pub enum Event {
    Fs(AsyncEvent),
    Term(crate::types::TermEvent),
}

impl From<&crate::platform::Cmd> for ProcessCmd {
    fn from(cmd: &crate::platform::Cmd) -> Self {
        match cmd {
            crate::platform::Cmd::Shell(s) => ProcessCmd::Shell(s.clone()),
            crate::platform::Cmd::Argv(argv) => ProcessCmd::Argv(argv.clone()),
        }
    }
}

impl ProcessCmd {
    pub(crate) fn to_platform_cmd(&self) -> crate::platform::Cmd {
        match self {
            ProcessCmd::Shell(s) => crate::platform::Cmd::Shell(s.clone()),
            ProcessCmd::Argv(argv) => crate::platform::Cmd::Argv(argv.clone()),
        }
    }
}

/// 入队一条待执行效果；由 runtime 在引擎借用释放后 drain 执行。
pub fn push_effect_in(st: &HostState, effect: Effect) {
    st.pending_effects.borrow_mut().push(effect);
}

/// 进程效果在发起时已完成的宿主侧准备（控制通道 / pty 句柄），由 runtime 取走执行。
pub(crate) struct PendingProcess {
    pub(crate) ctrl_rx: std::sync::mpsc::Receiver<crate::types::TermCtrl>,
    pub(crate) pty: Option<PendingPty>,
}

pub(crate) struct PendingPty {
    pub(crate) cwd: Option<String>,
    pub(crate) env: Vec<(String, Option<String>)>,
    pub(crate) master: Box<dyn crate::pty::PtyMaster>,
    pub(crate) slave: crate::pty::PtyChildStdio,
}

#[derive(Default)]
pub(crate) struct PendingProcesses(RefCell<HashMap<u64, PendingProcess>>);

pub(crate) fn store_pending_process(st: &HostState, id: u64, pending: PendingProcess) {
    crate::host::with_extension::<PendingProcesses, _>(st, |m| {
        m.0.borrow_mut().insert(id, pending);
    });
}

pub(crate) fn take_pending_process(st: &HostState, id: u64) -> Option<PendingProcess> {
    crate::host::with_extension::<PendingProcesses, _>(st, |m| m.0.borrow_mut().remove(&id))
}

/// 执行队列里的异步效果；由 `with_engine_in` 在引擎借用释放后调用。
pub(crate) fn run_pending_effects(st: &HostState) {
    loop {
        let effects: Vec<Effect> = std::mem::take(&mut *st.pending_effects.borrow_mut());
        if effects.is_empty() {
            break;
        }
        for effect in effects {
            execute_async_effect(st, effect);
        }
    }
}

fn execute_async_effect(st: &HostState, effect: Effect) {
    match effect {
        Effect::Fs(effect) => spawn_fs_effect(st, effect),
        Effect::Process(effect) => crate::shell::execute_process_effect(st, effect),
        Effect::Pane(_) | Effect::Terminal(_) => {
            // UI/term 族效果由 helix-term 的 session_runtime 执行，不属于本 runtime。
            crate::log::error_in(
                st,
                "session-runtime",
                "UI effect routed to async runtime; ignored",
            );
        }
    }
}

const FS_WORKERS: usize = 2;
const FS_QUEUE_CAPACITY: usize = 64;

type FsJob = (FsEffect, crate::state::WakeSender<Event>);

/// Per-host bounded worker pool for async fs effects. Replaces one-thread-per-
/// effect so a plugin cannot exhaust OS threads by spamming async fs calls.
struct FsPool {
    tx: std::sync::mpsc::SyncSender<FsJob>,
}

impl Default for FsPool {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::sync_channel::<FsJob>(FS_QUEUE_CAPACITY);
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        for index in 0..FS_WORKERS {
            let rx = std::sync::Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("helix-js-fs-{index}"))
                .spawn(move || loop {
                    let job = {
                        let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                        guard.recv()
                    };
                    let Ok((effect, tx)) = job else {
                        break;
                    };
                    let event = execute_fs_effect(effect);
                    let _ = tx.send(Event::Fs(event));
                });
        }
        Self { tx }
    }
}

fn execute_fs_effect(effect: FsEffect) -> AsyncEvent {
    match effect {
        FsEffect::Read { id, path } => AsyncEvent::FsRead(
            id,
            std::fs::read_to_string(&path).map_err(|e| format!("read_file_async('{path}'): {e}")),
        ),
        FsEffect::Write { id, path, content } => AsyncEvent::FsWrite(
            id,
            std::fs::write(&path, &content).map_err(|e| format!("write_file_async('{path}'): {e}")),
        ),
        FsEffect::Mkdir { id, path } => AsyncEvent::FsWrite(
            id,
            std::fs::create_dir_all(&path).map_err(|e| format!("mkdir_async('{path}'): {e}")),
        ),
        FsEffect::Stat { id, path } => AsyncEvent::FsStat(
            id,
            std::fs::metadata(&path)
                .map(|m| crate::types::FsStat {
                    size: m.len(),
                    is_dir: m.is_dir(),
                    mtime: m
                        .modified()
                        .and_then(|t| {
                            t.duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .map_err(std::io::Error::other)
                        })
                        .unwrap_or(0),
                })
                .map_err(|e| format!("stat_async('{path}'): {e}")),
        ),
        FsEffect::Glob { id, pattern } => {
            AsyncEvent::FsGlob(id, crate::shell::glob_matches(&pattern))
        }
        FsEffect::ReadTree { id, path, depth } => {
            AsyncEvent::FsTree(id, crate::shell::tree_matches(&path, depth))
        }
    }
}

fn fs_error_event(effect: &FsEffect, message: &str) -> AsyncEvent {
    match effect {
        FsEffect::Read { id, .. } => AsyncEvent::FsRead(*id, Err(message.to_string())),
        FsEffect::Write { id, .. } | FsEffect::Mkdir { id, .. } => {
            AsyncEvent::FsWrite(*id, Err(message.to_string()))
        }
        FsEffect::Stat { id, .. } => AsyncEvent::FsStat(*id, Err(message.to_string())),
        FsEffect::Glob { id, .. } => AsyncEvent::FsGlob(*id, Err(message.to_string())),
        FsEffect::ReadTree { id, .. } => AsyncEvent::FsTree(*id, Err(message.to_string())),
    }
}

fn spawn_fs_effect(st: &HostState, effect: FsEffect) {
    let tx = st
        .async_events
        .borrow()
        .clone()
        .expect("ASYNC_EVENTS initialized");
    let id = match &effect {
        FsEffect::Read { id, .. }
        | FsEffect::Write { id, .. }
        | FsEffect::Mkdir { id, .. }
        | FsEffect::Stat { id, .. }
        | FsEffect::Glob { id, .. }
        | FsEffect::ReadTree { id, .. } => *id,
    };
    crate::state::js_dbg(format_args!("spawn async id={id}"));
    let result =
        crate::host::with_extension::<FsPool, _>(st, |pool| pool.tx.try_send((effect, tx.clone())));
    match result {
        Ok(()) => {}
        Err(std::sync::mpsc::TrySendError::Full((effect, tx))) => {
            let _ = tx.send(Event::Fs(fs_error_event(&effect, "async fs queue is full")));
        }
        Err(std::sync::mpsc::TrySendError::Disconnected((effect, tx))) => {
            let _ = tx.send(Event::Fs(fs_error_event(
                &effect,
                "async fs worker pool is unavailable",
            )));
        }
    }
}
