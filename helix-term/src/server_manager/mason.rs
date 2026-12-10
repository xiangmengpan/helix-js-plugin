//! Mason registry → server-manager 配方（离线转换）。
//!
//! 只处理 **LSP + `pkg:github` 资产**：
//! - 输出 `[server-manager.registry.<name>]` + `[[...asset]]`，由现有
//!   `parse_registry_table` 解析；
//! - 不生成 `cmd`，远端元数据不会变成任意命令；
//! - 不支持/映射不了的条目跳过并计入报告。
//!
//! 入口是 `:server registry update/check`；启动时不联网，只读生成文件。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context as _, Result};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use super::registry;

pub(crate) const DEFAULT_SOURCE: &str =
    "https://github.com/mason-org/mason-registry/releases/latest/download/registry.json.zip";

/// 生成文件里的元数据表名。
pub(crate) const META_TABLE: &str = "mason";

#[derive(Debug, Default)]
pub(crate) struct Report {
    pub converted: usize,
    pub skipped: usize,
    pub reasons: BTreeMap<&'static str, usize>,
    pub names: Vec<String>,
}

impl Report {
    fn skip(&mut self, reason: &'static str) {
        self.skipped += 1;
        *self.reasons.entry(reason).or_default() += 1;
    }

    pub(crate) fn summary(&self) -> String {
        let reasons = self
            .reasons
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ");
        if reasons.is_empty() {
            format!("{} 条", self.converted)
        } else {
            format!(
                "{} 条（跳过 {}：{}）",
                self.converted, self.skipped, reasons
            )
        }
    }
}

#[derive(Debug)]
pub(crate) struct Conversion {
    pub toml: String,
    pub report: Report,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
struct Package {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    homepage: Option<String>,
    #[serde(default)]
    languages: Vec<String>,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    source: Option<Source>,
    #[serde(default)]
    bin: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Deserialize)]
struct Source {
    #[serde(default)]
    id: String,
    #[serde(default)]
    asset: Option<Assets>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Assets {
    One(Asset),
    Many(Vec<Asset>),
}

#[derive(Debug, Deserialize)]
struct Asset {
    #[serde(default)]
    target: Option<Targets>,
    #[serde(default)]
    file: Option<FileSpec>,
    #[serde(default)]
    bin: Option<BinSpec>,
}

/// `asset.bin` 可能是单个字符串，也可能是 `{lsp,dap}` 映射。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum BinSpec {
    One(String),
    Many(BTreeMap<String, String>),
}

impl BinSpec {
    fn lsp(&self) -> Option<&str> {
        match self {
            BinSpec::One(one) => (!one.is_empty()).then_some(one.as_str()),
            BinSpec::Many(many) => many
                .get("lsp")
                .or_else(|| (many.len() == 1).then(|| many.values().next()).flatten())
                .map(String::as_str),
        }
    }
}

/// `asset.file` 可能是单个字符串，也可能是数组（二进制 + man page 等）。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FileSpec {
    One(String),
    Many(Vec<String>),
}

