//! 会话级 server manager service（阶段 4 核心）：
//! 持有 `StateSnapshot` + `EnvSnapshot`，单一后台 actor 串行执行写操作，
//! 读方只取快照与 revision。路径、PATH、配方文件由构造参数注入（不读进程环境变量）。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use anyhow::{anyhow, Result};
use crate::download::UreqHttp;
use crate::executor::{self, Applied};
use crate::manifest::Manifest;
use crate::paths as sm_paths;
use crate::plan::{self, ApplyOptions, Plan};
use crate::provider::SystemProcess;
use crate::resolve::{resolve, EffectiveTools, EnvSnapshot};
use crate::state::StateSnapshot;
use crate::version::Platform;

/// 构造参数（由 Application/测试显式传入）。
#[derive(Debug, Clone)]
pub struct ServiceConfig {
    pub managed_root: PathBuf,
    /// PATH 快照（`join_paths` 后的值）；None = 不做本地探测。
    pub path_env: Option<OsString>,
    /// 用户配方文件（`server-manager-recipes.toml`）。
    pub recipes_file: Option<PathBuf>,
    /// legacy `config.toml` 路径（只用于产生迁移警告）。
    pub config_file: Option<PathBuf>,
    /// 是否探测受管 bin 的 `--version`（后台 actor 内执行）。
    pub probe_versions: bool,
    pub proxy: Option<String>,
    /// 仅测试：apply 前模拟慢下载（毫秒），用于验证读方不被阻塞。
    #[cfg(test)]
    pub apply_delay_ms: u64,
}

struct Shared {
    state: Arc<StateSnapshot>,
    env: Arc<EnvSnapshot>,
    revision: u64,
}

enum PlanRequest {
    Install {
        name: String,
        version: Option<String>,
        opts: ApplyOptions,
    },
    Update {
        name: String,
        version: Option<String>,
        opts: ApplyOptions,
    },
    Remove {
        name: String,
    },
}

impl Clone for PlanRequest {
    fn clone(&self) -> Self {
        match self {
            PlanRequest::Install {
                name,
                version,
                opts,
            } => PlanRequest::Install {
                name: name.clone(),
                version: version.clone(),
                opts: *opts,
            },
            PlanRequest::Update {
                name,
                version,
                opts,
            } => PlanRequest::Update {
                name: name.clone(),
                version: version.clone(),
                opts: *opts,
            },
            PlanRequest::Remove { name } => PlanRequest::Remove { name: name.clone() },
        }
    }
}

type ProgressFn = Box<dyn FnMut(u64, Option<u64>) + Send>;

enum Command {
    Plan(PlanRequest, Sender<Result<Plan>>),
    Apply(Plan, ApplyOptions, ProgressFn, Sender<Result<Applied>>),
    Reload(Sender<Result<u64>>),
    SetIgnored {
        name: String,
        ignored: bool,
        reply: Sender<Result<()>>,
    },
    Shutdown,
}

