//! 清单与配方：一份用户配方 + 内置数据文件；解析与设置读取，无全局缓存。
//!
//! 配方形状沿用 `[server-manager]` 段与 `[server-manager.registry.<name>]`；
//! 来源优先级只有：用户 recipes > 内置数据文件。legacy `config.toml` 段只记一条警告。

use anyhow::{anyhow, Context as _, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Lsp,
    Dap,
    Linter,
    Formatter,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Lsp => "lsp",
            Kind::Dap => "dap",
            Kind::Linter => "linter",
            Kind::Formatter => "formatter",
        }
    }
}

/// 逐平台资产条目（Mason `asset[]` 形状）；非空时优先于单模板 `url_template`。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveAsset {
    pub target: String,
    pub url: String,
    #[serde(default)]
    pub bin_rel: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Install {
    Archive {
        url_template: String,
        #[serde(default)]
        assets: Vec<ArchiveAsset>,
        /// 空串 = 未校验（安装需显式允许，见 [`ToolSpec::is_unverified`]）。
        sha256: String,
        strip: usize,
        bin_rel: String,
    },
    /// 包管理器类：`cmd` + 参数数组（不经 shell）。
    Tool { cmd: String, args: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub kind: Kind,
    pub languages: Vec<String>,
    pub bin_name: String,
    pub description: String,
    pub homepage: Option<String>,
    pub install_hint: Option<String>,
    pub install: Install,
    pub version: Option<String>,
    pub latest_source: Option<String>,
    pub dap_cmd: Option<Vec<String>>,
    pub requires: Vec<String>,
    /// 既有 linter 的 shell 串字段，集中标注为 shell（:lint 使用）。
    pub lint_cmd: Option<String>,
    pub format_args: Vec<String>,
}

impl ToolSpec {
    /// 有可用安装源（占位配方返回 false）。
    pub fn is_installable(&self) -> bool {
        match &self.install {
            Install::Archive {
                url_template,
                assets,
                ..
            } => !url_template.is_empty() || !assets.is_empty(),
            Install::Tool { cmd, .. } => !cmd.is_empty(),
        }
    }

    /// 有下载源但没给 sha256 ⇒ 未校验配方，默认不可安装。
    pub fn is_unverified(&self) -> bool {
        matches!(
            &self.install,
            Install::Archive { sha256, .. } if self.is_installable() && sha256.trim().is_empty()
        )
    }

    /// 安装是否必须提供版本（URL 模板或 Tool 参数含 `{version}` 且配方未钉版本）。
    pub fn needs_version(&self) -> bool {
        match &self.install {
            Install::Archive {
                url_template,
                assets,
                ..
            } => {
                (url_template.contains("{version}")
                    || assets.iter().any(|a| a.url.contains("{version}")))
                    && self.version.is_none()
            }
            Install::Tool { args, .. } => {
                args.iter().any(|a| a.contains("{version}")) && self.version.is_none()
            }
        }
    }

    /// 供展示的下载源（archive 非空 URL 或逐平台资产的第一条）。
    pub fn source_display(&self) -> Option<String> {
        match &self.install {
            Install::Archive {
                url_template,
                assets,
                ..
            } => {
                if !url_template.is_empty() {
                    Some(url_template.clone())
                } else {
                    assets.first().map(|a| a.url.clone())
                }
            }
            Install::Tool { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefer {
    pub formatter: Option<String>,
    pub dap: Option<String>,
    /// `None` = 不限制（跑全部已装）；`Some([])` = 默认不跑。
    pub linters: Option<Vec<String>>,
}

pub type PreferMap = std::collections::BTreeMap<String, Prefer>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub mirror: Option<String>,
    pub attach_local: bool,
    pub allow_unverified: bool,
    pub prefer: PreferMap,
}

#[derive(Debug, Clone, Default)]
pub struct Manifest {
    pub specs: Vec<ToolSpec>,
    pub settings: Settings,
    pub warnings: Vec<String>,
}

impl Manifest {
    /// 从三个文本来源构造：内置数据文件 + 可选用户 recipes + 可选 legacy config.toml。
    /// legacy 的 `[server-manager]` 段不再生效，存在时只产生一条警告。
    pub fn load(
        builtin_text: &str,
        user_text: Option<&str>,
        legacy_config_text: Option<&str>,
    ) -> Result<Self> {
        let mut warnings = Vec::new();
        let builtin_table = server_manager_table(builtin_text)
            .ok_or_else(|| anyhow!("内置配方文件缺 [server-manager] 段"))?;
        let mut specs = parse_builtin_specs(&builtin_table)?;
        let mut settings = parse_settings(&builtin_table);

        if let Some(text) = user_text {
            if let Some(table) = server_manager_table(text) {
                apply_settings(&mut settings, &table);
                let user_specs = parse_registry_section(&table)?;
                let names: std::collections::HashSet<&str> =
                    user_specs.iter().map(|s| s.name.as_str()).collect();
                specs.retain(|s| !names.contains(s.name.as_str()));
                specs.extend(user_specs);
            }
        }

        if let Some(text) = legacy_config_text {
            if server_manager_table(text).is_some() {
                warnings.push(
                    "config.toml 里的 [server-manager] 段已不再读取；请把设置与配方移到 server-manager-recipes.toml"
                        .to_string(),
                );
            }
        }

        Ok(Self {
            specs,
            settings,
            warnings,
        })
    }

    pub fn get(&self, name: &str) -> Option<&ToolSpec> {
        self.specs.iter().find(|s| s.name == name)
    }
}

/// 项目清单 `.helix/servers.toml`：只允许引用已有配方名与版本钉，不定义下载源或命令。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectDesired {
    /// 服务器名 → 钉住版本（`None` = 配方版本）。
    pub servers: std::collections::BTreeMap<String, Option<String>>,
}

/// 解析项目清单。未知名、未知字段、任何 URL/命令形态都拒绝。
pub fn parse_project_manifest(text: &str, manifest: &Manifest) -> Result<ProjectDesired> {
    use toml::Value;
    let v: toml::Value = toml::from_str(text).context("解析项目清单")?;
    let table = v.as_table().ok_or_else(|| anyhow!("项目清单顶层需是表"))?;
    for key in table.keys() {
        if key != "server" && key != "version" {
            return Err(anyhow!(
                "项目清单不允许字段 '{key}'；只支持 server 数组与 [version] 表"
            ));
        }
    }
    let servers_arr = match table.get("server") {
        Some(Value::Array(a)) => a,
        Some(_) => return Err(anyhow!("项目清单 'server' 需是字符串数组")),
        None => return Err(anyhow!("项目清单缺 'server' 数组")),
    };
    let mut desired = ProjectDesired::default();
    for item in servers_arr {
        let name = item
            .as_str()
            .ok_or_else(|| anyhow!("项目清单 'server' 只能含字符串"))?;
        if manifest.get(name).is_none() {
            return Err(anyhow!("项目清单引用了未知配方 '{name}'"));
        }
        desired.servers.entry(name.to_string()).or_insert(None);
    }
    if let Some(version) = table.get("version") {
        let tbl = version
            .as_table()
            .ok_or_else(|| anyhow!("项目清单 [version] 需是表"))?;
        for (name, val) in tbl {
            let ver = val
                .as_str()
                .ok_or_else(|| anyhow!("项目清单 [version].{name} 需是字符串"))?;
            if !desired.servers.contains_key(name) {
                return Err(anyhow!(
                    "项目清单 [version] 引用了未列在 server 里的 '{name}'"
                ));
            }
            desired.servers.insert(name.clone(), Some(ver.to_string()));
        }
    }
    Ok(desired)
}

fn server_manager_table(text: &str) -> Option<toml::Table> {
    let v: toml::Value = toml::from_str(text).ok()?;
    v.get("server-manager")
        .and_then(toml::Value::as_table)
        .cloned()
}

fn parse_registry_section(table: &toml::Table) -> Result<Vec<ToolSpec>> {
    let reg = table.get("registry").and_then(toml::Value::as_table);
    let Some(reg) = reg else {
        return Ok(Vec::new());
    };
    let mut by_name = std::collections::BTreeMap::new();
    for (name, value) in reg {
        let tbl = value
            .as_table()
            .ok_or_else(|| anyhow!("[server-manager.registry.{name}] 需是表"))?;
        by_name.insert(name.clone(), parse_tool_spec(name, tbl)?);
    }
    Ok(by_name.into_values().collect())
}

fn parse_builtin_specs(table: &toml::Table) -> Result<Vec<ToolSpec>> {
    use toml::Value;
    let reg = table
        .get("registry")
        .and_then(Value::as_table)
        .ok_or_else(|| anyhow!("内置配方文件缺 [server-manager.registry.*]"))?;
    let mut out: Vec<(i64, String, ToolSpec)> = Vec::new();
    for (name, tv) in reg {
        let tbl = tv
            .as_table()
            .ok_or_else(|| anyhow!("内置配方 '{name}' 需是表"))?;
        let order = tbl
            .get("order")
            .and_then(Value::as_integer)
            .unwrap_or(i64::MAX);
        out.push((order, name.clone(), parse_tool_spec(name, tbl)?));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(out.into_iter().map(|(_, _, s)| s).collect())
}

fn parse_settings(table: &toml::Table) -> Settings {
    let mut settings = Settings::default();
    apply_settings(&mut settings, table);
    settings
}

fn apply_settings(settings: &mut Settings, table: &toml::Table) {
    use toml::Value;
    if let Some(v) = table.get("mirror").and_then(Value::as_str) {
        settings.mirror = if v.is_empty() {
            None
        } else {
            Some(v.to_string())
        };
    }
    if let Some(v) = table.get("attach-local").and_then(Value::as_bool) {
        settings.attach_local = v;
    }
    if let Some(v) = table.get("allow-unverified").and_then(Value::as_bool) {
        settings.allow_unverified = v;
    }
    if let Some(prefer) = table.get("prefer").and_then(Value::as_table) {
        for (lang, value) in prefer {
            let Some(obj) = value.as_table() else {
                continue;
            };
            let entry = settings.prefer.entry(lang.clone()).or_default();
            if let Some(f) = obj.get("formatter").and_then(Value::as_str) {
                entry.formatter = Some(f.to_string());
            }
            if let Some(d) = obj.get("dap").and_then(Value::as_str) {
                entry.dap = Some(d.to_string());
            }
            if let Some(arr) = obj.get("linters").and_then(Value::as_array) {
                entry.linters = Some(
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect(),
                );
            }
        }
    }
}

fn parse_assets(tbl: &toml::map::Map<String, toml::Value>) -> Result<Vec<ArchiveAsset>> {
    let Some(arr) = tbl.get("asset").and_then(toml::Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for a in arr {
        let target = a
            .get("target")
            .and_then(toml::Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = a
            .get("url")
            .and_then(toml::Value::as_str)
            .unwrap_or("")
            .to_string();
        if target.is_empty() || url.is_empty() {
            return Err(anyhow!("registry asset 条目需要 target 与 url"));
        }
        out.push(ArchiveAsset {
            target,
            url,
            bin_rel: a
                .get("bin")
                .and_then(toml::Value::as_str)
                .unwrap_or("")
                .to_string(),
        });
    }
    Ok(out)
}

fn version_gate_ok(
    url: &Option<String>,
    assets: &[ArchiveAsset],
    version: Option<&str>,
    needs_version: bool,
) -> bool {
    if version.is_some() || needs_version {
        return true;
    }
    let single = url.as_deref().unwrap_or("");
    !single.contains("{version}") && !assets.iter().any(|a| a.url.contains("{version}"))
}

fn valid_path_component(value: &str) -> bool {
    !value.is_empty() && value != "." && value != ".." && !value.contains(['/', '\\', '\0', ':'])
}

fn valid_relative_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.contains(['\\', '\0', ':'])
        && value.split('/').all(valid_path_component)
}

/// 解析 `[server-manager.registry.<name>]` 配方表。
pub fn parse_tool_spec(name: &str, tbl: &toml::Table) -> Result<ToolSpec> {
    use toml::Value;
    if !valid_path_component(name) {
        return Err(anyhow!(
            "registry '{name}': 非法 name（不能含路径分隔符/..）"
        ));
    }
    let kind = match tbl.get("kind").and_then(Value::as_str) {
        None | Some("lsp") => Kind::Lsp,
        Some("dap") => Kind::Dap,
        Some("linter") => Kind::Linter,
        Some("formatter") => Kind::Formatter,
        Some(k) => {
            return Err(anyhow!(
                "registry '{name}': 未知 kind '{k}'（lsp|dap|linter|formatter）"
            ))
        }
    };
    let need = |k: &str| -> Result<String> {
        tbl.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| anyhow!("registry '{name}': 缺必填 '{k}'"))
    };
    let mut url = tbl.get("url").and_then(Value::as_str).map(str::to_string);
    let assets = parse_assets(tbl)?;
    if url.is_none() && !assets.is_empty() {
        url = Some(String::new());
    }
    let cmd = tbl
        .get("cmd")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    let cmd_placeholder = cmd.is_none() && tbl.contains_key("cmd");
    let needs_version_flag = tbl
        .get("needs-version")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let version = tbl
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string);
    let bin_name = tbl
        .get("bin-name")
        .and_then(Value::as_str)
        .unwrap_or(name)
        .to_string();
    if !valid_path_component(&bin_name) {
        return Err(anyhow!(
            "registry '{name}': bin-name '{bin_name}' 非法（不能含路径分隔符/..）"
        ));
    }
    let latest_source = tbl
        .get("latest")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    let requires: Vec<String> = match tbl.get("requires") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    let dap_cmd: Option<Vec<String>> = match tbl.get("dap-cmd") {
        Some(Value::Array(a)) => Some(
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
        )
        .filter(|v: &Vec<String>| !v.is_empty()),
        _ => None,
    };
    let lint_cmd = tbl
        .get("lint-cmd")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    let format_args: Vec<String> = match tbl.get("format-args") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    let has_url = url.as_deref().is_some_and(|u| !u.is_empty());
    let has_source = has_url || !assets.is_empty();
    if !version_gate_ok(&url, &assets, version.as_deref(), needs_version_flag) {
        return Err(anyhow!(
            "registry '{name}': url 含 {{version}} 占位则必填 version（或设 needs-version = true）"
        ));
    }
    let parse_tool_args = || -> Result<Vec<String>> {
        match tbl.get("args") {
            None => Ok(Vec::new()),
            Some(Value::Array(a)) => Ok(a
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()),
            Some(_) => Err(anyhow!(
                "registry '{name}': args 必须是字符串数组（不接受 shell 字符串）"
            )),
        }
    };
    let install = match (cmd, has_source) {
        (Some(_), true) => return Err(anyhow!("registry '{name}': url 与 cmd 只能二选一")),
        (Some(cmd), false) => Install::Tool {
            cmd,
            args: parse_tool_args()?,
        },
        (None, true) => {
            let url = url.unwrap_or_default();
            let sha256 = tbl
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let strip = tbl
                .get("strip")
                .and_then(Value::as_integer)
                .unwrap_or(1)
                .max(0) as usize;
            let bin_rel = need("bin")?;
            if !valid_relative_path(&bin_rel) {
                return Err(anyhow!(
                    "registry '{name}': bin '{bin_rel}' 非法（必须是根内相对路径）"
                ));
            }
            Install::Archive {
                url_template: url,
                assets,
                sha256,
                strip,
                bin_rel,
            }
        }
        (None, false) => {
            if url.as_deref() == Some("") {
                Install::Archive {
                    url_template: String::new(),
                    assets,
                    sha256: String::new(),
                    strip: 1,
                    bin_rel: bin_name.clone(),
                }
            } else if cmd_placeholder {
                Install::Tool {
                    cmd: String::new(),
                    args: parse_tool_args()?,
                }
            } else {
                return Err(anyhow!(
                    "registry '{name}': 缺安装方式（url、cmd 或 url = \"\" 占位）"
                ));
            }
        }
    };
    let languages: Vec<String> = match tbl.get("languages") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    let description = tbl
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let homepage = tbl
        .get("homepage")
        .and_then(Value::as_str)
        .map(str::to_string);
    let install_hint = tbl
        .get("install-hint")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    Ok(ToolSpec {
        name: name.to_string(),
        kind,
        languages,
        bin_name,
        description,
        homepage,
        install_hint,
        install,
        version,
        latest_source,
        dap_cmd,
        requires,
        lint_cmd,
        format_args,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUILTIN: &str = r#"
        [server-manager.registry.lazy]
        url = ""
        bin = "lazy"
        languages = ["rust"]

        [server-manager.registry.ra]
        url = "https://example/{version}/{triple}.gz"
        version = "1.0.0"
        sha256 = "abc"
        bin = "rust-analyzer"
        bin-name = "rust-analyzer"
        languages = ["rust"]

        [server-manager.registry.tool]
        cmd = "npm"
        args = ["install", "x"]
        bin-name = "x"
        languages = ["js"]
    "#;

    #[test]
    fn loads_builtin_and_marks_unverified() {
        let m = Manifest::load(BUILTIN, None, None).unwrap();
        assert_eq!(m.specs.len(), 3);
        let ra = m.get("ra").unwrap();
        assert!(ra.is_installable());
        assert!(!ra.is_unverified());
        let lazy = m.get("lazy").unwrap();
        assert!(!lazy.is_installable());
        assert!(!lazy.is_unverified());
    }

    #[test]
    fn user_recipes_override_builtin_specs() {
        let user = r#"
            [server-manager]
            mirror = "https://mirror/"
            attach-local = true
            allow-unverified = true

            [server-manager.prefer.python]
            formatter = "ruff"

            [server-manager.registry.ra]
            url = "https://other/{version}/ra.gz"
            version = "2.0.0"
            sha256 = "def"
            bin = "rust-analyzer"
            bin-name = "rust-analyzer"
            languages = ["rust"]
        "#;
        let m = Manifest::load(BUILTIN, Some(user), None).unwrap();
        assert_eq!(m.specs.len(), 3);
        let ra = m.get("ra").unwrap();
        assert_eq!(ra.version.as_deref(), Some("2.0.0"));
        assert_eq!(m.settings.mirror.as_deref(), Some("https://mirror/"));
        assert!(m.settings.attach_local);
        assert!(m.settings.allow_unverified);
        assert_eq!(
            m.settings
                .prefer
                .get("python")
                .and_then(|p| p.formatter.as_deref()),
            Some("ruff")
        );
    }

    #[test]
    fn unverified_recipe_is_flagged() {
        let user = r#"
            [server-manager.registry.uns]
            url = "https://example/{version}/x.gz"
            version = "1.0.0"
            bin = "x"
            bin-name = "x"
        "#;
        let m = Manifest::load(BUILTIN, Some(user), None).unwrap();
        assert!(m.get("uns").unwrap().is_unverified());
    }

    #[test]
    fn legacy_config_section_is_ignored_with_warning() {
        let legacy = r#"
            [server-manager]
            mirror = "https://legacy/"
            [server-manager.registry.old]
            url = "https://old/{version}/x"
            version = "1"
            sha256 = "x"
            bin = "old"
        "#;
        let m = Manifest::load(BUILTIN, None, Some(legacy)).unwrap();
        assert_eq!(m.warnings.len(), 1);
        assert!(m.get("old").is_none());
        assert!(m.settings.mirror.is_none());
    }

    #[test]
    fn tool_args_must_be_array() {
        let user = r#"
            [server-manager.registry.bad]
            cmd = "npm"
            args = "install x"
            bin-name = "x"
        "#;
        let err = Manifest::load(BUILTIN, Some(user), None).unwrap_err();
        assert!(format!("{err:#}").contains("字符串数组"), "{err:#}");
    }

    #[test]
    fn project_manifest_allows_only_known_names_and_versions() {
        let manifest = Manifest::load(BUILTIN, None, None).unwrap();
        let ok =
            parse_project_manifest("server = [\"ra\"]\n[version]\nra = \"1.0.0\"\n", &manifest)
                .unwrap();
        assert_eq!(ok.servers.get("ra"), Some(&Some("1.0.0".to_string())));
        assert!(parse_project_manifest("server = [\"ghost\"]\n", &manifest).is_err());
        assert!(
            parse_project_manifest("server = [\"ra\"]\nurl = \"https://evil/x\"\n", &manifest)
                .is_err()
        );
        assert!(parse_project_manifest("[version]\nra = \"1\"\n", &manifest).is_err());
        assert!(
            parse_project_manifest("server = [\"ra\"]\n[version]\nblack = \"1\"\n", &manifest)
                .is_err()
        );
    }

    #[test]
    fn version_gate_rejects_missing_version() {
        let user = r#"
            [server-manager.registry.dyn]
            url = "https://example/{version}/x.gz"
            bin = "x"
        "#;
        let err = Manifest::load(BUILTIN, Some(user), None).unwrap_err();
        assert!(format!("{err:#}").contains("version"), "{err:#}");
    }
}