impl FileSpec {
    fn main(&self) -> Option<&str> {
        match self {
            FileSpec::One(one) => (!one.is_empty()).then_some(one.as_str()),
            FileSpec::Many(many) => many.iter().find(|f| !f.is_empty()).map(String::as_str),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Targets {
    One(String),
    Many(Vec<String>),
}

fn known_targets(asset: &Asset) -> Vec<String> {
    let Some(targets) = asset.target.as_ref() else {
        return Vec::new();
    };
    let list = match targets {
        Targets::One(one) => vec![one.clone()],
        Targets::Many(many) => many.clone(),
    };
    list.into_iter()
        .filter(|t| TARGETS.contains(&t.as_str()))
        .collect()
}

/// 我们认识的 Mason target。策略与 `registry::platform_targets()` 一致，
/// 但这里是全平台集合（生成文件要跨平台）。
const TARGETS: &[&str] = &[
    "linux_x64_musl",
    "linux_x64_gnu",
    "linux_x64",
    "linux_arm64_musl",
    "linux_arm64_gnu",
    "linux_arm64",
    "linux_x86",
    "darwin_x64",
    "darwin_arm64",
    "win_x64",
    "win_arm64",
    "win_x86",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AssetKind {
    Zip,
    TarGz,
    TarXz,
    TarZst,
    Gz,
    /// 裸二进制（非归档；直接落盘 + chmod）
    Raw,
}

impl AssetKind {
    fn of(file: &str) -> Option<Self> {
        let file = file.split(':').next().unwrap_or(file);
        let lower = file.to_ascii_lowercase();
        if lower.ends_with(".tar.gz") {
            Some(Self::TarGz)
        } else if lower.ends_with(".tar.xz") {
            Some(Self::TarXz)
        } else if lower.ends_with(".tar.zst") {
            Some(Self::TarZst)
        } else if lower.ends_with(".zip") {
            Some(Self::Zip)
        } else if lower.ends_with(".gz") {
            Some(Self::Gz)
        } else if lower.ends_with(".exe") || !lower.rsplit('/').next()?.contains('.') {
            Some(Self::Raw)
        } else {
            None
        }
    }
}

/// v1：裸二进制暂时不生成（安装器还不支持原样落盘）。
const ALLOW_RAW: bool = true;

pub(crate) fn convert(raw: &[u8], source: &str) -> Result<Conversion> {
    convert_with(raw, source, true)
}

/// 生成编译期快照：省略生成时间，避免每次重建都产生无意义 diff。
#[cfg(test)]
pub(crate) fn convert_snapshot(raw: &[u8], source: &str) -> Result<Conversion> {
    convert_with(raw, source, false)
}

fn convert_with(raw: &[u8], source: &str, include_timestamp: bool) -> Result<Conversion> {
    let json = registry_json(raw)?;
    let sha256 = sha256_hex(&json);
    let packages: Vec<Package> =
        serde_json::from_slice(&json).context("解析 Mason registry.json")?;
    let ids = helix_language_ids();
    let builtin: BTreeMap<String, bool> = registry::curated_specs()
        .into_iter()
        .map(|spec| (spec.name.clone(), spec.is_installable()))
        .collect();

    let mut report = Report::default();
    let mut registry = toml::Table::new();
    for package in packages {
        match convert_package(&package, &ids, &builtin) {
            Ok(recipe) => {
                report.converted += 1;
                report.names.push(package.name.clone());
                registry.insert(package.name.clone(), toml::Value::Table(recipe));
            }
            Err(reason) => report.skip(reason),
        }
    }

    let mut meta = toml::Table::new();
    meta.insert("source".into(), toml::Value::String(source.to_string()));
    if include_timestamp {
        meta.insert(
            "generated-unix".into(),
            toml::Value::Integer(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64,
            ),
        );
    }
    meta.insert("sha256".into(), toml::Value::String(sha256.clone()));
    meta.insert(
        "entries".into(),
        toml::Value::Integer(report.converted as i64),
    );
    meta.insert(
        "skipped".into(),
        toml::Value::Integer(report.skipped as i64),
    );

    let mut server_manager = toml::Table::new();
    server_manager.insert(META_TABLE.into(), toml::Value::Table(meta));
    server_manager.insert("registry".into(), toml::Value::Table(registry));

    let mut root = toml::Table::new();
    root.insert("server-manager".into(), toml::Value::Table(server_manager));
    let body = toml::to_string_pretty(&root).context("序列化 Mason 配方")?;
    let header = format!(
        "# Generated by :server registry update; DO NOT EDIT.\n\
         # Source: {source}\n\
         # Mason registry is Apache-2.0.\n\
         # sha256: {sha256}\n\n"
    );
    Ok(Conversion {
        toml: header + body.as_str(),
        report,
        sha256,
    })
}

fn convert_package(
    package: &Package,
    ids: &BTreeSet<String>,
    builtin: &BTreeMap<String, bool>,
) -> Result<toml::Table, &'static str> {
    if !package.categories.iter().any(|c| c == "LSP") {
        return Err("not-lsp");
    }
    if package.name.is_empty() {
        return Err("empty-name");
    }
    if builtin.get(&package.name).copied() == Some(true) {
        return Err("builtin-installable");
    }
    let source = package.source.as_ref().ok_or("no-source")?;
    let (owner, repo, tag) = parse_github(&source.id).ok_or("not-github")?;
    let (version, tag_template) = version_and_tag(tag).ok_or("bad-version")?;

    let languages = package
        .languages
        .iter()
        .filter_map(|l| map_language(l, ids))
        .collect::<Vec<_>>();
    if languages.is_empty() {
        return Err("language");
    }

    let assets = source.asset.as_ref().map_or_else(Vec::new, |a| {
        // `Assets` 是 enum，没有 Clone；重新解析一次不如直接拿引用。
        match a {
            Assets::One(one) => vec![one],
            Assets::Many(many) => many.iter().collect(),
        }
    });

    let bin_map = package.bin.as_ref();
    // 严格模式：只要某个**已知平台**的资产格式不支持，就整包跳过。
    // 避免生成 zls 这种「只有 Windows zip、Linux 是 tar.xz」的配方：
    // 否则 Linux 用户会看到可装，install 时才发现没有当前平台资产。
    for asset in &assets {
        let targets = known_targets(asset);
        if targets.is_empty() {
            continue;
        }
        let Some(file) = asset.file.as_ref().and_then(FileSpec::main) else {
            return Err("format");
        };
        let Some(kind) = AssetKind::of(file) else {
            return Err("format");
        };
        if kind == AssetKind::Raw && !ALLOW_RAW {
            return Err("format");
        }
    }
    let mut asset_rows = Vec::new();
    let mut first_bin: Option<(String, String)> = None;
    for asset in assets {
        let Some(file) = asset.file.as_ref().and_then(FileSpec::main) else {
            continue;
        };
        let Some(kind) = AssetKind::of(file) else {
            continue;
        };
        if kind == AssetKind::Raw && !ALLOW_RAW {
            continue;
        }
        let file_part = file.split(':').next().unwrap_or(file);
        let file_template = template_file(file_part, &version);
        let Some((bin_name, bin_rel)) = pick_bin(
            &package.name,
            bin_map,
            asset.bin.as_ref().and_then(BinSpec::lsp),
            file_part,
            &version,
        ) else {
            continue;
        };
        let targets = asset
            .target
            .as_ref()
            .map(|t| match t {
                Targets::One(one) => vec![one.clone()],
                Targets::Many(many) => many.clone(),
            })
            .unwrap_or_default();
        for target in targets {
            if !TARGETS.contains(&target.as_str()) {
                continue;
            }
            let url = format!(
                "https://github.com/{owner}/{repo}/releases/download/{tag_template}/{file_template}"
            );
            asset_rows.push((target, url, bin_rel.clone(), bin_name.clone()));
        }
        if first_bin.is_none() {
            first_bin = Some((bin_name, bin_rel));
        }
    }
    if asset_rows.is_empty() {
        return Err("format");
    }
    let Some((bin_name, bin_rel)) = first_bin else {
        return Err("bin");
    };

    let mut recipe = toml::Table::new();
    recipe.insert("kind".into(), toml::Value::String("lsp".into()));
    recipe.insert(
        "languages".into(),
        toml::Value::Array(
            languages
                .into_iter()
                .map(toml::Value::String)
                .collect::<Vec<_>>(),
        ),
    );
    recipe.insert("bin-name".into(), toml::Value::String(bin_name));
    recipe.insert("version".into(), toml::Value::String(version));
    recipe.insert(
        "latest".into(),
        toml::Value::String(format!("github:{owner}/{repo}")),
    );
    recipe.insert("bin".into(), toml::Value::String(bin_rel));
    recipe.insert("strip".into(), toml::Value::Integer(0));
    if let Some(description) = package.description.as_deref().filter(|s| !s.is_empty()) {
        recipe.insert(
            "description".into(),
            toml::Value::String(description.into()),
        );
    }
    if let Some(homepage) = package.homepage.as_deref().filter(|s| !s.is_empty()) {
        recipe.insert("homepage".into(), toml::Value::String(homepage.into()));
    }
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for (target, url, bin, _) in asset_rows {
        if !seen.insert(target.clone()) {
            continue;
        }
        let mut row = toml::Table::new();
        row.insert("target".into(), toml::Value::String(target));
        row.insert("url".into(), toml::Value::String(url));
        row.insert("bin".into(), toml::Value::String(bin));
        rows.push(toml::Value::Table(row));
    }
    recipe.insert("asset".into(), toml::Value::Array(rows));
    Ok(recipe)
}

/// `pkg:github/owner/repo@tag` → (owner, repo, tag)
fn parse_github(id: &str) -> Option<(&str, &str, &str)> {
    let body = id.strip_prefix("pkg:github/")?;
    let (repo_part, tag) = body.rsplit_once('@')?;
    let (owner, repo) = repo_part.split_once('/')?;
    if owner.is_empty() || repo.is_empty() || tag.is_empty() {
        return None;
    }
    Some((owner, repo, tag))
}

/// 从 Mason 的 tag 提取版本，并给出 URL 里的 tag 模板。
fn version_and_tag(tag: &str) -> Option<(String, String)> {
    if let Some(rest) = tag.strip_prefix("lsp-v") {
        return (!rest.is_empty()).then(|| (rest.to_string(), "lsp-v{version}".to_string()));
    }
    if let Some(rest) = tag.strip_prefix("tectonic@") {
        return (!rest.is_empty()).then(|| (rest.to_string(), "tectonic@{version}".to_string()));
    }
    if let Some(rest) = tag.strip_prefix('v') {
        return (!rest.is_empty()).then(|| (rest.to_string(), "v{version}".to_string()));
    }
    (!tag.is_empty()).then(|| (tag.to_string(), "{version}".to_string()))
}

/// 把 `file` 里的 `{{version}}` / Jinja 过滤转成 `{version}`。
fn template_file(file: &str, version: &str) -> String {
    let out = render_text(file, version);
    // 只替换被分隔符包围的版本片段，避免把无关的 `2024` 子串也换掉。
    replace_version_token(&out, version)
}

fn replace_version_token(text: &str, version: &str) -> String {
    if version.len() < 3 || !text.contains(version) {
        return text.to_string();
    }
    let boundary = |c: Option<char>| c.is_none_or(|c| !c.is_ascii_alphanumeric());
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if text[index..].starts_with(version) {
            let prev = text[..index].chars().next_back();
            let next = text[index + version.len()..].chars().next();
            if boundary(prev) && boundary(next) {
                out.push_str("{version}");
                index += version.len();
                continue;
            }
        }
        let ch = text[index..].chars().next().expect("char");
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

/// 把 Jinja 版本表达式求值成**具体字符串**（用于 `asset.bin` 的路径）。
fn render_text(text: &str, version: &str) -> String {
    let mut out = text
        .replace("{{version}}", version)
        .replace("{{ version }}", version);
    while let Some(start) = out.find("{{") {
        let Some(rel_end) = out[start + 2..].find("}}") else {
            break;
        };
        let end = start + 2 + rel_end;
        let inner = out[start + 2..end].trim();
        let value = eval_expr(inner, version);
        out.replace_range(start..end + 2, &value);
    }
    out
}

fn eval_expr(expr: &str, version: &str) -> String {
    if let Some(prefix) = expr
        .split("strip_prefix")
        .nth(1)
        .and_then(|rest| rest.split('"').nth(1))
    {
        return version.strip_prefix(prefix).unwrap_or(version).to_string();
    }
    version.to_string()
}

fn pick_bin(
    package_name: &str,
    bin_map: Option<&BTreeMap<String, String>>,
    asset_bin: Option<&str>,
    file: &str,
    version: &str,
) -> Option<(String, String)> {
    let rel = asset_bin
        .map(|b| b.strip_prefix("exec:").unwrap_or(b))
        .map(|b| template_file(b, version))
        .or_else(|| {
            // 裸二进制：bin 就是文件名（无扩展名或 .exe）
            let base = file.rsplit('/').next().unwrap_or(file);
            (!base.contains('.') || base.ends_with(".exe")).then(|| template_file(file, version))
        });

    let Some(rel) = rel else {
        // 没有 asset.bin：只有单 bin + `{{source.asset.file}}` 时可用。
        let map = bin_map?;
        if map.len() != 1 {
            return None;
        }
        let (key, value) = map.iter().next()?;
        if value.contains("asset.file") {
            if !matches!(AssetKind::of(file), Some(AssetKind::Raw)) {
                return None;
            }
            return Some((key.clone(), template_file(file, version)));
        }
        return None;
    };

    let Some(map) = bin_map else {
        return Some((rel.rsplit('/').next()?.to_string(), rel));
    };
    if map.len() == 1 {
        return Some((map.keys().next()?.clone(), rel));
    }
    let rel_base = rel.rsplit('/').next().unwrap_or(&rel);
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    if let Some(key) = keys.iter().find(|k| k.as_str() == rel_base).copied() {
        return Some((key.clone(), rel));
    }
    if let Some(key) = keys.iter().find(|k| k.as_str() == package_name).copied() {
        return Some((key.clone(), rel));
    }
    if let Some(key) = keys
        .iter()
        .find(|k| k.ends_with("-language-server") || k.ends_with("-lsp") || k.ends_with("-ls"))
    {
        return Some(((*key).clone(), rel));
    }
    None
}

fn map_language(name: &str, ids: &BTreeSet<String>) -> Option<String> {
    let mut normalized = name.trim().to_lowercase();
    normalized = normalized
        .replace("c++", "cpp")
        .replace("c#", "c-sharp")
        .replace("f#", "f-sharp")
        .replace(".net", "c-sharp")
        .replace(' ', "-")
        .replace('/', "-");
    let aliased = match normalized.as_str() {
        "shell" | "sh" => "bash",
        "r-markdown" => "rmarkdown",
        "standard-ml" => "sml",
        "vimscript" => "vim",
        "docker" => "dockerfile",
        "opengl" => "glsl",
        "terraform" | "opentofu" => "hcl",
        "dts" => "devicetree",
        "arduino" => "cpp",
        "plain" | "text" | "any" => return None,
        other => other,
    };
    if ids.contains(aliased) {
        return Some(aliased.to_string());
    }
    let compact = aliased.replace('-', "");
    if ids.contains(&compact) {
        return Some(compact);
    }
    None
}

fn helix_language_ids() -> BTreeSet<String> {
    let config = helix_loader::config::default_lang_config();
    config
        .get("language")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|lang| lang.get("name").and_then(toml::Value::as_str))
        .map(str::to_string)
        .collect()
}

fn registry_json(raw: &[u8]) -> Result<Vec<u8>> {
    if !raw.starts_with(b"PK\x03\x04") {
        return Ok(raw.to_vec());
    }
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(raw)).context("打开 Mason registry zip")?;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        if file.name().ends_with("registry.json") {
            let mut out = Vec::new();
            file.read_to_end(&mut out)?;
            return Ok(out);
        }
    }
    Err(anyhow!("Mason registry zip 里没有 registry.json"))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 下载/读取 registry（zip 或 json），返回 JSON 字节。
pub(crate) fn load_registry(source: Option<&str>) -> Result<(Vec<u8>, String)> {
    let source = source.unwrap_or(DEFAULT_SOURCE);
    let raw = if source.starts_with("http://") || source.starts_with("https://") {
        super::download::fetch_bytes(source, std::time::Duration::from_secs(30))
            .with_context(|| format!("下载 Mason registry: {source}"))?
    } else if let Some(path) = source.strip_prefix("file://") {
        std::fs::read(path).with_context(|| format!("读取 {path}"))?
    } else {
        std::fs::read(source).with_context(|| format!("读取 {source}"))?
    };
    Ok((registry_json(&raw)?, source.to_string()))
}

/// 生成文件路径（`SM_MASON_REGISTRY` 可覆写）。
pub(crate) fn registry_path() -> PathBuf {
    super::recipes::mason_registry_file()
}

/// 原子写；失败保留旧文件。
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, text).with_context(|| format!("写 {}", tmp.display()))?;
    if !path.exists() {
        std::fs::rename(&tmp, path).with_context(|| format!("rename {}", path.display()))?;
        return Ok(());
    }
    // 先备份旧文件；rename 失败时恢复，避免失败把旧缓存弄丢。
    let backup = path.with_extension(format!("bak.{}", std::process::id()));
    std::fs::rename(path, &backup).with_context(|| format!("备份 {}", path.display()))?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&backup);
            Ok(())
        }
        Err(err) => {
            let _ = std::fs::rename(&backup, path);
            Err(err).with_context(|| format!("rename {}", path.display()))
        }
    }
}

