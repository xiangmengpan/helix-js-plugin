use crate::keymap;
use crate::keymap::{merge_keys, KeyTrie};
use helix_loader::merge_toml_values;
use helix_view::{document::Mode, theme};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Display;
use std::fs;
use std::io::Error as IOError;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use toml::de::Error as TomlError;

/// 插件作用域键位：`作用域名 → [(键名, 命令名)]`（命令在插件加载后才解析，见 [`Config::key_scopes`]）
pub type KeyScopes = HashMap<String, Vec<(String, String)>>;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub theme: Option<theme::Config>,
    pub keys: HashMap<Mode, KeyTrie>,
    /// `[plugins.<插件名>.keys]` 的原始条目（作用域名 → `(键名, 命令名)`）。
    ///
    /// **为什么存字符串而不是 `KeyTrie`**：`KeyTrie` 解析会校验命令是否存在，而插件命令
    /// （`:filetree-find` 之类）要等插件加载后才注册 —— 早一步校验就会把合法配置判成错误
    /// （实测：`":filetree-find"` 让整段作用域被丢掉）。所以这里只校验**键名**，
    /// 命令留到 `apply_key_scope_overrides()`（插件加载之后）再用。
    ///
    /// 为什么作用域名单独一份而不是塞进 `keys`：它不是 `Mode`；且要一直留着给
    /// `:keys` / 无人认领提示用。
    pub key_scopes: KeyScopes,
    /// 调试键表（`dap_keymap()` 之上合并了 `[keys.debug]`；暂停时 `input_router` 用它）
    pub keys_debug: KeyTrie,
    /// 加载期产生的**用户可见**警告（如未知的 `[keys.X]`）：启动时显示一次
    pub warnings: Vec<String>,
    pub editor: helix_view::editor::Config,
    /// config.toml 的 `[plugins] / [plugins.<name>]` 段(插件配置;原始 TOML 表)
    pub plugins: Option<toml::Table>,
    /// init.js `helix.setup({ languages, "language-servers", grammars, "use-grammars" })`
    /// 的原始 JSON。
    ///
    /// `Config` 不直接持有语言 loader；`main` / `:config-reload` 在构造
    /// `helix_core::syntax::Loader` 时把这段 JSON 叠加到 `languages.toml` 之上；
    /// `-g fetch/build` 也用它叠加 grammar 定义。只保留这几个段，避免把
    /// editor/keymap 等已经消费过的数据再带一份。
    pub init_language_setup: Option<serde_json::Value>,
    /// `init.js` 的完整 setup 原文（已应用到当前配置），供 `:config-explain` 判断来源。
    pub init_setup: Option<serde_json::Value>,
    /// 用户级 `config.toml` 的原始 JSON 视图，仅用于 `:config-explain` 判断来源。
    pub source_global: Option<serde_json::Value>,
    /// 受信任 workspace `.helix/config.toml` 的原始 JSON 视图，仅用于来源判断。
    pub source_workspace: Option<serde_json::Value>,
    /// `[logging]` —— 日志文件策略（**只认用户级 config**，见 `LoggingConfig`）
    pub logging: LoggingConfig,
}

/// `:config-migrate write` 的落盘结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOutcome {
    pub path: PathBuf,
    pub backup: Option<PathBuf>,
}

/// 日志文件的默认上限：10 MiB。
///
/// 为什么要有：helix.log 是**追加写、从不轮转**的（`logging::init_file` 用 `append`），
/// 长期使用能长到几十 MB（实测 18 MB / 12.8 万行）—— 想查一次插件报错反而要先翻山。
pub const DEFAULT_LOG_MAX_SIZE: u64 = 10 * 1024 * 1024;

/// `[logging]` 段。
///
/// **全局作用域**：workspace 的 `.helix/config.toml` 里的 `[logging]` **不生效**
/// （与 `editor.workspace-trust` 同理 —— 不能让一个仓库决定你的日志怎么存）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields, default)]
pub struct LoggingConfig {
    /// 日志文件大小上限（字节）。写入会超过它时**清空重写**（不是轮转出多个文件）。
    /// `0` = 不限制。默认 10 MiB。
    pub max_size: u64,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            max_size: DEFAULT_LOG_MAX_SIZE,
        }
    }
}

/// `[keys.*]` 的容错解析：未知的模式名（`[keys.debug]`、写错的 `[keys.nromal]`）
/// **只警告并跳过**，不再让整份 config 解析失败。
///
/// 为什么重要:早先 `keys` 直接是 `HashMap<Mode, KeyTrie>` ⇒ 一个不认识的段名让
/// `Config::load` 整体报 "Configuration file malformed"，用户的主题/插件配置**全部**失效。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeysConfig(
    pub HashMap<Mode, KeyTrie>,
    /// `[keys.debug]`：**调试键表的用户覆盖**（合并到 `dap_keymap()` 之上）
    pub Option<KeyTrie>,
    pub Vec<String>,
);

impl<'de> Deserialize<'de> for KeysConfig {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::{MapAccess, Visitor};
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = KeysConfig;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("表：{normal|insert|select} = 键位表")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Self::Value, A::Error> {
                let mut out = HashMap::new();
                let mut debug: Option<KeyTrie> = None;
                let mut warnings = Vec::new();
                while let Some(name) = m.next_key::<String>()? {
                    match name.as_str() {
                        "normal" => {
                            out.insert(Mode::Normal, m.next_value::<KeyTrie>()?);
                        }
                        "insert" => {
                            out.insert(Mode::Insert, m.next_value::<KeyTrie>()?);
                        }
                        "select" => {
                            out.insert(Mode::Select, m.next_value::<KeyTrie>()?);
                        }
                        // 调试键不是 `Mode`（暂停时的接管表）⇒ 单独收，合并到 `dap_keymap()`
                        "debug" => {
                            let tree = m.next_value::<KeyTrie>()?;
                            match debug.as_mut() {
                                Some(existing) => existing.merge_nodes(tree),
                                None => debug = Some(tree),
                            }
                        }
                        other => {
                            // 未知段名 = **拼错**（插件键位已改到 `[plugins.<name>.keys]`，
                            // 不再占用 `[keys]` 的命名空间）⇒ 解析期就警告，吃掉这个值免得整份作废。
                            let _: toml::Value = m.next_value()?;
                            let msg = format!(
                                "[keys.{other}] 不是已知的键位模式（只有 normal/insert/select/debug；\
                                 插件面板/弹层的键位写在 [plugins.<插件名>.keys]）⇒ 已忽略这一段"
                            );
                            log::warn!("{msg}");
                            warnings.push(msg);
                        }
                    }
                }
                Ok(KeysConfig(out, debug, warnings))
            }
        }
        d.deserialize_map(V)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigRaw {
    pub theme: Option<theme::Config>,
    pub keys: Option<KeysConfig>,
    pub editor: Option<toml::Value>,
    pub plugins: Option<toml::Table>,
    /// `[logging]`：直接按结构体解析（`deny-unknown-fields` ⇒ 拼错的键会明确报错）
    pub logging: Option<LoggingConfig>,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            theme: None,
            keys: keymap::default(),
            key_scopes: HashMap::new(),
            keys_debug: keymap::default::dap_keymap(),
            warnings: Vec::new(),
            editor: helix_view::editor::Config::default(),
            plugins: None,
            init_language_setup: None,
            init_setup: None,
            source_global: None,
            source_workspace: None,
            logging: LoggingConfig::default(),
        }
    }
}

#[derive(Debug)]
pub enum ConfigLoadError {
    BadConfig(TomlError),
    Error(IOError),
    /// `init.js` 的 `helix.setup(...)` 提取/应用失败（JS 求值、类型不匹配等）。
    InitSetup(String),
}