pub struct ServerService {
    shared: Arc<Mutex<Shared>>,
    tx: Mutex<Sender<Command>>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl ServerService {
    pub fn new(config: ServiceConfig) -> Result<Arc<Self>> {
        let (state, env) = load_world(&config)?;
        let shared = Arc::new(Mutex::new(Shared {
            state: Arc::new(state),
            env: Arc::new(env),
            revision: 1,
        }));
        let (tx, rx) = mpsc::channel::<Command>();
        let shared_for_actor = Arc::clone(&shared);
        let join = std::thread::Builder::new()
            .name("server-service".to_string())
            .spawn(move || actor_loop(config, shared_for_actor, rx))?;
        Ok(Arc::new(Self {
            shared,
            tx: Mutex::new(tx),
            join: Mutex::new(Some(join)),
        }))
    }

    /// 测试入口：显式受管根与 PATH 目录，不探测版本、不读用户配方。
    pub fn for_test(managed_root: &Path, path_dirs: &[PathBuf]) -> Result<Arc<Self>> {
        let path_env = if path_dirs.is_empty() {
            None
        } else {
            Some(std::env::join_paths(path_dirs)?)
        };
        Self::new(ServiceConfig {
            managed_root: managed_root.to_path_buf(),
            path_env,
            recipes_file: None,
            config_file: None,
            probe_versions: false,
            proxy: None,
            #[cfg(test)]
            apply_delay_ms: 0,
        })
    }

    pub fn snapshot(&self) -> Arc<StateSnapshot> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).state.clone()
    }

    pub fn env(&self) -> Arc<EnvSnapshot> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).env.clone()
    }

    pub fn revision(&self) -> u64 {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).revision
    }

    /// 一次性取状态与环境的一致快照并解析。
    pub fn effective(&self) -> EffectiveTools {
        let (state, env) = {
            let guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (guard.state.clone(), guard.env.clone())
        };
        resolve(&state, &env)
    }

    pub fn plan_install(
        &self,
        name: &str,
        version: Option<&str>,
        opts: ApplyOptions,
    ) -> Result<Plan> {
        self.request_plan(PlanRequest::Install {
            name: name.to_string(),
            version: version.map(str::to_string),
            opts,
        })
    }

    pub fn plan_update(
        &self,
        name: &str,
        version: Option<&str>,
        opts: ApplyOptions,
    ) -> Result<Plan> {
        self.request_plan(PlanRequest::Update {
            name: name.to_string(),
            version: version.map(str::to_string),
            opts,
        })
    }

    pub fn plan_remove(&self, name: &str) -> Result<Plan> {
        self.request_plan(PlanRequest::Remove {
            name: name.to_string(),
        })
    }

    pub fn apply(
        &self,
        plan: &Plan,
        opts: ApplyOptions,
        progress: impl FnMut(u64, Option<u64>) + Send + 'static,
    ) -> Result<Applied> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(Command::Apply(
            plan.clone(),
            opts,
            Box::new(progress),
            reply_tx,
        ))?;
        reply_rx
            .recv()
            .map_err(|_| anyhow!("server service actor 已退出"))?
    }

    pub fn reload(&self) -> Result<u64> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(Command::Reload(reply_tx))?;
        reply_rx
            .recv()
            .map_err(|_| anyhow!("server service actor 已退出"))?
    }

    pub fn set_ignored(&self, name: &str, ignored: bool) -> Result<()> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(Command::SetIgnored {
            name: name.to_string(),
            ignored,
            reply: reply_tx,
        })?;
        reply_rx
            .recv()
            .map_err(|_| anyhow!("server service actor 已退出"))?
    }

    fn request_plan(&self, request: PlanRequest) -> Result<Plan> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(Command::Plan(request, reply_tx))?;
        reply_rx
            .recv()
            .map_err(|_| anyhow!("server service actor 已退出"))?
    }

    fn send(&self, command: Command) -> Result<()> {
        self.tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(command)
            .map_err(|_| anyhow!("server service actor 已退出"))
    }
}

impl Drop for ServerService {
    fn drop(&mut self) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(Command::Shutdown);
        if let Some(join) = self
            .join
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = join.join();
        }
    }
}

fn load_manifest(config: &ServiceConfig) -> Result<Manifest> {
    let user_text = config
        .recipes_file
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok());
    let legacy_text = config
        .config_file
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok());
    Manifest::load(
        crate::BUILTIN_RECIPES_TOML,
        user_text.as_deref(),
        legacy_text.as_deref(),
    )
}

fn collect_env_with_probes(config: &ServiceConfig, manifest: &Manifest) -> EnvSnapshot {
    let mut wanted = std::collections::BTreeSet::new();
    for spec in &manifest.specs {
        wanted.insert(spec.bin_name.clone());
        wanted.extend(spec.requires.iter().cloned());
    }
    let mut env = sm_paths::collect_env_for_names(
        &config.managed_root,
        config.path_env.as_deref(),
        Platform::current(),
        &wanted,
    );
    if config.probe_versions {
        for spec in &manifest.specs {
            let bin_name = match manifest.get(&spec.name) {
                Some(s) => &s.bin_name,
                None => continue,
            };
            let path = env.managed_root.join("bin").join(bin_name);
            if env.managed_bins.contains(bin_name) {
                let v = sm_paths::probe_version(&path);
                env.probe.insert(path, v);
            }
        }
    }
    env
}

fn load_world(config: &ServiceConfig) -> Result<(StateSnapshot, EnvSnapshot)> {
    let manifest = load_manifest(config)?;
    let env = collect_env_with_probes(config, &manifest);
    let state = sm_paths::load_state(manifest, &config.managed_root);
    Ok((state, env))
}

