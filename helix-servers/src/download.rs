//! HTTP/local 下载与 sha256。环境（代理）由构造参数传入，不读环境变量。

use std::io::{Read as _, Write as _};
use std::path::Path;

use anyhow::{Context as _, Result};

/// mirror 前缀改写：`file://` 与本地路径原样；其余前置 mirror。
pub fn mirror_url(raw: &str, mirror: Option<&str>) -> String {
    let Some(prefix) = mirror.map(str::trim).filter(|p| !p.is_empty()) else {
        return raw.to_string();
    };
    if raw.starts_with("file:") || raw.starts_with('/') {
        raw.to_string()
    } else {
        format!("{prefix}{raw}")
    }
}

pub fn sha256_hex(path: &Path) -> Result<String> {
    Ok(sha256_bytes(&std::fs::read(path)?))
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// 下载边界。测试注入假实现，不触网。
pub trait Http {
    fn download(
        &self,
        url: &str,
        dest: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<()>;
}

/// 真实下载器：`file://` 本地复制；HTTP(S) 走 ureq（带超时与可选代理）。
pub struct UreqHttp {
    pub proxy: Option<String>,
}

impl UreqHttp {
    pub fn new(proxy: Option<String>) -> Self {
        Self { proxy }
    }

    fn agent(&self, timeout: std::time::Duration) -> ureq::Agent {
        let mut builder = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(10))
            .timeout(timeout);
        if let Some(proxy) = &self.proxy {
            if let Ok(p) = ureq::Proxy::new(proxy.trim()) {
                builder = builder.proxy(p);
            }
        }
        builder.build()
    }
}

/// 进度聚合：按字节阈值或时间间隔回调。
pub struct ProgressAgg<'a> {
    throttle_bytes: u64,
    throttle_dur: std::time::Duration,
    cb: &'a mut dyn FnMut(u64, Option<u64>),
    done: u64,
    last_bytes: u64,
    last_at: std::time::Instant,
}

impl<'a> ProgressAgg<'a> {
    pub fn new(
        throttle_bytes: u64,
        throttle_dur: std::time::Duration,
        cb: &'a mut dyn FnMut(u64, Option<u64>),
    ) -> Self {
        Self {
            throttle_bytes,
            throttle_dur,
            cb,
            done: 0,
            last_bytes: 0,
            last_at: std::time::Instant::now(),
        }
    }

    pub fn add(&mut self, bytes: u64, total: Option<u64>) {
        self.done += bytes;
        let now = std::time::Instant::now();
        if self.done >= self.last_bytes + self.throttle_bytes
            || now.duration_since(self.last_at) >= self.throttle_dur
        {
            self.last_bytes = self.done;
            self.last_at = now;
            (self.cb)(self.done, total);
        }
    }

    pub fn finish(&mut self, bytes: u64, total: Option<u64>) {
        self.done = self.done.max(bytes);
        self.last_bytes = self.done;
        (self.cb)(self.done, total);
    }
}

impl Http for UreqHttp {
    fn download(
        &self,
        url: &str,
        dest: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<()> {
        if let Some(path) = url.strip_prefix("file://") {
            let size = std::fs::copy(path, dest)
                .with_context(|| format!("copy {path} -> {}", dest.display()))?;
            progress(size, Some(size));
            return Ok(());
        }
        let resp = self
            .agent(std::time::Duration::from_secs(600))
            .get(url)
            .call()
            .with_context(|| format!("download {url}"))?;
        let total = resp
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok());
        let mut reader = resp.into_reader();
        let mut out = std::fs::File::create(dest)?;
        let mut buf = [0u8; 64 * 1024];
        let mut acc = 0u64;
        let mut agg = ProgressAgg::new(
            256 * 1024,
            std::time::Duration::from_millis(80),
            progress,
        );
        loop {
            let n = reader
                .read(&mut buf)
                .with_context(|| format!("read {url}"))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            acc += n as u64;
            agg.add(n as u64, total);
        }
        agg.finish(acc, total);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_only_rewrites_remote_urls() {
        assert_eq!(
            mirror_url("https://a/x", Some("https://m/")),
            "https://m/https://a/x"
        );
        assert_eq!(mirror_url("file:///a", Some("https://m/")), "file:///a");
        assert_eq!(mirror_url("/local/a", Some("https://m/")), "/local/a");
        assert_eq!(mirror_url("https://a/x", None), "https://a/x");
    }
}