/// 读生成文件的 `[server-manager.mason]` 元数据。
pub(crate) fn read_meta(path: &Path) -> Option<toml::Table> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: toml::Value = toml::from_str(&text).ok()?;
    value
        .get("server-manager")?
        .get(META_TABLE)?
        .as_table()
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert_json(json: &str) -> Conversion {
        convert(json.as_bytes(), "test").expect("convert")
    }

    #[test]
    fn converts_github_zip_lsp() {
        let out = convert_json(
            r#"[{
              "name": "demo-ls",
              "description": "demo",
              "homepage": "https://example.com",
              "languages": ["Meson"],
              "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/demo@v1.2.3",
                         "asset": [{"target": "linux_x64", "file": "demo-{{version}}.zip", "bin": "demo"}]},
              "bin": {"demo": "{{source.asset.bin}}"}
            }]"#,
        );
        assert_eq!(out.report.converted, 1);
        assert!(out.toml.contains("[server-manager.registry.demo-ls]"));
        assert!(out.toml.contains("languages = [\"meson\"]"));
        assert!(out.toml.contains("version = \"1.2.3\""));
        assert!(out.toml.contains("v{version}/demo-{version}.zip"));
        assert!(out.toml.contains("strip = 0"));
        toml::from_str::<toml::Value>(&out.toml).expect("valid toml");
    }

    #[test]
    fn version_substitution_stays_on_token_boundary() {
        assert_eq!(
            template_file("tool-2024-linux", "2024"),
            "tool-{version}-linux"
        );
        assert_eq!(template_file("tool-x2024", "2024"), "tool-x2024");
    }

    #[test]
    fn snapshot_omits_generated_timestamp() {
        let out = convert_snapshot(
            br#"[{"name":"demo","languages":["Meson"],"categories":["LSP"],
                 "source":{"id":"pkg:github/a/b@v1.0.0",
                   "asset":[{"target":"linux_x64","file":"d.zip","bin":"d"}]},
                 "bin":{"d":"{{source.asset.bin}}"}}]"#,
            "snapshot",
        )
        .unwrap();
        assert!(!out.toml.contains("generated-unix"));
    }

    #[test]
    fn expands_target_arrays() {
        let out = convert_json(
            r#"[{
              "name": "demo-ls", "languages": ["Zig"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/demo@v1.0.0",
                "asset": [{"target": ["linux_x64", "darwin_arm64"], "file": "demo.zip", "bin": "demo"}]},
              "bin": {"demo": "{{source.asset.bin}}"}
            }]"#,
        );
        assert!(out.toml.contains("target = \"linux_x64\""));
        assert!(out.toml.contains("target = \"darwin_arm64\""));
    }

    #[test]
    fn skips_unsupported_format_and_unknown_source() {
        let out = convert_json(
            r#"[{
              "name": "bz2-ls", "languages": ["Zig"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/bz2@v1.0.0",
                "asset": [{"target": "linux_x64", "file": "bz2.tar.bz2", "bin": "bz2"}]},
              "bin": {"bz2": "{{source.asset.bin}}"}
            },{
              "name": "npm-ls", "languages": ["Rust"], "categories": ["LSP"],
              "source": {"id": "pkg:npm/npm-ls@1.0.0"}
            }]"#,
        );
        assert_eq!(out.report.converted, 0);
        assert_eq!(out.report.reasons.get("format"), Some(&1));
        assert_eq!(out.report.reasons.get("not-github"), Some(&1));
    }

    #[test]
    fn converts_xz_and_raw_assets() {
        let out = convert_json(
            r#"[{
              "name": "xz-ls", "languages": ["Zig"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/xz@v1.0.0",
                "asset": [{"target": "linux_x64", "file": "xz.tar.xz", "bin": "xz"}]},
              "bin": {"xz": "{{source.asset.bin}}"}
            },{
              "name": "raw-ls", "languages": ["Lua"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/raw@v2.0.0",
                "asset": [{"target": "linux_x64", "file": "raw-linux-x64"}]},
              "bin": {"raw-ls": "{{source.asset.file}}"}
            }]"#,
        );
        assert_eq!(out.report.converted, 2, "{}", out.toml);
        assert!(out.toml.contains("xz.tar.xz"));
        assert!(out.toml.contains("bin = \"raw-linux-x64\""));
    }

    #[test]
    fn maps_languages() {
        let out = convert_json(
            r#"[{
              "name": "cpp-ls", "languages": ["C++"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/cpp@v1.0.0",
                "asset": [{"target": "linux_x64", "file": "cpp.zip", "bin": "cpp-ls"}]},
              "bin": {"cpp-ls": "{{source.asset.bin}}"}
            }]"#,
        );
        assert!(out.toml.contains("languages = [\"cpp\"]"), "{}", out.toml);
    }

    #[test]
    fn skips_builtin_installable_but_fills_placeholder() {
        let out = convert_json(
            r#"[{
              "name": "rust-analyzer", "languages": ["Rust"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/ra@v1.0.0",
                "asset": [{"target": "linux_x64", "file": "ra.zip", "bin": "ra"}]},
              "bin": {"ra": "{{source.asset.bin}}"}
            },{
              "name": "clangd", "languages": ["C"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/clangd@v1.0.0",
                "asset": [{"target": "linux_x64", "file": "clangd.zip", "bin": "clangd"}]},
              "bin": {"clangd": "{{source.asset.bin}}"}
            }]"#,
        );
        assert!(!out.toml.contains("registry.rust-analyzer"));
        assert!(out.toml.contains("registry.clangd"));
        assert_eq!(out.report.reasons.get("builtin-installable"), Some(&1));
    }

    #[test]
    fn handles_libexec_and_exec_prefix() {
        let out = convert_json(
            r#"[{
              "name": "lua-ls", "languages": ["Lua"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/lua@v3.0.0",
                "asset": [{"target": "linux_x64", "file": "lua.tar.gz:libexec/", "bin": "exec:libexec/bin/lua"}]},
              "bin": {"lua-ls": "{{source.asset.bin}}"}
            }]"#,
        );
        assert!(out.toml.contains("bin = \"libexec/bin/lua\""));
        assert!(out.toml.contains(
            "url = \"https://github.com/acme/lua/releases/download/v{version}/lua.tar.gz\""
        ));
    }

    #[test]
    #[ignore = "需要 MASON_REGISTRY 指向真实 registry.json"]
    fn real_registry_smoke() {
        let path = std::env::var("MASON_REGISTRY").expect("MASON_REGISTRY");
        let raw = std::fs::read(path).expect("read registry");
        let out = convert(&raw, "real").expect("convert");
        eprintln!(
            "converted {} skipped {} reasons {:?}",
            out.report.converted, out.report.skipped, out.report.reasons
        );
        assert!(out.report.converted > 0);
        assert!(out.report.names.iter().any(|n| n == "mesonlsp"));
        assert!(out.report.names.iter().any(|n| n == "zls"));
        toml::from_str::<toml::Value>(&out.toml).expect("valid toml");
    }

    #[test]
    #[ignore = "维护者生成 runtime/server-manager-mason.toml 快照"]
    fn write_snapshot() {
        let source = std::env::var("MASON_REGISTRY").expect("MASON_REGISTRY");
        let out = std::env::var("MASON_SNAPSHOT_OUT").expect("MASON_SNAPSHOT_OUT");
        let raw = std::fs::read(source).expect("read registry");
        let conversion = convert_snapshot(&raw, "mason-registry snapshot").expect("convert");
        std::fs::write(out, conversion.toml).expect("write snapshot");
    }

    #[test]
    fn picks_primary_bin_for_multi_bin() {
        let out = convert_json(
            r#"[{
              "name": "multi", "languages": ["Lua"], "categories": ["LSP"],
              "source": {"id": "pkg:github/acme/multi@v1.0.0",
                "asset": [{"target": "linux_x64", "file": "multi.zip", "bin": "multi-language-server"}]},
              "bin": {"multi": "{{source.asset.bin}}", "multi-language-server": "{{source.asset.bin}}"}
            }]"#,
        );
        assert!(
            out.toml.contains("bin-name = \"multi-language-server\""),
            "{}",
            out.toml
        );
    }
}