fn actor_loop(config: ServiceConfig, shared: Arc<Mutex<Shared>>, rx: Receiver<Command>) {
    let publish = |state: StateSnapshot, env: EnvSnapshot, bump: bool| {
        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        guard.state = Arc::new(state);
        guard.env = Arc::new(env);
        if bump {
            guard.revision = guard.revision.wrapping_add(1);
        }
        guard.revision
    };

    while let Ok(command) = rx.recv() {
        match command {
            Command::Shutdown => break,
            Command::Plan(request, reply) => {
                let result = (|| {
                    let (state, env) = {
                        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                        (guard.state.clone(), guard.env.clone())
                    };
                    match &request {
                        PlanRequest::Install {
                            name,
                            version,
                            opts,
                        } => plan::plan_install(&state, &env, name, version.as_deref(), opts),
                        PlanRequest::Update {
                            name,
                            version,
                            opts,
                        } => plan::plan_update(&state, &env, name, version.as_deref(), opts),
                        PlanRequest::Remove { name } => plan::plan_remove(&state, &env, name),
                    }
                })();
                let _ = reply.send(result);
            }
            Command::Apply(plan, opts, mut progress, reply) => {
                #[cfg(test)]
                if config.apply_delay_ms > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(config.apply_delay_ms));
                }
                let http = UreqHttp::new(config.proxy.clone());
                let result = executor::apply(
                    &plan,
                    &opts,
                    &config.managed_root,
                    &http,
                    &SystemProcess,
                    &mut |bytes, total| progress(bytes, total),
                );
                if result.is_ok() {
                    match load_world(&config) {
                        Ok((state, env)) => {
                            publish(state, env, true);
                        }
                        Err(err) => {
                            let _ = reply.send(Err(err));
                            continue;
                        }
                    }
                }
                let _ = reply.send(result);
            }
            Command::Reload(reply) => {
                let result = load_world(&config).map(|(state, env)| {
                    let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                    guard.state = Arc::new(state);
                    guard.env = Arc::new(env);
                    guard.revision = guard.revision.wrapping_add(1);
                    guard.revision
                });
                let _ = reply.send(result);
            }
            Command::SetIgnored {
                name,
                ignored,
                reply,
            } => {
                let result = (|| -> Result<()> {
                    let mut ignored_set = sm_paths::read_ignored(&config.managed_root);
                    if ignored {
                        ignored_set.insert(name.clone());
                    } else {
                        ignored_set.remove(&name);
                    }
                    sm_paths::write_ignored(&config.managed_root, &ignored_set)?;
                    let (state, env) = load_world(&config)?;
                    publish(state, env, true);
                    Ok(())
                })();
                let _ = reply.send(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::sha256_hex;
    use crate::resolve::Availability;

    fn tar_gz(entry: &str, content: &[u8]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder.append_data(&mut header, entry, content).unwrap();
        let tar = builder.into_inner().unwrap();
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut enc, &tar).unwrap();
        enc.finish().unwrap()
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let rel = dir.path().join("rel/1.0.0");
        std::fs::create_dir_all(&rel).unwrap();
        let archive = rel.join("demo.tar.gz");
        std::fs::write(&archive, tar_gz("rel/demo", b"#!/bin/sh\necho v1\n")).unwrap();
        let sha = sha256_hex(&archive).unwrap();
        let recipes = dir.path().join("recipes.toml");
        std::fs::write(
            &recipes,
            format!(
                "[server-manager.registry.demo]\nurl = \"file://{}/rel/{{version}}/demo.tar.gz\"\nversion = \"1.0.0\"\nsha256 = \"{sha}\"\nstrip = 1\nbin = \"demo\"\nbin-name = \"demo\"\nlanguages = [\"rust\"]\n",
                dir.path().display()
            ),
        )
        .unwrap();
        let root = dir.path().join("managed");
        (dir, root, recipes, sha)
    }

    #[test]
    fn for_test_service_resolves_builtin_and_tracks_revision() {
        let dir = tempfile::tempdir().unwrap();
        let svc = ServerService::for_test(&dir.path().join("managed"), &[]).unwrap();
        assert_eq!(svc.revision(), 1);
        let eff = svc.effective();
        assert!(eff.tool("rust-analyzer").is_some());
        let rev = svc.reload().unwrap();
        assert_eq!(rev, 2);
    }

    #[test]
    fn actor_applies_plan_and_publishes_new_state() {
        let (_dir, root, recipes, _sha) = fixture();
        let svc = ServerService::new(ServiceConfig {
            managed_root: root.clone(),
            path_env: None,
            recipes_file: Some(recipes.clone()),
            config_file: None,
            probe_versions: false,
            proxy: None,
            #[cfg(test)]
            apply_delay_ms: 0,
        })
        .unwrap();
        assert!(matches!(
            svc.effective().tool("demo").unwrap().availability,
            Availability::Missing
        ));
        let plan = svc.plan_install("demo", None, ApplyOptions::default()).unwrap();
        let progress_seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let progress_seen_for_cb = Arc::clone(&progress_seen);
        let applied = svc
            .apply(&plan, ApplyOptions::default(), move |bytes, _| {
                progress_seen_for_cb.fetch_add(bytes, std::sync::atomic::Ordering::SeqCst);
            })
            .unwrap();
        assert_eq!(applied.name, "demo");
        assert!(progress_seen.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert!(root.join("demo/demo").is_file());
        assert!(root.join(".meta/demo.json").is_file());
        // 应用成功后 actor 已刷新状态与 revision
        assert!(svc.revision() >= 2);
        assert!(svc.effective().tool("demo").unwrap().availability
            == Availability::Managed {
                path: root.join("bin/demo"),
                version: None,
            });
        // 再次 plan install 被拒；update 可规划；env 快照含受管 bin
        assert!(svc.plan_install("demo", None, ApplyOptions::default()).is_err());
        assert!(svc.plan_update("demo", Some("1.0.0"), ApplyOptions::default()).is_ok());
        assert!(svc.env().managed_bins.contains("demo"));
        // unmanage 更新 ignored 并 bump revision
        let before = svc.revision();
        svc.set_ignored("demo", true).unwrap();
        assert!(svc.revision() > before);
        assert!(svc.snapshot().is_ignored("demo"));
        if let Some(rust) = svc.effective().languages.get("rust") {
            assert!(rust.lsp.iter().all(|a| a.name != "demo"));
        }
        // remove 后回到 Missing（本机无 demo）
        let plan = svc.plan_remove("demo").unwrap();
        let applied = svc.apply(&plan, ApplyOptions::default(), |_, _| {}).unwrap();
        assert!(applied.message.contains("removed"));
        assert!(!root.join("demo/demo").exists());
    }

    #[test]
    fn unverified_recipe_blocked_through_service() {
        let dir = tempfile::tempdir().unwrap();
        let rel = dir.path().join("rel/1.0.0");
        std::fs::create_dir_all(&rel).unwrap();
        let archive = rel.join("u.tar.gz");
        std::fs::write(&archive, tar_gz("rel/u", b"#!/bin/sh\n")).unwrap();
        let recipes = dir.path().join("recipes.toml");
        std::fs::write(
            &recipes,
            format!(
                "[server-manager.registry.u]\nurl = \"file://{}/rel/{{version}}/u.tar.gz\"\nversion = \"1.0.0\"\nstrip = 1\nbin = \"u\"\nbin-name = \"u\"\nlanguages = [\"go\"]\n",
                dir.path().display()
            ),
        )
        .unwrap();
        let root = dir.path().join("managed");
        let svc = ServerService::new(ServiceConfig {
            managed_root: root.clone(),
            path_env: None,
            recipes_file: Some(recipes),
            config_file: None,
            probe_versions: false,
            proxy: None,
            #[cfg(test)]
            apply_delay_ms: 0,
        })
        .unwrap();
        let plan = svc.plan_install("u", None, ApplyOptions::default()).unwrap();
        assert!(plan.blocked.is_some());
        let err = svc.apply(&plan, ApplyOptions::default(), |_, _| {}).unwrap_err();
        assert!(format!("{err:#}").contains("sha256") || format!("{err:#}").contains("未校验"));
        assert!(!root.exists());
    }
    #[test]
    fn reads_do_not_block_during_apply() {
        let (_dir, root, recipes, _sha) = fixture();
        let svc = ServerService::new(ServiceConfig {
            managed_root: root.clone(),
            path_env: None,
            recipes_file: Some(recipes),
            config_file: None,
            probe_versions: false,
            proxy: None,
            apply_delay_ms: 300,
        })
        .unwrap();
        let plan = svc.plan_install("demo", None, ApplyOptions::default()).unwrap();
        let svc2 = Arc::clone(&svc);
        let (tx, rx) = mpsc::channel::<bool>();
        let worker = std::thread::spawn(move || {
            let _ = tx.send(svc2.apply(&plan, ApplyOptions::default(), |_, _| {}).is_ok());
        });
        let start = std::time::Instant::now();
        let mut max_latency = std::time::Duration::ZERO;
        loop {
            let t0 = std::time::Instant::now();
            let _ = svc.effective();
            let _ = svc.snapshot();
            let latency = t0.elapsed();
            if latency > max_latency {
                max_latency = latency;
            }
            if rx.try_recv().is_ok() {
                break;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(5));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        worker.join().unwrap();
        assert!(start.elapsed() >= std::time::Duration::from_millis(250));
        assert!(
            max_latency < std::time::Duration::from_millis(100),
            "reads blocked during apply: {max_latency:?}"
        );
        assert!(svc.revision() >= 2);
    }

}
