//! server 后台任务队列：JS 提交 items（task_id 由 JS 分配）→ 单 worker 串行执行
//! `ServerService` 的 plan/apply → 事件经 `helix_js::server_tasks::push_event` 回投主线程。
//! 写操作全部经 service 的单一 actor 与其它写流串行，不再有全局 OP_LOCK。

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use helix_js::server_tasks::TaskEventSender;
use helix_js::ServerTaskEvent;
use helix_servers::plan::ApplyOptions;
use helix_servers::service::ServerService;

struct Job {
    task_id: u64,
    items: Vec<(String, String, Option<String>)>,
    sender: TaskEventSender,
    service: Option<Arc<ServerService>>,
}

static WORKER: Mutex<Option<Sender<Job>>> = Mutex::new(None);
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

pub fn pending_jobs() -> usize {
    IN_FLIGHT.load(Ordering::SeqCst)
}

struct InFlightExit;
impl Drop for InFlightExit {
    fn drop(&mut self) {
        let _ = IN_FLIGHT.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
            Some(n.saturating_sub(1))
        });
    }
}

fn in_flight_enter() {
    IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
}

#[cfg(test)]
pub(crate) fn submit(
    task_id: u64,
    items: Vec<(String, String, Option<String>)>,
    sender: TaskEventSender,
) {
    submit_with_service(task_id, items, sender, None);
}

pub(crate) fn submit_with_service(
    task_id: u64,
    items: Vec<(String, String, Option<String>)>,
    sender: TaskEventSender,
    service: Option<Arc<ServerService>>,
) {
    if items.is_empty() {
        return;
    }
    in_flight_enter();
    let inline = {
        let mut slot = WORKER
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<Job>();
            match std::thread::Builder::new()
                .name("server-task-worker".to_string())
                .spawn(move || worker_loop(rx))
            {
                Ok(_) => *slot = Some(tx),
                Err(e) => log::warn!("server task worker spawn 失败({e});task {task_id} 内联执行"),
            }
        }
        match slot.as_mut() {
            Some(tx) => match tx.send(Job {
                task_id,
                items,
                sender: sender.clone(),
                service: service.clone(),
            }) {
                Ok(()) => None,
                Err(e) => {
                    *slot = None;
                    log::warn!("server task worker 已失效;task {task_id} 内联执行");
                    Some(e.0)
                }
            },
            None => Some(Job {
                task_id,
                items,
                sender: sender.clone(),
                service,
            }),
        }
    };
    if let Some(job) = inline {
        let Job {
            task_id,
            items,
            sender,
            service,
        } = job;
        run_batch(task_id, items, &sender, service.as_deref());
    }
}

fn worker_loop(rx: Receiver<Job>) {
    while let Ok(job) = rx.recv() {
        run_batch(job.task_id, job.items, &job.sender, job.service.as_deref());
    }
}

fn run_batch(
    task_id: u64,
    items: Vec<(String, String, Option<String>)>,
    sender: &TaskEventSender,
    service: Option<&ServerService>,
) {
    let _in_flight = InFlightExit;
    let seq = Arc::new(AtomicU32::new(0));
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_job(task_id, &items, sender, &seq, service);
    }));
    if let Err(payload) = res {
        EventSink::new(sender, task_id, Arc::clone(&seq), "").push(
            "error",
            Some(format!(
                "server task batch worker panic: {}",
                panic_msg(&*payload)
            )),
            None,
            None,
        );
    }
}

#[derive(Clone)]
struct EventSink {
    sender: TaskEventSender,
    task_id: u64,
    seq: Arc<AtomicU32>,
    name: String,
}

impl EventSink {
    fn new(sender: &TaskEventSender, task_id: u64, seq: Arc<AtomicU32>, name: &str) -> Self {
        Self {
            sender: sender.clone(),
            task_id,
            seq,
            name: name.to_string(),
        }
    }

    fn push(&self, kind: &str, msg: Option<String>, bytes: Option<u64>, total: Option<u64>) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let _ = self.sender.send(ServerTaskEvent {
            task_id: self.task_id,
            seq,
            name: self.name.clone(),
            kind: kind.to_string(),
            msg,
            bytes,
            total,
        });
    }
}

fn panic_msg(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        return (*s).to_string();
    }
    if let Some(s) = p.downcast_ref::<String>() {
        return s.clone();
    }
    "unknown panic payload".to_string()
}

fn run_job(
    task_id: u64,
    items: &[(String, String, Option<String>)],
    sender: &TaskEventSender,
    seq: &Arc<AtomicU32>,
    service: Option<&ServerService>,
) {
    for (op, name, version) in items {
        let sink = EventSink::new(sender, task_id, Arc::clone(seq), name);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let result = run_item(op, name, version.as_deref(), service, &sink);
            match result {
                Ok(msg) => sink.push("done", Some(msg), None, None),
                Err(e) => sink.push("error", Some(format!("{e:#}")), None, None),
            }
        }));
        if let Err(payload) = res {
            sink.push(
                "error",
                Some(format!("worker panic: {}", panic_msg(&*payload))),
                None,
                None,
            );
        }
    }
}

