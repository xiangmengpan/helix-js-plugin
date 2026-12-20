//! server-manager 的配方读取、忽略名单与版本判断。
//!
//! 方案 B 起这里**不再生成 `languages.toml`**；语言挂接在 `attach.rs` 里
//! 以纯内存方式叠加到 `Configuration`。本模块只保留数据面：
//! config/recipes 读取、`ignored.txt`、`needs-version`/`is-upgradable`。

use std::path::{Path, PathBuf};

use super::download::set_mirror;
use super::install::managed_root;
use super::registry;
use anyhow::{anyhow, Result};

fn server_manager_table_from_text(text: &str) -> Option<toml::Table> {
    let v: toml::Value = toml::from_str(text).ok()?;
    v.get("server-manager")
        .and_then(toml::Value::as_table)
        .cloned()
}

fn server_config_path() -> Option<PathBuf> {
    std::env::var("SM_SERVER_CONFIG")
        .ok()
        .map(PathBuf::from)
        .or_else(helix_loader::config_file_opt)
}

fn server_recipes_path() -> PathBuf {
    std::env::var("SM_SERVER_RECIPES")
        .ok()
        .map(PathBuf::from)
        .unwrap_or_else(|| helix_loader::config_dir().join("server-manager-recipes.toml"))
}

/// 独立配方文件(与代码解耦的数据;config_dir/server-manager-recipes.toml,
/// 测试/演示可经 SM_SERVER_RECIPES 覆写)。结构同 config.toml 的
/// `[server-manager.registry.<name>]`(文件顶层即 [server-manager])。
pub fn recipes_file_table() -> Option<toml::Table> {
    let text = std::fs::read_to_string(server_recipes_path()).ok()?;
    server_manager_table_from_text(&text)
}

/// 解析一个 registry 表(表名 → 配方表)为 (name, Spec) 列表
pub(crate) fn parse_registry_table(reg: &toml::Table) -> Result<Vec<(String, registry::Spec)>> {
    let mut out = Vec::new();
    for (name, v) in reg {
        let tbl = v
            .as_table()
            .ok_or_else(|| anyhow!("[server-manager.registry.{name}] 需是表"))?;
        out.push((name.clone(), registry::parse_ext_recipe(name, tbl)?));
    }
    Ok(out)
}

/// 单语言的工具偏好（formatter/DAP 单槽，linters 多槽）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Prefer {
    pub formatter: Option<String>,
    pub dap: Option<String>,
    /// `None` = 不限制（跑全部已装）；`Some([])` = 默认不跑。
    pub linters: Option<Vec<String>>,
}

pub(crate) type PreferMap = std::collections::BTreeMap<String, Prefer>;

/// server-manager 的运行时设置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Settings {
    pub mirror: Option<String>,
    pub attach_local: bool,
    pub prefer: PreferMap,
}

