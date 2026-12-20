//! 工具来源 provider 与子进程边界。v1 只有 `managed`（安装/更新/卸载）与 `local`（只读）。

use std::path::Path;

use anyhow::{anyhow, Result};

use crate::plan::{
    plan_install, plan_remove, plan_update, ApplyOptions, Plan,
};
use crate::resolve::EnvSnapshot;
use crate::state::StateSnapshot;

pub trait ToolProvider {
    fn provider_name(&self) -> &'static str;
    fn plan_install(
        &self,
        state: &StateSnapshot,
        env: &EnvSnapshot,
        name: &str,
        version: Option<&str>,
        opts: &ApplyOptions,
    ) -> Result<Plan>;
    fn plan_update(
        &self,
        state: &StateSnapshot,
        env: &EnvSnapshot,
        name: &str,
        version: Option<&str>,
        opts: &ApplyOptions,
    ) -> Result<Plan>;
    fn plan_remove(&self, state: &StateSnapshot, env: &EnvSnapshot, name: &str) -> Result<Plan>;
}

pub struct ManagedProvider;

impl ToolProvider for ManagedProvider {
    fn provider_name(&self) -> &'static str {
        "managed"
    }

    fn plan_install(
        &self,
        state: &StateSnapshot,
        env: &EnvSnapshot,
        name: &str,
        version: Option<&str>,
        opts: &ApplyOptions,
    ) -> Result<Plan> {
        plan_install(state, env, name, version, opts)
    }

    fn plan_update(
        &self,
        state: &StateSnapshot,
        env: &EnvSnapshot,
        name: &str,
        version: Option<&str>,
        opts: &ApplyOptions,
    ) -> Result<Plan> {
        plan_update(state, env, name, version, opts)
    }

    fn plan_remove(&self, state: &StateSnapshot, env: &EnvSnapshot, name: &str) -> Result<Plan> {
        plan_remove(state, env, name)
    }
}

/// 只读本地 provider：不卸载、不安装。
pub struct LocalProvider;

impl ToolProvider for LocalProvider {
    fn provider_name(&self) -> &'static str {
        "local"
    }

    fn plan_install(
        &self,
        _state: &StateSnapshot,
        _env: &EnvSnapshot,
        name: &str,
        _version: Option<&str>,
        _opts: &ApplyOptions,
    ) -> Result<Plan> {
        Err(anyhow!(
            "'{name}' 由本地 provider 提供，不支持安装；交给系统包管理器或换成 managed provider"
        ))
    }

    fn plan_update(
        &self,
        _state: &StateSnapshot,
        _env: &EnvSnapshot,
        name: &str,
        _version: Option<&str>,
        _opts: &ApplyOptions,
    ) -> Result<Plan> {
        Err(anyhow!("'{name}' 由本地 provider 提供，不支持 update"))
    }

    fn plan_remove(&self, _state: &StateSnapshot, _env: &EnvSnapshot, name: &str) -> Result<Plan> {
        Err(anyhow!(
            "'{name}' 由本地 provider 提供，不支持卸载；如需停用自动挂接用 unmanage"
        ))
    }
}

#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// 子进程边界：工具配方（cmd + 参数数组）经此执行，不经 shell。
pub trait ProcessRunner {
    fn run(&self, cmd: &str, args: &[String], cwd: &Path) -> Result<ProcessOutput>;
}

pub struct SystemProcess;

impl ProcessRunner for SystemProcess {
    fn run(&self, cmd: &str, args: &[String], cwd: &Path) -> Result<ProcessOutput> {
        let out = std::process::Command::new(cmd)
            .args(args)
            .current_dir(cwd)
            .output()?;
        Ok(ProcessOutput {
            success: out.status.success(),
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}