fn run_item(
    op: &str,
    name: &str,
    version: Option<&str>,
    service: Option<&ServerService>,
    sink: &EventSink,
) -> anyhow::Result<String> {
    match op {
        "install" | "update" | "remove" | "unmanage" => {}
        other => return Err(anyhow::anyhow!("unknown task op '{other}'")),
    }
    let service = service.ok_or_else(|| anyhow::anyhow!("server service 不可用"))?;
    match op {
        "install" => {
            let snapshot = service.snapshot();
            let opts = ApplyOptions {
                allow_unverified: snapshot.manifest.settings.allow_unverified,
                allow_project_changes: false,
            };
            let plan = service.plan_install(name, version, opts)?;
            sink.push("phase", Some("downloading".into()), None, None);
            let progress_sink = sink.clone();
            let applied = service.apply(&plan, opts, move |bytes, total| {
                progress_sink.push("progress", None, Some(bytes), total);
            })?;
            sink.push("phase", Some("applying config".into()), None, None);
            Ok(applied.message)
        }
        "update" => {
            let snapshot = service.snapshot();
            let opts = ApplyOptions {
                allow_unverified: snapshot.manifest.settings.allow_unverified,
                allow_project_changes: false,
            };
            let plan = service.plan_update(name, version, opts)?;
            sink.push("phase", Some("downloading".into()), None, None);
            let progress_sink = sink.clone();
            let applied = service.apply(&plan, opts, move |bytes, total| {
                progress_sink.push("progress", None, Some(bytes), total);
            })?;
            sink.push("phase", Some("applying config".into()), None, None);
            Ok(applied.message)
        }
        "remove" => {
            let plan = service.plan_remove(name)?;
            service.apply(&plan, ApplyOptions::default(), |_, _| {})?;
            Ok(format!("removed '{name}'"))
        }
        "unmanage" => {
            let snapshot = service.snapshot();
            let effective = service.effective();
            let available = effective
                .tool(name)
                .map(|t| {
                    matches!(
                        t.availability,
                        helix_servers::resolve::Availability::Managed { .. }
                            | helix_servers::resolve::Availability::Local { .. }
                    )
                })
                .unwrap_or(false);
            if !available {
                return Err(anyhow::anyhow!("server '{name}' 未安装/不在 PATH"));
            }
            let on = !snapshot.is_ignored(name);
            service.set_ignored(name, on)?;
            Ok(if on {
                format!("'{name}' 已停用挂接")
            } else {
                format!("'{name}' 已恢复挂接")
            })
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    fn lock() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn task_sender(st: &helix_js::host::HostState) -> TaskEventSender {
        helix_js::server_tasks::task_event_sender_in(st)
    }

    #[test]
    fn run_batch_errors_for_unknown_ops_without_download_hook_state() {
        let _g = lock();
        let host = helix_js::host::JsHost::new();
        let st = host.state();
        let _ = helix_js::server_tasks::drain_events_in(st);
        let sender = task_sender(st);
        run_batch(
            8001,
            vec![
                ("remove".to_string(), "ghost-ls".to_string(), None),
                ("bogus".to_string(), "x".to_string(), None),
            ],
            &sender,
            None,
        );
        let evs: Vec<_> = helix_js::server_tasks::drain_events_in(st)
            .into_iter()
            .filter(|e| e.task_id == 8001)
            .collect();
        assert_eq!(evs.len(), 2, "两个 item 各推一个 error 事件");
        assert!(evs.iter().all(|e| e.kind == "error"), "{evs:?}");
        assert_eq!((evs[0].seq, evs[1].seq), (0, 1), "seq 连续");
    }

    #[test]
    fn worker_submits_and_pushes_error_event() {
        let _g = lock();
        let host = helix_js::host::JsHost::new();
        let st = host.state();
        let _ = helix_js::server_tasks::drain_events_in(st);
        let sender = task_sender(st);
        submit(
            7001,
            vec![("bogus".to_string(), "x".to_string(), None)],
            sender,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            for ev in helix_js::server_tasks::drain_events_in(st) {
                if ev.task_id == 7001 {
                    assert_eq!(ev.kind, "error", "{ev:?}");
                    assert_eq!(ev.name, "x");
                    assert!(
                        ev.msg.as_deref().unwrap_or("").contains("unknown task op"),
                        "{ev:?}"
                    );
                    assert_eq!(ev.seq, 0, "首事件 seq=0");
                    return;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "worker 事件 5s 内未到达"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn pending_jobs_counts_unfinished_batches_without_underflow() {
        let _g = lock();
        let host = helix_js::host::JsHost::new();
        let st = host.state();
        let _ = helix_js::server_tasks::drain_events_in(st);
        let sender = task_sender(st);
        assert_eq!(pending_jobs(), 0, "初态无在途批次");

        run_batch(
            8201,
            vec![("bogus".to_string(), "z".to_string(), None)],
            &sender,
            None,
        );
        assert_eq!(pending_jobs(), 0, "直接 run_batch 不得把计数减成负数");

        in_flight_enter();
        assert_eq!(pending_jobs(), 1, "入队前自增,提交即刻可见");
        run_batch(
            8202,
            vec![("bogus".to_string(), "z".to_string(), None)],
            &sender,
            None,
        );
        assert_eq!(pending_jobs(), 0, "批次收尾后归零");

        submit(
            8203,
            vec![("bogus".to_string(), "z".to_string(), None)],
            sender,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while pending_jobs() != 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "submit 的批次 5s 内在途计数未归零"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let _ = helix_js::server_tasks::drain_events_in(st);
    }
}