impl Default for ConfigLoadError {
    fn default() -> Self {
        ConfigLoadError::Error(IOError::new(std::io::ErrorKind::NotFound, "place holder"))
    }
}

impl Display for ConfigLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigLoadError::BadConfig(err) => err.fmt(f),
            ConfigLoadError::Error(err) => err.fmt(f),
            ConfigLoadError::InitSetup(err) => f.write_str(err),
        }
    }
}

/// 若 `init.js` 存在，只从它构建配置（内置默认 + `helix.setup`）。
///
/// 返回 `None` 表示没有 `init.js`，调用方应走 legacy `config.toml` 路径。
fn load_init_only(init_path: &Path) -> Result<Option<Config>, ConfigLoadError> {
    if !init_path.is_file() {
        return Ok(None);
    }
    let mut config = Config::default();
    if let Some(setup) =
        helix_js::setup::load_init_setup(init_path).map_err(ConfigLoadError::InitSetup)?
    {
        config.apply_init_setup(&setup)?;
    }
    // `Config::default` 不会更新全局调试键表；init-only 路径需要补上。
    keymap::default::set_debug_keymap(Some(config.keys_debug.clone()));
    Ok(Some(config))
}

/// 读取用户级 `config.toml`（仅在 `init.js` 不存在时使用）。
///
/// 文件缺失时保留 `NotFound`，让 `main` 走 `Config::default()`。
fn read_global_config(config_path: &Path) -> Result<String, ConfigLoadError> {
    fs::read_to_string(config_path).map_err(ConfigLoadError::Error)
}

/// 从 `[plugins]` 里抽出**插件作用域键位**，并把 `keys` 子表从插件配置里摘掉。
///
/// 形状（TOML 天然嵌套，不新增顶层表）：
///
/// ```toml
/// [plugins.filetree]
/// show_hidden = false
///
/// [plugins.filetree.keys]        # 主作用域（scope 名 = 插件名）
/// "q" = ":filetree-toggle"
///
/// [plugins.filetree.keys.help]   # 辅助作用域（scope 名 = `filetree.help`）
/// "esc" = ":filetree-help-close"
/// ```
///
/// 只做**键名**校验（`esc` / `C-s` / `j` …）；命令原样保留，等插件加载后再解析 ——
/// 插件命令在 config 解析时还不存在（见 `Config::key_scopes` 的注释）。
///
/// 为什么要摘掉：`[plugins.<name>]` 的每个键都会被 `define_config` 的 schema 校验，
/// 留着 `keys` 会被报成"未在 define_config 中声明（已忽略）"。
///
/// 为什么用**嵌套**而不是把键平铺进 `[plugins.<name>]`：配置键名与键名会撞（`size`/`filter`/`mode`），
/// 而且一个插件可能有多个作用域（面板 vs 弹层），平铺表达不了。
fn extract_key_scopes(plugins: &mut Option<toml::Table>) -> (KeyScopes, Vec<String>) {
    use std::str::FromStr;

    let mut out: KeyScopes = HashMap::new();
    let mut warnings: Vec<String> = Vec::new();
    let Some(plugins) = plugins.as_mut() else {
        return (out, warnings);
    };

    // 一张键位表 → `(键名, 命令)` 列表；只支持单键
    let collect = |scope: &str,
                   table: &toml::Table,
                   out: &mut KeyScopes,
                   warnings: &mut Vec<String>| {
        let mut entries = Vec::new();
        for (key, val) in table {
            if helix_view::input::KeyEvent::from_str(key).is_err() {
                warnings.push(format!(
                    "[plugins.{scope}] 键名 {key:?} 核心不认（写法同 `[keys.*]`：`esc`/`C-s`/`S-Tab`；\
                     不支持 `<esc>` 与多键序列）⇒ 已跳过"
                ));
                continue;
            }
            match val.as_str() {
                Some(cmd) => entries.push((key.clone(), cmd.to_string())),
                None => warnings.push(format!(
                    "[plugins.{scope}] 键 {key:?} 的值必须是命令名字符串（`:cmd` 或 `@:cmd<ret>`），\
                     拿到的是 `{val}` ⇒ 已跳过"
                )),
            }
        }
        out.insert(scope.to_string(), entries);
    };

    for (name, value) in plugins.iter_mut() {
        let Some(table) = value.as_table_mut() else {
            continue;
        };
        let Some(keys) = table.remove("keys") else {
            continue;
        };
        let Some(keys) = keys.as_table() else {
            warnings.push(format!(
                "[plugins.{name}.keys] 必须是一张键位表（键 = \":命令\"）⇒ 已忽略"
            ));
            continue;
        };
        // 一层：字符串值 ⇒ 主作用域；表值 ⇒ 辅助作用域 `<插件名>.<子名>`
        let mut flat = toml::Table::new();
        for (key, val) in keys.clone() {
            match val {
                toml::Value::Table(sub) => {
                    let scope = format!("{name}.{key}");
                    collect(&scope, &sub, &mut out, &mut warnings);
                }
                other => {
                    flat.insert(key, other);
                }
            }
        }
        if !flat.is_empty() {
            collect(name, &flat, &mut out, &mut warnings);
        }
    }
    (out, warnings)
}

fn theme_to_json(theme: &theme::Config) -> serde_json::Value {
    match theme {
        theme::Config::Constant(name) => serde_json::Value::String(name.clone()),
        theme::Config::Adaptive {
            light,
            dark,
            fallback,
        } => serde_json::json!({
            "light": light,
            "dark": dark,
            "fallback": fallback,
        }),
    }
}

fn json_at_path<'a>(root: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    let mut current = root;
    for part in path.split('.') {
        if part.is_empty() {
            return None;
        }
        current = current.get(part)?;
    }
    Some(current)
}

/// 把一份 TOML 文本转成 JSON，仅用于 `:config-explain` 的来源判断。
/// 解析失败时返回 `None`：真正的错误仍由 `ConfigRaw` 的解析统一报出。
fn raw_toml_json(text: &str) -> Option<serde_json::Value> {
    let value: toml::Value = toml::from_str(text).ok()?;
    serde_json::to_value(value).ok()
}

fn has_table(value: Option<&serde_json::Value>) -> bool {
    value
        .and_then(|value| value.as_object())
        .is_some_and(|table| !table.is_empty())
}