fn parse_prefer(table: Option<&toml::Table>) -> PreferMap {
    let Some(tbl) = table
        .and_then(|t| t.get("prefer"))
        .and_then(toml::Value::as_table)
    else {
        return PreferMap::new();
    };
    let mut out = PreferMap::new();
    for (lang, value) in tbl {
        let Some(obj) = value.as_table() else {
            continue;
        };
        let formatter = obj
            .get("formatter")
            .and_then(toml::Value::as_str)
            .map(str::to_string);
        let dap = obj
            .get("dap")
            .and_then(toml::Value::as_str)
            .map(str::to_string);
        let linters = obj.get("linters").and_then(toml::Value::as_array).map(|a| {
            a.iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
        out.insert(
            lang.clone(),
            Prefer {
                formatter,
                dap,
                linters,
            },
        );
    }
    out
}

/// Mason registry 生成的只读层（data dir；`SM_MASON_REGISTRY` 覆写）。
pub(crate) fn mason_registry_file() -> PathBuf {
    if let Ok(path) = std::env::var("SM_MASON_REGISTRY") {
        return PathBuf::from(path);
    }
    helix_loader::data_dir().join("server-manager-mason.toml")
}

fn merge_server_manager_table(base: &mut Option<toml::Table>, over: Option<&toml::Table>) {
    let Some(over) = over else {
        return;
    };
    let table = base.get_or_insert_with(toml::Table::new);
    for key in ["mirror", "attach-local"] {
        if let Some(value) = over.get(key) {
            table.insert(key.to_string(), value.clone());
        }
    }
    // prefer 按语言合并，避免后出现的文件把前面已写的语言整表覆盖掉。
    if let Some(prefer) = over.get("prefer").and_then(toml::Value::as_table) {
        let mut merged = table
            .get("prefer")
            .and_then(toml::Value::as_table)
            .cloned()
            .unwrap_or_default();
        for (lang, value) in prefer {
            merged.insert(lang.clone(), value.clone());
        }
        table.insert("prefer".to_string(), toml::Value::Table(merged));
    }
    if let Some(registry) = over.get("registry").and_then(toml::Value::as_table) {
        let mut merged = table
            .get("registry")
            .and_then(toml::Value::as_table)
            .cloned()
            .unwrap_or_default();
        for (name, value) in registry {
            merged.insert(name.clone(), value.clone());
        }
        table.insert("registry".to_string(), toml::Value::Table(merged));
    }
}

/// 合并顺序：Mason 生成 < config.toml（legacy）< 用户 recipes。
///
/// - `mirror` / `attach-local`：recipes 优先；
/// - `registry.*`：后源同名覆盖；
/// - 全都没有 ⇒ `None`（内置配方仍然可用）。
///
/// 合并结果按“输入路径 + 文件内容”缓存：启动时 `desired()`/`settings()`/
/// `apply_merged_server_config()` 会多次读取同一份配方，重复解析 TOML 是启动瓶颈。
/// 文件内容变化（或 `SM_*` 路径变化）时缓存键变化并重新解析。
pub(crate) fn merged_server_manager_table() -> Option<toml::Table> {
    use std::hash::{Hash, Hasher};
    use std::sync::{Mutex, OnceLock};

    let mason_path = mason_registry_file();
    let config_path = server_config_path();
    let recipes_path = server_recipes_path();
    let mason_text = std::fs::read_to_string(&mason_path).ok();
    let config_text = config_path
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok());
    let recipes_text = std::fs::read_to_string(&recipes_path).ok();

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    mason_path.hash(&mut hasher);
    mason_text.hash(&mut hasher);
    config_path.hash(&mut hasher);
    config_text.hash(&mut hasher);
    recipes_path.hash(&mut hasher);
    recipes_text.hash(&mut hasher);
    let key = hasher.finish();

    static CACHE: OnceLock<Mutex<Option<(u64, Option<toml::Table>)>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some((cached_key, table)) = cache.as_ref() {
        if *cached_key == key {
            return table.clone();
        }
    }

    let mut out = mason_text
        .as_deref()
        .and_then(server_manager_table_from_text);
    merge_server_manager_table(
        &mut out,
        config_text
            .as_deref()
            .and_then(server_manager_table_from_text)
            .as_ref(),
    );
    merge_server_manager_table(
        &mut out,
        recipes_text
            .as_deref()
            .and_then(server_manager_table_from_text)
            .as_ref(),
    );
    *cache = Some((key, out.clone()));
    out
}

/// 生产路径：用合并后的表刷新 registry（mirror + 扩展配方）。
pub(crate) fn apply_merged_server_config() -> Result<()> {
    apply_server_config(merged_server_manager_table().as_ref())
}

pub(crate) fn settings() -> Settings {
    let table = merged_server_manager_table();
    Settings {
        mirror: table
            .as_ref()
            .and_then(|table| table.get("mirror"))
            .and_then(toml::Value::as_str)
            .map(str::to_string),
        attach_local: table
            .as_ref()
            .and_then(|table| table.get("attach-local"))
            .and_then(toml::Value::as_bool)
            .unwrap_or(false),
        prefer: parse_prefer(table.as_ref()),
    }
}

/// 从 [server-manager] 段读入 mirror + 扩展配方(registry.`<name>`)；随后合并
/// 独立配方文件(server-manager-recipes.toml,后者同名覆盖)。dir 覆写 v1 未支持。
///
/// 生产路径请用 `apply_merged_server_config()`；本函数保留给测试注入单表。
pub fn apply_server_config(cfg: Option<&toml::Table>) -> Result<()> {
    set_mirror("");
    let mut by_name: std::collections::BTreeMap<String, registry::Spec> =
        std::collections::BTreeMap::new();
    if let Some(cfg) = cfg {
        if let Some(m) = cfg.get("mirror").and_then(toml::Value::as_str) {
            set_mirror(m);
        }
        if cfg.get("dir").is_some() {
            // v1 忽略 dir 覆写(默认受管目录;环境 SM_MANAGED_DIR 可测)
        }
        if let Some(reg) = cfg.get("registry").and_then(toml::Value::as_table) {
            for (name, spec) in parse_registry_table(reg)? {
                by_name.insert(name, spec);
            }
        }
    }
    if let Some(rec) = recipes_file_table() {
        if let Some(reg) = rec.get("registry").and_then(toml::Value::as_table) {
            for (name, spec) in parse_registry_table(reg)? {
                by_name.insert(name, spec); // 配方文件同名覆盖 config
            }
        }
    }
    registry::set_ext(by_name.into_values().collect());
    Ok(())
}

/// 旧版生成文件的路径（`managed/languages.toml`）。
///
/// 方案 B 不再读取/写入；启动时由 `attach::migrate_legacy_generated_file`
/// 改名备份。保留此函数供 `:server status`/`doctor` 展示迁移位置。
#[allow(dead_code)]
pub fn lang_config_file() -> PathBuf {
    helix_loader::managed_lang_config_file()
}

/// 已安装的 registry 配方(managed/bin 在位)
/// 受管已装且 detected 版本串不含配方 version → 可升级。
/// detect_version 返回 `<bin> --version` 首行整串,常带工具名前缀
/// (如 "rust-analyzer 2024-09-16"),故用"包含"判定同版;不做 semver。
/// 这个受管 server 有没有"更新的版本可用"。
///
/// 三个来源按可信度排序：
/// 1. 配方**钉了** version（`spec.version`）⇒ 已装（记录值或 `--version` 探测）与它不同就是可升级；
/// 2. 配方没钉版本（动态版本，如 rust-analyzer）⇒ 看 `:server update check` 拉到的
///    **上游最新版**缓存（24h 有效）；有缓存且 ≠ 已装 ⇒ 可升级；
/// 3. 都没有 ⇒ 不知道（**不**谎报可升级）。
#[allow(dead_code)]
pub fn is_upgradable(spec: &registry::Spec) -> bool {
    let recorded = super::install::installed_version(&spec.name);
    let detected = spec.version_detected();
    // **先信检测值**：状态列显示的就是 `detected`（`handle_server_list_rows` 里
    // `strip_bin_prefix(version_detected())`）。若这里先信安装记录，就会出现
    // 「行里显示 9.9、却按记录 1.0.0 判为不可升级」的自相矛盾（集成测试
    // `server_arsenal_ui_smoke` 的 ▲ 断言就是钉这条）。检测失败时才退回记录。
    let have = detected.clone().or_else(|| recorded.clone());
    match spec.version.as_deref() {
        Some(want) => have.is_some_and(|v| !v.contains(want)),
        None => {
            let Some(latest) = super::install::latest_version(&spec.name) else {
                return false; // 没查过上游 ⇒ 不知道
            };
            match have {
                Some(v) => !v.contains(&latest) && latest != v,
                None => false,
            }
        }
    }
}

/// 安装/更新是否需要用户显式提供版本:archive 下载源 url 含 {version} 占位
/// 且配方未固定 version(config 扩展解析已强制 {version} 配 version,故 true 只可能
/// 来自内置活配方,如 rust-analyzer;Tool 类与无占位 url 恒 false)。
#[allow(dead_code)]
pub fn needs_version(spec: &registry::Spec) -> bool {
    match &spec.install {
        registry::Install::Archive {
            url_template,
            assets,
            ..
        } => {
            (url_template.contains("{version}")
                || assets.iter().any(|a| a.url.contains("{version}")))
                && spec.version.is_none()
        }
        // Tool（pip/npm/cargo/go）：args 里写 `{version}` 才算需要版本
        registry::Install::Tool { args, .. } => {
            args.iter().any(|a| a.contains("{version}")) && spec.version.is_none()
        }
    }
}

/// 本地停用挂接名单(managed_root/ignored.txt,每行一个配方名)
pub(crate) fn ignored_path() -> PathBuf {
    managed_root().join("ignored.txt")
}

pub fn ignored_local() -> Vec<String> {
    std::fs::read_to_string(ignored_path())
        .map(|t| {
            t.lines()
                .map(str::to_string)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn is_ignored(name: &str) -> bool {
    ignored_local().iter().any(|n| n == name)
}

/// 设/清本地忽略并返回最新名单
pub fn set_ignored(name: &str, ignored: bool) -> Result<Vec<String>> {
    let mut list = ignored_local();
    let pos = list.iter().position(|n| n == name);
    match (ignored, pos) {
        (true, None) => list.push(name.to_string()),
        (false, Some(i)) => {
            list.remove(i);
        }
        _ => {}
    }
    std::fs::create_dir_all(managed_root())?;
    std::fs::write(
        ignored_path(),
        format!(
            "{}
",
            list.join("\n")
        ),
    )?;
    Ok(list)
}

pub(crate) fn abs_bin(bin: &Path) -> PathBuf {
    if bin.is_absolute() {
        bin.to_path_buf()
    } else {
        std::path::absolute(bin).unwrap_or_else(|_| bin.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn merge_order_is_mason_then_config_then_recipes() {
        let mason = table(
            r#"
            [registry.from-mason]
            url = "mason"

            [registry.both]
            url = "mason"
            "#,
        );
        let config = table(
            r#"
            mirror = "config"
            attach-local = false

            [registry.from-config]
            url = "config"

            [registry.both]
            url = "config"
            "#,
        );
        let recipes = table(
            r#"
            mirror = "recipes"
            attach-local = true

            [registry.from-recipes]
            url = "recipes"

            [registry.both]
            url = "recipes"
            "#,
        );

        let mut merged = Some(mason);
        merge_server_manager_table(&mut merged, Some(&config));
        merge_server_manager_table(&mut merged, Some(&recipes));

        let merged = merged.unwrap();
        let registry = merged
            .get("registry")
            .and_then(toml::Value::as_table)
            .unwrap();
        assert!(registry.contains_key("from-mason"));
        assert!(registry.contains_key("from-config"));
        assert!(registry.contains_key("from-recipes"));
        assert_eq!(
            registry
                .get("both")
                .and_then(toml::Value::as_table)
                .and_then(|t| t.get("url"))
                .and_then(toml::Value::as_str),
            Some("recipes")
        );
        assert_eq!(
            merged.get("mirror").and_then(toml::Value::as_str),
            Some("recipes")
        );
        assert_eq!(
            merged.get("attach-local").and_then(toml::Value::as_bool),
            Some(true)
        );
    }
    #[test]
    fn parses_prefer_map() {
        let table: toml::Table = toml::from_str(
            r#"
            [prefer.python]
            formatter = "ruff-format"
            dap = "debugpy"
            linters = ["ruff", "mypy"]
            [prefer.rust]
            linters = []
            "#,
        )
        .unwrap();
        let prefer = parse_prefer(Some(&table));
        assert_eq!(prefer["python"].formatter.as_deref(), Some("ruff-format"));
        assert_eq!(prefer["python"].dap.as_deref(), Some("debugpy"));
        assert_eq!(
            prefer["python"].linters.as_deref(),
            Some(&["ruff".to_string(), "mypy".to_string()][..])
        );
        assert_eq!(prefer["rust"].linters.as_deref(), Some(&[][..]));
    }
}
