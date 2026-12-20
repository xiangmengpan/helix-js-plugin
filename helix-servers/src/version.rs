//! 平台信息、rust triple 与 URL 模板展开。纯函数，环境由 [`Platform::current`] 在边界采集。

use crate::manifest::ArchiveAsset;

/// 运行平台快照。测试可构造任意平台而不读 `std::env::consts`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Platform {
    pub os: String,
    pub arch: String,
    pub triple: String,
}

impl Platform {
    pub fn current() -> Self {
        let os = std::env::consts::OS.to_string();
        let arch = std::env::consts::ARCH.to_string();
        let triple = rust_triple(&os, &arch).to_string();
        Self { os, arch, triple }
    }

    pub fn new(os: &str, arch: &str) -> Self {
        Self {
            os: os.to_string(),
            arch: arch.to_string(),
            triple: rust_triple(os, arch).to_string(),
        }
    }
}

/// rust target triple（release asset 命名常用）；不支持的平台返回空串。
pub fn rust_triple(os: &str, arch: &str) -> &'static str {
    match (os, arch) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("linux", "arm") => "arm-unknown-linux-gnueabihf",
        ("linux", "riscv64") => "riscv64gc-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        _ => "",
    }
}

/// 当前平台可能对应的 Mason target 名（按优先级）。
pub fn platform_targets(platform: &Platform) -> Vec<&'static str> {
    match (platform.os.as_str(), platform.arch.as_str()) {
        ("linux", "x86_64") => vec!["linux_x64_musl", "linux_x64_gnu", "linux_x64"],
        ("linux", "aarch64") => vec!["linux_arm64_musl", "linux_arm64_gnu", "linux_arm64"],
        ("linux", "x86") => vec!["linux_x86"],
        ("macos", "x86_64") => vec!["darwin_x64"],
        ("macos", "aarch64") => vec!["darwin_arm64"],
        ("windows", "x86_64") => vec!["win_x64"],
        ("windows", "aarch64") => vec!["win_arm64"],
        _ => Vec::new(),
    }
}

/// 按当前平台从资产表选一条（无匹配 → None，调用方回落单模板）。
pub fn pick_asset<'a>(assets: &'a [ArchiveAsset], platform: &Platform) -> Option<&'a ArchiveAsset> {
    platform_targets(platform)
        .into_iter()
        .find_map(|t| assets.iter().find(|a| a.target == t))
}

/// 展开 `{version}` / `{os}` / `{arch}` / `{triple}` 占位。
pub fn expand_template(template: &str, version: &str, platform: &Platform) -> String {
    template
        .replace("{version}", version)
        .replace("{os}", &platform.os)
        .replace("{arch}", &platform.arch)
        .replace("{triple}", &platform.triple)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_all_placeholders() {
        let p = Platform::new("linux", "x86_64");
        assert_eq!(
            expand_template(
                "https://x/{version}/{os}-{arch}/{triple}",
                "1.2.3",
                &p
            ),
            "https://x/1.2.3/linux-x86_64/x86_64-unknown-linux-gnu"
        );
    }

    #[test]
    fn picks_platform_specific_asset() {
        let p = Platform::new("linux", "x86_64");
        let assets = vec![
            ArchiveAsset {
                target: "darwin_arm64".into(),
                url: "d".into(),
                bin_rel: String::new(),
            },
            ArchiveAsset {
                target: "linux_x64_gnu".into(),
                url: "l".into(),
                bin_rel: "bin/x".into(),
            },
        ];
        assert_eq!(pick_asset(&assets, &p).unwrap().url, "l");
        assert!(pick_asset(&assets, &Platform::new("plan9", "mips")).is_none());
    }
}