/// Normalize human-readable `:config-explain` labels to the stable JS source
/// vocabulary documented for `get_option` / `helix.settings()`.
fn canonical_js_source(source: &'static str) -> &'static str {
    match source {
        "init.js" => "init.js setup",
        "全局 config.toml" | "受信任 workspace .helix/config.toml" => "config.toml",
        "内置默认" => "defaults",
        other => other,
    }
}

/// Settings that must be resolved before first-frame/workspace-config work.
fn editor_option_is_startup(path: &str) -> bool {
    path == "editor.workspace-trust" || path.starts_with("editor.workspace-trust.")
}

/// 为 `init.js` 生成不冲突的备份名：`init.js.bak.<unix秒>[.<n>]`。
fn backup_path(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("init.js");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let mut candidate = path.with_file_name(format!("{file_name}.bak.{stamp}"));
    let mut suffix = 1u32;
    while candidate.exists() {
        candidate = path.with_file_name(format!("{file_name}.bak.{stamp}.{suffix}"));
        suffix += 1;
    }
    candidate
}

impl Config {
    pub fn load(
        global: Result<&String, ConfigLoadError>,
        local: Result<String, ConfigLoadError>,
    ) -> Result<Config, ConfigLoadError> {
        let source_global = global
            .as_ref()
            .ok()
            .and_then(|file| raw_toml_json(file.as_str()));
        let source_workspace = local
            .as_ref()
            .ok()
            .and_then(|file| raw_toml_json(file.as_str()));
        let global_config: Result<ConfigRaw, ConfigLoadError> =
            global.and_then(|file| toml::from_str(file).map_err(ConfigLoadError::BadConfig));
        let local_config: Result<ConfigRaw, ConfigLoadError> =
            local.and_then(|file| toml::from_str(&file).map_err(ConfigLoadError::BadConfig));
        let res = match (global_config, local_config) {
            (Ok(global), Ok(local)) => {
                let mut keys = keymap::default();
                let mut warnings = Vec::new();
                let mut keys_debug = keymap::default::dap_keymap();
                if let Some(global_keys) = global.keys {
                    warnings.extend(global_keys.2);
                    merge_keys(&mut keys, global_keys.0);
                    if let Some(t) = global_keys.1 {
                        keys_debug.merge_nodes(t);
                    }
                }
                if let Some(local_keys) = local.keys {
                    warnings.extend(local_keys.2);
                    merge_keys(&mut keys, local_keys.0);
                    if let Some(t) = local_keys.1 {
                        keys_debug.merge_nodes(t);
                    }
                }

                let editor = match (global.editor, local.editor) {
                    (None, None) => helix_view::editor::Config::default(),
                    (None, Some(val)) | (Some(val), None) => {
                        val.try_into().map_err(ConfigLoadError::BadConfig)?
                    }
                    (Some(global), Some(local)) => merge_toml_values(global, local, 3)
                        .try_into()
                        .map_err(ConfigLoadError::BadConfig)?,
                };

                // `[plugins.<name>.keys]` → 插件作用域键位（并从表里摘掉，免得被 schema 校验
                // 当成"未声明的插件配置键"）
                let mut plugins = local.plugins.or(global.plugins);
                let (key_scopes, scope_warnings) = extract_key_scopes(&mut plugins);
                warnings.extend(scope_warnings);

                Config {
                    theme: local.theme.or(global.theme),
                    keys,
                    key_scopes,
                    keys_debug,
                    warnings,
                    editor,
                    plugins,
                    init_language_setup: None,
                    init_setup: None,
                    source_global,
                    source_workspace,
                    // `[logging]` 只认用户级 config：workspace 的 `.helix/config.toml` 不参与
                    // （与 `editor.workspace-trust` 同理 —— 别让一个仓库决定日志怎么存）
                    logging: global.logging.unwrap_or_default(),
                }
            }
            // if any configs are invalid return that first
            (_, Err(ConfigLoadError::BadConfig(err)))
            | (Err(ConfigLoadError::BadConfig(err)), _) => {
                return Err(ConfigLoadError::BadConfig(err))
            }
            (Ok(config), Err(_)) | (Err(_), Ok(config)) => {
                let mut keys = keymap::default();
                let mut warnings = Vec::new();
                let mut keys_debug = keymap::default::dap_keymap();
                if let Some(keymap) = config.keys {
                    warnings.extend(keymap.2);
                    if let Some(t) = keymap.1 {
                        keys_debug.merge_nodes(t);
                    }
                    merge_keys(&mut keys, keymap.0);
                }
                let mut plugins = config.plugins;
                let (key_scopes, scope_warnings) = extract_key_scopes(&mut plugins);
                warnings.extend(scope_warnings);
                Config {
                    theme: config.theme,
                    keys,
                    key_scopes,
                    keys_debug,
                    warnings,
                    editor: config.editor.map_or_else(
                        || Ok(helix_view::editor::Config::default()),
                        |val| val.try_into().map_err(ConfigLoadError::BadConfig),
                    )?,
                    plugins,
                    init_language_setup: None,
                    init_setup: None,
                    source_global,
                    source_workspace,
                    logging: config.logging.unwrap_or_default(),
                }
            }

            // these are just two io errors return the one for the global config
            (Err(err), Err(_)) => return Err(err),
        };

        // 让 `input_router` 立刻用上合并后的调试键表（含 `:config-reload`）
        keymap::default::set_debug_keymap(Some(res.keys_debug.clone()));
        Ok(res)
    }

    /// 把 init.js 里 `helix.setup({...})` 的 JSON 叠加到**已解析的 config.toml 之上**。
    ///
    /// 语义：init.js 优先（后应用）。支持 `editor` / `keys` / `theme` / `icons` / `plugins` /
    /// `logging` / `languages` / `language-servers` / `grammars` / `use-grammars`；
    /// 其余顶层键**明确报错**（拼错可见，不静默半应用）。语言/语法段不在 `Config`
    /// 里消费，只转交给语言 loader 与 `-g fetch/build`。
    ///
    /// - `editor`：当前配置序列化 → 深合并 setup → 反序列化（对象递归、数组替换）。
    /// - `keys`：按 `KeysConfig` 解析后 `merge_keys`，config.toml / 默认键位作为底座。
    /// - `theme` / `logging`：按既有结构体反序列化（缺省结构体自带默认值）。
    /// - `plugins`：转成 TOML 表后与已有 `[plugins]` 深合并。
    pub fn apply_init_setup(&mut self, setup: &serde_json::Value) -> Result<(), ConfigLoadError> {
        let Some(obj) = setup.as_object() else {
            return Err(ConfigLoadError::InitSetup(
                "init.js setup: 顶层必须是对象".to_string(),
            ));
        };

        let unknown: Vec<&str> = obj
            .keys()
            .map(String::as_str)
            .filter(|key| {
                !matches!(
                    *key,
                    "editor"
                        | "keys"
                        | "theme"
                        | "icons"
                        | "plugins"
                        | "logging"
                        | "languages"
                        | "language-servers"
                        | "grammars"
                        | "use-grammars"
                )
            })
            .collect();
        if !unknown.is_empty() {
            return Err(ConfigLoadError::InitSetup(format!(
                "init.js setup: 未知顶层键 {unknown:?} ⇒ 已拒绝\
                 （支持 editor/keys/theme/icons/plugins/logging/languages/language-servers/grammars/use-grammars）"
            )));
        }

        // 保存原文只用于 `:config-explain` 判断“这个值是不是 init.js 给的”，
        // 不参与后续合并（各段已经分别应用）。
        self.init_setup = Some(setup.clone());

        if let Some(editor) = obj.get("editor") {
            if !editor.is_null() {
                let mut merged = serde_json::to_value(&self.editor).map_err(|err| {
                    ConfigLoadError::InitSetup(format!("init.js setup.editor: {err}"))
                })?;
                helix_js::setup::deep_merge(&mut merged, editor.clone());
                self.editor = serde_json::from_value(merged).map_err(|err| {
                    ConfigLoadError::InitSetup(format!("init.js setup.editor: {err}"))
                })?;
            }
        }

        if let Some(keys) = obj.get("keys") {
            let keys: KeysConfig = serde_json::from_value(keys.clone())
                .map_err(|err| ConfigLoadError::InitSetup(format!("init.js setup.keys: {err}")))?;
            // `[keys.X]` 的容错警告（未知模式名等）继续走同一条通道
            self.warnings.extend(keys.2);
            merge_keys(&mut self.keys, keys.0);
            if let Some(tree) = keys.1 {
                self.keys_debug.merge_nodes(tree);
            }
        }

        if let Some(theme) = obj.get("theme") {
            self.theme = Some(serde_json::from_value(theme.clone()).map_err(|err| {
                ConfigLoadError::InitSetup(format!("init.js setup.theme: {err}"))
            })?);
        }

        if let Some(plugins) = obj.get("plugins") {
            // 先把已有 TOML 表转 JSON，再按同一条深合并语义叠加，最后转回 TOML 表。
            // 这样数组也是整体替换（`merge_toml_values` 会按 name 合并数组，语义不同）。
            let mut merged = match self.plugins.as_ref() {
                Some(table) => serde_json::to_value(table).map_err(|err| {
                    ConfigLoadError::InitSetup(format!("init.js setup.plugins: {err}"))
                })?,
                None => serde_json::Value::Object(Default::default()),
            };
            helix_js::setup::deep_merge(&mut merged, plugins.clone());
            let table = toml::Value::try_from(&merged).map_err(|err| {
                ConfigLoadError::InitSetup(format!("init.js setup.plugins: {err}"))
            })?;
            self.plugins = Some(table.as_table().cloned().ok_or_else(|| {
                ConfigLoadError::InitSetup(
                    "init.js setup.plugins: 顶层必须是对象（表）".to_string(),
                )
            })?);
            // 与 `Config::load` 一致：`[plugins.<name>.keys]` 转成插件作用域键位，
            // 并从插件配置表里摘掉（否则会被 schema 校验当成未声明键）。
            let (scopes, warnings) = extract_key_scopes(&mut self.plugins);
            self.warnings.extend(warnings);
            self.key_scopes.extend(scopes);
        }

        if let Some(logging) = obj.get("logging") {
            self.logging = serde_json::from_value(logging.clone()).map_err(|err| {
                ConfigLoadError::InitSetup(format!("init.js setup.logging: {err}"))
            })?;
        }

        // 语言/语法段不在 Config 里展开：main / :config-reload 构造语言 loader 时
        // 再把这段 JSON 叠加到 languages.toml 上；`-g fetch/build` 也从这里取
        // grammar 定义。只带走这些键，避免重复持有已经消费过的 editor/keymap 数据。
        let mut language_setup = serde_json::Map::new();
        for key in ["languages", "language-servers", "grammars", "use-grammars"] {
            if let Some(value) = obj.get(key) {
                language_setup.insert(key.to_string(), value.clone());
            }
        }
        if !language_setup.is_empty() {
            self.init_language_setup = Some(serde_json::Value::Object(language_setup));
        }

        Ok(())
    }

    /// 当前最终配置的 JSON 视图（editor / keys / theme / icons / plugins / logging）。
    ///
    /// 只用于 `:config-explain` / `:config-migrate`；不包含 `languages`（语言 loader
    /// 是独立的一套，见 `init_language_setup`）。
    pub fn as_json(&self) -> serde_json::Value {
        use serde_json::{Map, Value};

        let mut out = Map::new();
        out.insert(
            "editor".to_string(),
            serde_json::to_value(&self.editor).unwrap_or(Value::Null),
        );

        let mut keys = Map::new();
        for (mode, trie) in &self.keys {
            keys.insert(mode.to_string(), trie.to_json());
        }
        out.insert("keys".to_string(), Value::Object(keys));

        if let Some(theme) = &self.theme {
            out.insert("theme".to_string(), theme_to_json(theme));
        }
        if let Some(icons) = self.init_setup.as_ref().and_then(|s| s.get("icons")) {
            out.insert("icons".to_string(), icons.clone());
        }
        if let Some(plugins) = &self.plugins {
            out.insert(
                "plugins".to_string(),
                serde_json::to_value(plugins).unwrap_or(Value::Null),
            );
        }
        out.insert(
            "logging".to_string(),
            serde_json::to_value(&self.logging).unwrap_or(Value::Null),
        );

        Value::Object(out)
    }

    /// Human-readable label for the primary configuration source of this load.
    pub fn origin_label(&self) -> &'static str {
        if self.init_setup.is_some() {
            "init.js setup"
        } else if self.source_workspace.is_some() || self.source_global.is_some() {
            "config.toml"
        } else {
            "defaults"
        }
    }

    /// Source label for one config path (`defaults`/`config.toml`/`init.js setup`).
    pub fn source_at(&self, path: &str) -> &'static str {
        canonical_js_source(self.explain_source(path))
    }

    /// JSON map of `editor.*` leaf paths → source labels for `helix.get_option`.
    pub fn option_sources_json(&self) -> String {
        fn walk(
            config: &Config,
            value: &serde_json::Value,
            prefix: &str,
            out: &mut serde_json::Map<String, serde_json::Value>,
        ) {
            match value {
                serde_json::Value::Object(map) if !map.is_empty() => {
                    for (key, child) in map {
                        let path = if prefix.is_empty() {
                            key.clone()
                        } else {
                            format!("{prefix}.{key}")
                        };
                        walk(config, child, &path, out);
                    }
                }
                _ if !prefix.is_empty() => {
                    out.insert(
                        prefix.to_string(),
                        serde_json::Value::String(config.source_at(prefix).to_string()),
                    );
                }
                _ => {}
            }
        }
        let mut out = serde_json::Map::new();
        if let Some(editor) = self.as_json().get("editor") {
            walk(self, editor, "editor", &mut out);
        }
        serde_json::Value::Object(out).to_string()
    }

    /// Schema/default/startup map for `editor.*` leaves, consumed by the unified
    /// JS settings registry (`helix.settings()`).
    pub fn option_schemas_json(&self) -> String {
        fn json_type(value: &serde_json::Value) -> &'static str {
            match value {
                serde_json::Value::Null => "null",
                serde_json::Value::Bool(_) => "boolean",
                serde_json::Value::Number(_) => "number",
                serde_json::Value::String(_) => "string",
                serde_json::Value::Array(_) => "array",
                serde_json::Value::Object(_) => "object",
            }
        }
        fn walk(
            default: &serde_json::Value,
            current: Option<&serde_json::Value>,
            prefix: &str,
            out: &mut serde_json::Map<String, serde_json::Value>,
        ) {
            match default {
                serde_json::Value::Object(map) if !map.is_empty() => {
                    for (key, child) in map {
                        let path = if prefix.is_empty() {
                            key.clone()
                        } else {
                            format!("{prefix}.{key}")
                        };
                        let current_child = current.and_then(|value| value.get(key));
                        walk(child, current_child, &path, out);
                    }
                }
                _ if !prefix.is_empty() => {
                    let schema_value = if default.is_null() {
                        current.unwrap_or(default)
                    } else {
                        default
                    };
                    out.insert(
                        prefix.to_string(),
                        serde_json::json!({
                            "type": json_type(schema_value),
                            "default": default,
                            "startup": editor_option_is_startup(prefix),
                        }),
                    );
                }
                _ => {}
            }
        }
        let defaults = serde_json::to_value(helix_view::editor::Config::default())
            .unwrap_or(serde_json::Value::Null);
        let current = self.as_json();
        let mut out = serde_json::Map::new();
        walk(&defaults, current.get("editor"), "editor", &mut out);
        serde_json::Value::Object(out).to_string()
    }

    /// 判断一个路径的来源，按实际加载优先级：
    /// `init.js` > 受信任 workspace > 全局 config.toml > 内置默认。
    ///
    /// `[logging]` 和 `editor.workspace-trust` 只认用户级配置；`[plugins]`
    /// 是 workspace 整段替换全局，所以 workspace 一旦有 `[plugins]`，全局值不再参与。
    fn explain_source(&self, path: &str) -> &'static str {
        if self
            .init_setup
            .as_ref()
            .and_then(|setup| json_at_path(setup, path))
            .is_some()
        {
            return "init.js";
        }

        let is_logging = path == "logging" || path.starts_with("logging.");
        let is_plugins = path == "plugins" || path.starts_with("plugins.");
        let workspace_plugins = self
            .source_workspace
            .as_ref()
            .and_then(|source| source.get("plugins"));
        if is_plugins && has_table(workspace_plugins) {
            return if self
                .source_workspace
                .as_ref()
                .and_then(|source| json_at_path(source, path))
                .is_some()
            {
                "受信任 workspace .helix/config.toml"
            } else {
                "内置默认"
            };
        }

        let workspace_allowed = !is_logging && path != "editor.workspace-trust";
        if workspace_allowed
            && self
                .source_workspace
                .as_ref()
                .and_then(|source| json_at_path(source, path))
                .is_some()
        {
            return "受信任 workspace .helix/config.toml";
        }
        if self
            .source_global
            .as_ref()
            .and_then(|source| json_at_path(source, path))
            .is_some()
        {
            return "全局 config.toml";
        }
        "内置默认"
    }

    /// 解释一个点分路径当前的值与来源：
    /// - `init.js`：路径在 `helix.setup` 原文里存在；
    /// - `受信任 workspace .helix/config.toml`；
    /// - `全局 config.toml`；
    /// - `内置默认`。
    ///
    /// `languages` / `language-servers` 走独立的 loader，暂不支持逐项解释。
    pub fn explain_path(&self, path: &str) -> Result<String, String> {
        let path = path.trim();
        if path.is_empty() {
            return Err("用法: :config-explain <路径>，如 editor.scrolloff".to_string());
        }
        if path == "languages"
            || path.starts_with("languages.")
            || path == "language-servers"
            || path.starts_with("language-servers.")
            || path == "grammars"
            || path.starts_with("grammars.")
            || path == "use-grammars"
            || path.starts_with("use-grammars.")
        {
            return Err(
                "languages / language-servers / grammars / use-grammars 由 languages.toml + init.js 合并，暂不支持逐项解释"
                    .to_string(),
            );
        }

        let value = self.as_json();
        let found = json_at_path(&value, path)
            .ok_or_else(|| format!("配置路径不存在: {path}（可先看 :config-migrate 的结构）"))?;
        let pretty =
            serde_json::to_string_pretty(found).unwrap_or_else(|_| "<unserializable>".to_string());
        let source = self.explain_source(path);
        Ok(format!("{path} = {pretty}\nsource: {source}\n"))
    }

    /// 生成可粘到 `~/.config/helix/init.js` 的 `helix.setup({...})`。
    ///
    /// 非破坏性：只写入 scratch buffer，不覆盖任何文件。当前导出最终合并值
    /// （包含已经生效的 init.js），并明确提示 languages/grammar 尚未迁移。
    pub fn migration_script(&self) -> Result<String, String> {
        let body = serde_json::to_string_pretty(&self.as_json())
            .map_err(|err| format!("生成 setup JSON 失败: {err}"))?;
        Ok(format!(
            "// Generated by :config-migrate. Review before saving as ~/.config/helix/init.js.\n\
             // languages / grammar still live in languages.toml (not migrated yet).\n\
             helix.setup({body});\n"
        ))
    }

    /// 把迁移脚本写到用户级 `init.js`；已存在时先复制一份备份。
    ///
    /// 这是显式命令（`:config-migrate write`）才会走的路径：会覆盖现有
    /// `init.js`，但覆盖前一定留下 `init.js.bak.<时间戳>`。如果原文件里有
    /// `helix.start(...)` / `helix.load(...)` 等命令式代码，需要用户从备份里
    /// 手动合并回来。
    pub fn migrate_to_init_js(&self) -> Result<MigrationOutcome, String> {
        let path = helix_loader::config_dir().join("init.js");
        self.write_migration_script_to(&path)
    }

    fn write_migration_script_to(&self, path: &Path) -> Result<MigrationOutcome, String> {
        let script = self.migration_script()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("创建配置目录 {} 失败: {err}", parent.display()))?;
        }
        let backup = if path.exists() {
            let backup = backup_path(path);
            fs::copy(path, &backup).map_err(|err| {
                format!(
                    "备份 {} 到 {} 失败: {err}",
                    path.display(),
                    backup.display()
                )
            })?;
            Some(backup)
        } else {
            None
        };
        fs::write(path, script).map_err(|err| format!("写入 {} 失败: {err}", path.display()))?;
        Ok(MigrationOutcome {
            path: path.to_path_buf(),
            backup,
        })
    }

    pub fn load_default() -> Result<Config, ConfigLoadError> {
        let init_path = helix_loader::config_dir().join("init.js");

        // `init.js` 一旦存在，它就是唯一配置入口：不再读取 `config.toml`
        // 或 workspace `.helix/config.toml`。旧配置仍可用 `:config-migrate write`
        // 迁移；没有 `init.js` 时才走 legacy TOML 兼容路径。
        if let Some(config) = load_init_only(&init_path)? {
            return Ok(config);
        }

        let global_config = read_global_config(&helix_loader::config_file())?;
        let local_config = fs::read_to_string(helix_loader::workspace_config_file())
            .map_err(ConfigLoadError::Error);

        let phony_config = ConfigLoadError::Error(IOError::other("hacky placeholder"));
        let global_parsed = Config::load(Ok(&global_config), Err(phony_config))?;

        // We need to build a transient `WorkspaceTrust` just to ask whether the workspace is
        // trusted enough to load its `.helix/config.toml`. The persisted-trust file on disk is the
        // source of truth either way; this transient instance has an empty cache and is dropped
        // after the check.
        let trust = helix_loader::workspace_trust::WorkspaceTrust::new(
            (&global_parsed.editor.workspace_trust).into(),
        );
        let config = if trust
            .query_current(helix_loader::workspace_trust::TrustQuery::LocalConfig)
            .is_trusted()
        {
            let mut merged = Config::load(Ok(&global_config), local_config)?;
            // editor.workspace-trust is global/user-scope only. Without this override, a
            // workspace's `.helix/config.toml` could set `level = "insecure"`; once the user trusted
            // *that* workspace, refresh_config would re-load with the override merged in and from
            // then on every subsequent workspace in the session would be implicitly trusted. Pin
            // the gate's own configuration to the global file.
            merged.editor.workspace_trust = global_parsed.editor.workspace_trust;
            merged
        } else {
            global_parsed
        };

        // 走到这里说明 init.js 不存在：这是 legacy `config.toml` 兼容路径。
        let mut config = config;
        config.mark_legacy_toml();
        Ok(config)
    }

    /// Record that this config came from the legacy `config.toml` path.
    pub fn mark_legacy_toml(&mut self) {
        let warning = "正在使用 legacy config.toml（init.js 存在时会忽略它）；建议 `:config-migrate write` 导入为 init.js";
        if !self.warnings.iter().any(|w| w == warning) {
            self.warnings.push(warning.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Config {
        fn load_test(config: &str) -> Config {
            Config::load(Ok(&config.to_owned()), Err(ConfigLoadError::default())).unwrap()
        }
    }

    #[test]
    fn init_setup_editor_merges_onto_toml() {
        let mut cfg = Config::load_test(
            r#"
            [editor]
            scrolloff = 3
            mouse = false
            "#,
        );
        cfg.apply_init_setup(&serde_json::json!({
            "editor": { "scrolloff": 9 }
        }))
        .unwrap();
        assert_eq!(cfg.editor.scrolloff, 9, "init.js 覆盖 TOML");
        assert!(!cfg.editor.mouse, "TOML 里的其它 editor 键要保留");
    }

    #[test]
    fn init_setup_keys_merge_over_default_and_toml() {
        use crate::commands::MappableCommand;
        use crate::keymap::KeyTrie;
        use helix_view::document::Mode;
        use helix_view::input::KeyEvent;

        let mut cfg = Config::load_test(
            r#"
            [keys.normal]
            x = "wclose"
            "#,
        );
        cfg.apply_init_setup(&serde_json::json!({
            "keys": { "normal": { "y": "wclose" } }
        }))
        .unwrap();

        let normal = cfg.keys.get(&Mode::Normal).expect("normal 键表存在");
        for name in ["x", "y"] {
            let key: KeyEvent = name.parse().unwrap();
            match normal.search(&[key]) {
                Some(KeyTrie::MappableCommand(cmd)) => {
                    assert_eq!(
                        *cmd,
                        MappableCommand::wclose,
                        "{name} 键应绑到 wclose（TOML 与 init.js 都要保留）"
                    );
                }
                other => panic!("{name} 键找不到: {other:?}"),
            }
        }
    }

    #[test]
    fn init_setup_overlays_theme_plugins_logging() {
        let mut cfg = Config::load_test(
            r#"
            theme = "base-theme"

            [plugins.base]
            flag = true

            [logging]
            max-size = 100
            "#,
        );
        cfg.apply_init_setup(&serde_json::json!({
            "theme": "init-theme",
            "plugins": {
                "demo": {
                    "enabled": true,
                    "nested": { "a": 1 },
                    "keys": { "q": "wclose" }
                }
            },
            "logging": { "max-size": 4096 }
        }))
        .unwrap();

        assert_eq!(
            cfg.theme,
            Some(theme::Config::Constant("init-theme".to_string())),
            "init.js 的 theme 覆盖 TOML"
        );
        assert_eq!(cfg.logging.max_size, 4096, "init.js 的 logging 覆盖 TOML");

        let plugins = cfg.plugins.as_ref().expect("plugins 表存在");
        assert_eq!(
            plugins
                .get("base")
                .and_then(|v| v.as_table())
                .and_then(|t| t.get("flag"))
                .and_then(|v| v.as_bool()),
            Some(true),
            "已有 [plugins.base] 要保留"
        );
        let demo = plugins
            .get("demo")
            .and_then(|v| v.as_table())
            .expect("init.js 新增 [plugins.demo]");
        assert_eq!(demo.get("enabled").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            demo.get("nested")
                .and_then(|v| v.as_table())
                .and_then(|t| t.get("a"))
                .and_then(|v| v.as_integer()),
            Some(1),
            "嵌套表按对象深合并"
        );
        assert!(
            demo.get("keys").is_none(),
            "setup.plugins 里的 keys 子表应被摘掉"
        );
        assert_eq!(
            cfg.key_scopes.get("demo"),
            Some(&vec![("q".to_string(), "wclose".to_string())]),
            "setup.plugins.<name>.keys 也要转成插件作用域键位"
        );
    }

    #[test]
    fn init_setup_collects_language_overlay_for_lang_loader() {
        let mut cfg = Config::load_test("");
        cfg.apply_init_setup(&serde_json::json!({
            "languages": {
                "rust": { "file-types": ["rs"] }
            },
            "language-servers": {
                "ra": { "command": "rust-analyzer" }
            },
            "grammars": {
                "rust": { "git": "https://example/rust", "rev": "abc" }
            },
            "use-grammars": { "only": ["rust"] }
        }))
        .unwrap();

        let setup = cfg
            .init_language_setup
            .as_ref()
            .expect("语言段要留给 main 构造 loader");
        assert_eq!(
            setup["languages"]["rust"]["file-types"][0].as_str(),
            Some("rs")
        );
        assert_eq!(
            setup["language-servers"]["ra"]["command"].as_str(),
            Some("rust-analyzer")
        );
        assert_eq!(setup["grammars"]["rust"]["rev"].as_str(), Some("abc"));
        assert_eq!(setup["use-grammars"]["only"][0].as_str(), Some("rust"));
    }

    #[test]
    fn init_setup_rejects_unknown_top_level_keys() {
        let mut cfg = Config::load_test("");
        let err = cfg
            .apply_init_setup(&serde_json::json!({
                "nope": 1,
                "editor": { "scrolloff": 5 }
            }))
            .unwrap_err();
        assert!(
            matches!(err, ConfigLoadError::InitSetup(ref msg) if msg.contains("nope")),
            "未知顶层键要明确报错并点名: {err:?}"
        );
        assert_eq!(
            cfg.editor.scrolloff,
            helix_view::editor::Config::default().scrolloff,
            "拒绝时不应半应用已知键"
        );
    }

    #[test]
    fn init_setup_accepts_icons_section() {
        let mut cfg = Config::load_test("");
        cfg.apply_init_setup(&serde_json::json!({
            "icons": { "theme": "default", "glyph_set": "ascii" }
        }))
        .unwrap();
        let setup = cfg.init_setup.as_ref().expect("init_setup 已保存");
        assert_eq!(setup["icons"]["theme"].as_str(), Some("default"));
        assert_eq!(setup["icons"]["glyph_set"].as_str(), Some("ascii"));
        assert_eq!(
            cfg.as_json()["icons"]["glyph_set"].as_str(),
            Some("ascii"),
            ":config-migrate 不应丢掉 icons"
        );
    }

    #[test]
    fn init_setup_rejects_non_object_and_bad_values() {
        let mut cfg = Config::load_test("");
        assert!(
            cfg.apply_init_setup(&serde_json::json!(42)).is_err(),
            "顶层不是对象 ⇒ 明确报错"
        );
        let err = cfg
            .apply_init_setup(&serde_json::json!({
                "editor": { "scrolloff": "not-a-number" }
            }))
            .unwrap_err();
        assert!(
            matches!(err, ConfigLoadError::InitSetup(ref msg) if msg.contains("editor")),
            "错误要指向 setup.editor: {err:?}"
        );
    }

    #[test]
    fn keys_debug_merges_onto_dap_keymap() {
        let cfg = Config::load_test(
            r#"
            [keys.debug]
            "x" = "dap_next"
            "#,
        );
        use helix_view::input::KeyEvent;
        let x: KeyEvent = "x".parse().unwrap();
        match cfg.keys_debug.search(&[x]) {
            Some(crate::keymap::KeyTrie::MappableCommand(cmd)) => {
                assert_eq!(*cmd, crate::commands::MappableCommand::dap_next);
            }
            other => panic!("[keys.debug] 的 x 应绑到 dap_next，实际 {other:?}"),
        }
        // 内置键仍在（合并而非替换）
        let n: KeyEvent = "n".parse().unwrap();
        assert!(matches!(
            cfg.keys_debug.search(&[n]),
            Some(crate::keymap::KeyTrie::MappableCommand(_))
        ));
    }

    #[test]
    fn logging_max_size_from_config_and_defaults() {
        // 不写 `[logging]` ⇒ 默认 10 MiB
        assert_eq!(
            Config::load_test("").logging.max_size,
            DEFAULT_LOG_MAX_SIZE,
            "没有 [logging] 时要有默认上限"
        );
        // 显式配置（kebab-case，与其它段一致）
        let cfg = Config::load_test(
            r#"
            [logging]
            max-size = 4096
            "#,
        );
        assert_eq!(cfg.logging.max_size, 4096);
        // 0 = 不限制（合法值，不能当成"没配"而回退默认）
        let cfg = Config::load_test(
            r#"
            [logging]
            max-size = 0
            "#,
        );
        assert_eq!(cfg.logging.max_size, 0, "0 要原样保留（= 不限制）");
        // 拼错的键要明确报错（deny-unknown-fields），而不是静默忽略
        assert!(
            toml::from_str::<ConfigRaw>("[logging]\nmax_sise = 1\n").is_err(),
            "拼错的键应报错"
        );
    }

    #[test]
    fn logging_section_is_global_only() {
        // workspace 的 `.helix/config.toml` 不该决定日志怎么存（与 workspace-trust 同理）
        let cfg = Config::load(
            Ok(&"[logging]\nmax-size = 111\n".to_owned()),
            Ok("[logging]\nmax-size = 999\n".to_owned()),
        )
        .unwrap();
        assert_eq!(cfg.logging.max_size, 111, "只认用户级 config");
    }

    /// `[plugins.<name>.keys]` → 作用域键位；`[keys.X]` 回到**解析期**严格校验。
    ///
    /// 三种形状各来一条：主作用域、辅助作用域（`keys.help` ⇒ scope `filetree.help`）、
    /// 以及拼错的 `[keys.nromal]` 必须**立刻**警告（不再等到插件加载后）。
    #[test]
    fn plugin_keys_tables_and_strict_keys_sections() {
        let cfg = Config::load_test(
            r#"
            [plugins.filetree]
            show_hidden = false

            [plugins.filetree.keys]
            "q" = "wclose"

            [plugins.filetree.keys.help]
            "esc" = "wclose"

            [keys.nromal]
            "x" = "dap_next"

            [keys.normal]
            "C-s" = "wclose"
            "#,
        );
        // ① 主作用域 + ② 辅助作用域
        assert!(
            cfg.key_scopes.contains_key("filetree"),
            "主作用域应在: {:?}",
            cfg.key_scopes.keys().collect::<Vec<_>>()
        );
        assert_eq!(
            cfg.key_scopes.get("filetree"),
            Some(&vec![("q".to_string(), "wclose".to_string())]),
            "键/命令原样保留（命令不在这里校验）"
        );
        assert!(
            cfg.key_scopes.contains_key("filetree.help"),
            "辅助作用域应在（scope 名 = 插件名.子名）: {:?} / warnings={:?}",
            cfg.key_scopes.keys().collect::<Vec<_>>(),
            cfg.warnings
        );
        // `keys` 子表已从插件配置里摘掉（否则 schema 校验会报"未声明"）
        let plugins = cfg.plugins.as_ref().expect("plugins 表还在");
        let ft = plugins.get("filetree").and_then(|v| v.as_table()).unwrap();
        assert!(!ft.contains_key("keys"), "keys 应被摘掉: {ft:?}");
        assert_eq!(
            ft.get("show_hidden").and_then(|v| v.as_bool()),
            Some(false),
            "其它配置键原样保留"
        );
        // ③ 拼错的 `[keys.X]` 解析期就警告
        assert!(
            cfg.warnings.iter().any(|w| w.contains("keys.nromal")),
            "拼错应在解析期可见: {:?}",
            cfg.warnings
        );
        // ④ 认领检查：这里没有插件加载，`filetree` 无人认领 ⇒ 启动后还会提醒一次
        let warnings = crate::commands::typed::apply_key_scope_overrides(None, &cfg);
        assert!(
            warnings.iter().any(|w| w.contains("plugins.filetree.keys")),
            "无人认领的作用域要提示新写法: {warnings:?}"
        );
    }

    /// 认领之后覆盖真的生效（`resolve` 返回命令），且不再有"无人认领"的提示
    #[test]
    fn claimed_plugin_keys_scope_applies() {
        let cfg = Config::load_test(
            r#"
            [plugins.demo.keys]
            "q" = "wclose"
            "#,
        );
        let host = helix_js::host::JsHost::new();
        let st = host.state();
        helix_js::keymap_scope::register(
            st,
            "demo",
            helix_js::keymap_scope::Scope {
                owner: Some("demo".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let warnings = crate::commands::typed::apply_key_scope_overrides(Some(&host), &cfg);
        assert!(
            !warnings.iter().any(|w| w.contains("plugins.demo.keys")),
            "已认领不该提示: {warnings:?}"
        );
        let key = helix_js::PluginKey {
            name: "q".into(),
            shift: false,
            ctrl: false,
            alt: false,
        };
        let hit =
            helix_js::keymap_scope::resolve(st, "demo", &helix_js::keymap_scope::KeyId::from(key))
                .expect("覆盖应命中");
        assert_eq!(hit.command.as_deref(), Some("wclose"), "{hit:?}");

        helix_js::keymap_scope::drop_owned(st, "demo");
        helix_js::keymap_scope::set_overrides(st, Default::default());
    }

    #[test]
    fn parsing_keymaps_config_file() {
        use crate::keymap;
        use helix_core::hashmap;
        use helix_view::document::Mode;

        let sample_keymaps = r#"
            [keys.insert]
            y = "move_line_down"
            S-C-a = "delete_selection"

            [keys.normal]
            A-F12 = "move_next_word_end"
        "#;

        let mut keys = keymap::default();
        merge_keys(
            &mut keys,
            hashmap! {
                Mode::Insert => keymap!({ "Insert mode"
                    "y" => move_line_down,
                    "S-C-a" => delete_selection,
                }),
                Mode::Normal => keymap!({ "Normal mode"
                    "A-F12" => move_next_word_end,
                }),
            },
        );

        let cfg = Config::load_test(sample_keymaps);
        assert_eq!(cfg.keys, keys);
    }

    #[test]
    fn keys_resolve_to_correct_defaults() {
        // From serde default
        let default_keys = Config::load_test("").keys;
        assert_eq!(default_keys, keymap::default());

        // From the Default trait
        let default_keys = Config::default().keys;
        assert_eq!(default_keys, keymap::default());
    }

    #[test]
    fn init_only_builds_config_and_ignores_legacy_sources() {
        let dir = tempfile::tempdir().unwrap();
        let init = dir.path().join("init.js");
        fs::write(&init, "helix.setup({ editor: { scrolloff: 9 } });").unwrap();

        let config = load_init_only(&init).unwrap().expect("init.js 存在");
        assert_eq!(config.editor.scrolloff, 9);
        assert!(config.init_setup.is_some());
        assert!(
            config.source_global.is_none() && config.source_workspace.is_none(),
            "init-only 路径不读取 legacy config.toml"
        );
    }

    #[test]
    fn no_init_file_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_init_only(&dir.path().join("init.js"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn missing_config_preserves_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");

        let err = read_global_config(&config).unwrap_err();
        match err {
            ConfigLoadError::Error(err) => {
                assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
            }
            other => panic!("应保留 NotFound，实际为 {other:?}"),
        }
    }
}

#[cfg(test)]
mod config_parse_tests {
    use super::*;

    fn load(cfg: &str) -> Config {
        Config::load(Ok(&cfg.to_owned()), Err(ConfigLoadError::default())).unwrap()
    }

    fn load_two(global: &str, workspace: &str) -> Config {
        Config::load(Ok(&global.to_owned()), Ok(workspace.to_owned())).unwrap()
    }

    /// **插件命令在配置解析期还不存在** —— 这里正是那个坑的回归锁：
    /// 早先 `[plugins.x.keys]` 用 `KeyTrie` 解析，`:filetree-find` 会被判成
    /// "No TypableCommand" 并让**整段**作用域被丢掉（连合法的宏条目一起丢）。
    #[test]
    fn plugin_commands_are_not_validated_at_parse_time() {
        let cfg = load(
            r#"
            [plugins.filetree.keys]
            "C-s" = ":filetree-find"
            "C-y" = "@:filetree-find<ret>"
            "#,
        );
        assert!(
            cfg.warnings.is_empty(),
            "解析期不该因为'插件命令未注册'报警: {:?}",
            cfg.warnings
        );
        assert_eq!(
            cfg.key_scopes.get("filetree"),
            Some(&vec![
                ("C-s".to_string(), ":filetree-find".to_string()),
                ("C-y".to_string(), "@:filetree-find<ret>".to_string()),
            ]),
            "两条都该原样保留"
        );
    }

    /// 键名写错 / 多键序列 / 值不是字符串 ⇒ 解析期就警告（这些**不需要**插件在场就能判）
    #[test]
    fn bad_key_names_warn_at_parse_time() {
        let cfg = load(
            r#"
            [plugins.demo.keys]
            "<esc>" = ":wclose"
            "gg" = ":wclose"
            "x" = 42
            "q" = "wclose"
            "#,
        );
        let w = cfg.warnings.join(" | ");
        assert!(w.contains("<esc>"), "`<esc>` 这种 nvim 写法应被点出来: {w}");
        assert!(w.contains("gg"), "多键序列应被点出来: {w}");
        assert!(w.contains("42"), "值不是字符串应被点出来: {w}");
        assert_eq!(
            cfg.key_scopes.get("demo"),
            Some(&vec![("q".to_string(), "wclose".to_string())]),
            "合法的只剩 q: {:?}",
            cfg.key_scopes.get("demo")
        );
    }

    #[test]
    fn config_explain_reports_value_and_init_source() {
        let mut cfg = load(
            r#"
            theme = "onedark"
            [editor]
            scrolloff = 3
            "#,
        );

        let before = cfg.explain_path("editor.scrolloff").unwrap();
        assert!(before.contains('3'), "应显示最终值: {before}");
        assert!(
            before.contains("source: 全局 config.toml"),
            "用户级 config.toml 应标为全局来源: {before}"
        );

        cfg.apply_init_setup(&serde_json::json!({
            "editor": { "scrolloff": 9 },
            "theme": "dracula"
        }))
        .unwrap();

        let after = cfg.explain_path("editor.scrolloff").unwrap();
        assert!(after.contains('9'), "init.js 覆盖后应显示 9: {after}");
        assert!(
            after.contains("source: init.js"),
            "应标出来源是 init.js: {after}"
        );
        assert!(cfg.explain_path("theme").unwrap().contains("dracula"));
        assert!(cfg.explain_path("languages.rust").is_err());
        assert!(cfg.explain_path("nope").is_err());
    }

    #[test]
    fn config_explain_distinguishes_workspace_and_global() {
        let cfg = load_two(
            r#"
            theme = "onedark"
            [editor]
            scrolloff = 3
            [logging]
            max-size = 123
            "#,
            r#"
            [editor]
            scrolloff = 7
            [logging]
            max-size = 999
            "#,
        );

        let workspace = cfg.explain_path("editor.scrolloff").unwrap();
        assert!(workspace.contains('7'), "workspace 值生效: {workspace}");
        assert!(
            workspace.contains("source: 受信任 workspace .helix/config.toml"),
            "应标 workspace 来源: {workspace}"
        );

        let global = cfg.explain_path("theme").unwrap();
        assert!(
            global.contains("source: 全局 config.toml"),
            "workspace 没写 theme 时回落到全局: {global}"
        );

        let logging = cfg.explain_path("logging.max-size").unwrap();
        assert!(logging.contains("123"), "logging 只认全局: {logging}");
        assert!(
            logging.contains("source: 全局 config.toml"),
            "workspace 的 logging 不应生效: {logging}"
        );
    }

    #[test]
    fn config_explain_handles_workspace_plugin_replacement() {
        let cfg = load_two(
            r#"
            [plugins.foo]
            a = 1
            "#,
            r#"
            [plugins.bar]
            b = 2
            "#,
        );

        let workspace = cfg.explain_path("plugins.bar.b").unwrap();
        assert!(
            workspace.contains("source: 受信任 workspace .helix/config.toml"),
            "workspace 插件配置应标 workspace: {workspace}"
        );

        // `local.plugins.or(global.plugins)` 是整段替换：workspace 有 [plugins] 后，
        // 全局的 foo 不再存在于最终配置里。
        assert!(
            cfg.plugins
                .as_ref()
                .is_some_and(|plugins| plugins.get("foo").is_none() && plugins.get("bar").is_some()),
            "workspace [plugins] 应整段替换全局: {:?}",
            cfg.plugins
        );
        assert!(cfg.explain_path("plugins.foo.a").is_err());
    }

    #[test]
    fn config_explain_default_source() {
        let cfg = Config::default();
        let text = cfg.explain_path("editor.scrolloff").unwrap();
        assert!(
            text.contains("source: 内置默认"),
            "没有配置文件时应标内置默认: {text}"
        );
    }

    #[test]
    fn config_migrate_write_creates_and_backs_up_init_js() {
        let cfg = load(
            r#"
            [editor]
            scrolloff = 3
            "#,
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("init.js");

        let first = cfg.write_migration_script_to(&path).unwrap();
        assert!(first.backup.is_none(), "首次写入不需要备份");
        let content = fs::read_to_string(&path).unwrap();
        assert!(
            content.contains("helix.setup("),
            "应写入迁移脚本: {content}"
        );

        let old = "// old config\nhelix.start(() => {});\n";
        fs::write(&path, old).unwrap();
        let second = cfg.write_migration_script_to(&path).unwrap();
        let backup = second.backup.expect("已有 init.js 时必须备份");
        assert_eq!(fs::read_to_string(&backup).unwrap(), old);
        assert!(fs::read_to_string(&path).unwrap().contains("helix.setup("));
    }

    #[test]
    fn config_migrate_emits_setup_script() {
        let mut cfg = load(
            r#"
            theme = "onedark"
            [editor]
            scrolloff = 3
            "#,
        );
        cfg.apply_init_setup(&serde_json::json!({
            "editor": { "scrolloff": 9 }
        }))
        .unwrap();

        let script = cfg.migration_script().unwrap();
        assert!(script.starts_with("// Generated by :config-migrate"));
        assert!(script.contains("helix.setup("));
        assert!(
            script.contains("\"scrolloff\": 9"),
            "导出的是最终生效值: {script}"
        );
        assert!(
            script.contains("languages / grammar still live in languages.toml"),
            "要明确说明 languages 尚未迁移: {script}"
        );

        // 导出的 keys 结构必须还能被 Config 自己解析回去，否则迁移脚本不可用。
        let keys = cfg.as_json()["keys"].clone();
        let parsed: KeysConfig =
            serde_json::from_value(keys).expect("migrate 导出的 keys 应可被 KeysConfig 重新解析");
        assert!(
            parsed.0.contains_key(&Mode::Normal),
            "默认 normal 键表应被导出: {parsed:?}"
        );
    }

    #[test]
    fn option_sources_json_uses_canonical_js_labels() {
        let mut cfg = Config::load(
            Ok(&"[editor]\nmouse = false\n".to_owned()),
            Err(ConfigLoadError::default()),
        )
        .unwrap();
        cfg.apply_init_setup(&serde_json::json!({
            "editor": { "scrolloff": 9 }
        }))
        .unwrap();
        let sources: serde_json::Value = serde_json::from_str(&cfg.option_sources_json()).unwrap();
        assert_eq!(sources["editor.mouse"], "config.toml");
        assert_eq!(sources["editor.scrolloff"], "init.js setup");
        assert_eq!(
            sources["editor.text-width"], "defaults",
            "untouched nested/default option must be defaults: {sources}"
        );
    }

    #[test]
    fn option_schemas_expose_type_default_and_startup() {
        let cfg = Config::default();
        let schemas: serde_json::Value = serde_json::from_str(&cfg.option_schemas_json()).unwrap();
        assert_eq!(schemas["editor.scrolloff"]["type"], "number");
        assert_eq!(schemas["editor.scrolloff"]["default"], cfg.editor.scrolloff);
        assert_eq!(schemas["editor.scrolloff"]["startup"], false);
        assert_eq!(
            schemas["editor.workspace-trust.prompt"]["startup"], true,
            "workspace trust must be resolvable before workspace config loads"
        );
        assert_eq!(
            schemas["editor.soft-wrap.enable"]["type"], "boolean",
            "nested editor options are flattened by dot path"
        );
    }

    #[test]
    fn origin_label_distinguishes_setup_legacy_and_defaults() {
        assert_eq!(Config::default().origin_label(), "defaults");
        let mut legacy = load("theme = \"onedark\"\n");
        assert_eq!(legacy.origin_label(), "config.toml");
        legacy.mark_legacy_toml();
        assert!(
            legacy
                .warnings
                .iter()
                .any(|warning| warning.contains("config-migrate write")),
            "legacy load must warn about migration: {:?}",
            legacy.warnings
        );
        let before = legacy.warnings.len();
        legacy.mark_legacy_toml();
        assert_eq!(legacy.warnings.len(), before, "warning is deduplicated");
        legacy
            .apply_init_setup(&serde_json::json!({"editor": {"scrolloff": 9}}))
            .unwrap();
        assert_eq!(legacy.origin_label(), "init.js setup");
    }
}
