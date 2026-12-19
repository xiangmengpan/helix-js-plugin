//! 诊断标记图标 API：JS 侧 `helix.set_diagnostic_icons` → 覆盖集，helix-term 同步到 gutter 渲染。
//! 统一图标映射也在这个文件（`IconSet` + `runtime/icons/*.toml`）。

use std::collections::HashMap;
use std::path::PathBuf;

use boa_engine::{Context, JsString, JsValue};
use serde::Deserialize;

/// 旧隐式入口（测试用）。
#[cfg(test)]
fn with_icons<T>(f: impl FnOnce(&crate::host::HostState) -> T) -> T {
    crate::host::with_host_ref_or_init(|h| f(h))
}

/// 设置诊断标记图标：{ error?, warning?, info?, hint? }（非字符串/空串忽略；整体替换）。
pub(crate) fn js_set_diagnostic_icons(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.set_diagnostic_icons";
    let obj = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .as_object()
        .ok_or_else(|| {
            crate::js_err(format!(
                "{api}: expected an object of {{ error, warning, info, hint }}"
            ))
        })?;
    let mut map = HashMap::new();
    for key in ["error", "warning", "info", "hint"] {
        if let Ok(v) = obj.get(JsString::from(key), ctx) {
            if v.is_string() {
                if let Ok(s) = v.try_js_into::<String>(ctx) {
                    if !s.is_empty() {
                        map.insert(key.to_string(), s);
                    }
                }
            }
        }
    }
    *crate::host::host_state(ctx).diagnostic_icons.borrow_mut() = map;
    Ok(JsValue::undefined())
}

/// 显式会话版本：取走当前诊断图标集。
pub fn take_diagnostic_icons_in(st: &crate::host::HostState) -> HashMap<String, String> {
    std::mem::take(&mut *st.diagnostic_icons.borrow_mut())
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn take_diagnostic_icons() -> HashMap<String, String> {
    with_icons(take_diagnostic_icons_in)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_icons_roundtrip() {
        crate::init();
        // 空表默认
        assert!(take_diagnostic_icons().is_empty());

        // set 后 take 拿到完整映射；非字符串/空串忽略
        crate::load_script(
            r##"
            helix.set_diagnostic_icons({
                error: "\uf00d",
                warning: "\uf12a",
                info: "\uf129",
                hint: 42,          // 非字符串忽略
                unknown: "x",      // 未知键忽略
            });
            "##,
        )
        .unwrap();
        let icons = take_diagnostic_icons();
        assert_eq!(icons.get("error").map(String::as_str), Some("\u{f00d}"));
        assert_eq!(icons.get("warning").map(String::as_str), Some("\u{f12a}"));
        assert_eq!(icons.get("info").map(String::as_str), Some("\u{f129}"));
        assert_eq!(icons.len(), 3, "非字符串与未知键应忽略: {icons:?}");

        // take 后清空（幂等）
        assert!(take_diagnostic_icons().is_empty(), "take 取走后应为空");

        // 缺参/非对象 → JS 报错
        assert!(crate::load_script(r#"helix.set_diagnostic_icons("x");"#).is_err());
    }
}

// ═══════════════════════════════════════════════════════════════
// 图标表 —— **核心单一来源**(由脚本从 plugins/lib/icons.js 的 ICONS 表迁移而来)
//
// 原先这张表在 JS 侧(253 行)。问题是:图标是"看外观的东西"却硬编码在插件里
// (用户改不了、升级被覆盖),而且"字体不支持怎么降级"的策略**被每个消费方各写一遍**。
//
// 注:上面的 `DIAGNOSTIC_ICONS`(JS 经 `helix.set_diagnostic_icons` 设置的覆盖集,
// `take_diagnostic_icons` 一次性取走)是**给 gutter 用的另一条通道**,与本文件的
// "默认诊断字形"职责不同,故不合并 —— 合并会产生"取走后默认表也空了"的隐蔽 bug。
// ═══════════════════════════════════════════════════════════════

static FILE_ICONS: &[(&str, char)] = &[
    ("", '\u{f016}'),
    ("rs", '\u{e7a8}'),
    ("js", '\u{e74e}'),
    ("mjs", '\u{e74e}'),
    ("cjs", '\u{e74e}'),
    ("ts", '\u{e628}'),
    ("tsx", '\u{e7ba}'),
    ("jsx", '\u{e7ba}'),
    ("json", '\u{e60b}'),
    ("toml", '\u{e615}'),
    ("yaml", '\u{e615}'),
    ("yml", '\u{e615}'),
    ("md", '\u{f48a}'),
    ("markdown", '\u{f48a}'),
    ("py", '\u{e606}'),
    ("c", '\u{e61e}'),
    ("h", '\u{f0fd}'),
    ("cpp", '\u{e61d}'),
    ("cc", '\u{e61d}'),
    ("hpp", '\u{f0fd}'),
    ("go", '\u{e626}'),
    ("java", '\u{e204}'),
    ("rb", '\u{e739}'),
    ("php", '\u{e73d}'),
    ("html", '\u{f13b}'),
    ("htm", '\u{f13b}'),
    ("css", '\u{e749}'),
    ("scss", '\u{e603}'),
    ("sass", '\u{e603}'),
    ("less", '\u{e758}'),
    ("sh", '\u{f489}'),
    ("bash", '\u{f489}'),
    ("zsh", '\u{f489}'),
    ("fish", '\u{f489}'),
    ("sql", '\u{f1c0}'),
    ("lua", '\u{e620}'),
    ("swift", '\u{e755}'),
    ("kt", '\u{e634}'),
    ("kts", '\u{e634}'),
    ("scala", '\u{e737}'),
    ("dart", '\u{e798}'),
    ("r", '\u{f25d}'),
    ("ex", '\u{e62d}'),
    ("exs", '\u{e62d}'),
    ("erl", '\u{e7b1}'),
    ("hs", '\u{e777}'),
    ("clj", '\u{e768}'),
    ("elm", '\u{e62c}'),
    ("zig", '\u{e6a9}'),
    ("vue", '\u{fd42}'),
    ("svelte", '\u{e697}'),
    ("sol", '\u{e73c}'),
    ("txt", '\u{f15c}'),
    ("log", '\u{f18d}'),
    ("pdf", '\u{f1c1}'),
    ("doc", '\u{f1c2}'),
    ("docx", '\u{f1c2}'),
    ("xls", '\u{f1c3}'),
    ("ppt", '\u{f1c4}'),
    ("zip", '\u{f410}'),
    ("tar", '\u{f410}'),
    ("gz", '\u{f410}'),
    ("rar", '\u{f410}'),
    ("7z", '\u{f410}'),
    ("png", '\u{f1c5}'),
    ("jpg", '\u{f1c5}'),
    ("jpeg", '\u{f1c5}'),
    ("gif", '\u{f1c5}'),
    ("svg", '\u{f1c5}'),
    ("ico", '\u{f1c5}'),
    ("webp", '\u{f1c5}'),
    ("mp3", '\u{f001}'),
    ("wav", '\u{f001}'),
    ("flac", '\u{f001}'),
    ("ogg", '\u{f001}'),
    ("mp4", '\u{f03d}'),
    ("avi", '\u{f03d}'),
    ("mkv", '\u{f03d}'),
    ("mov", '\u{f03d}'),
    ("exe", '\u{f17d}'),
    ("dll", '\u{f17d}'),
    ("deb", '\u{f306}'),
    ("rpm", '\u{f306}'),
    ("lock", '\u{f023}'),
    ("conf", '\u{e615}'),
    ("ini", '\u{e615}'),
    ("env", '\u{f462}'),
];

static SPECIAL_ICONS: &[(&str, char)] = &[
    ("readme", '\u{f48a}'),
    ("makefile", '\u{f489}'),
    ("cmakelists.txt", '\u{e615}'),
    ("dockerfile", '\u{f308}'),
    ("justfile", '\u{e615}'),
    ("license", '\u{f718}'),
    ("licence", '\u{f718}'),
    (".gitignore", '\u{f1d3}'),
    (".gitattributes", '\u{f1d3}'),
    (".gitmodules", '\u{f1d3}'),
    ("package.json", '\u{e718}'),
    ("cargo.toml", '\u{e7a8}'),
    ("go.mod", '\u{e626}'),
    ("pyproject.toml", '\u{e606}'),
    ("requirements.txt", '\u{e606}'),
    ("config.toml", '\u{e615}'),
    ("init.js", '\u{e74e}'),
];

static DIR_ICONS: &[(&str, char)] = &[("closed", '\u{f07b}'), ("open", '\u{f07c}')];

static MODE_ICONS: &[(&str, char)] = &[
    ("normal", '\u{f04b}'),
    ("insert", '\u{f040}'),
    ("select", '\u{f0ca}'),
];

static DIAGNOSTIC_GLYPHS: &[(&str, char)] = &[
    ("error", '\u{f00d}'),
    ("warning", '\u{f12a}'),
    ("info", '\u{f129}'),
    ("hint", '\u{f0eb}'),
];

static GIT_ICONS: &[(&str, char)] = &[
    ("M", '\u{f403}'),
    ("A", '\u{f402}'),
    ("D", '\u{f41a}'),
    ("R", '\u{f417}'),
    ("C", '\u{f419}'),
    ("U", '\u{f404}'),
    ("??", '\u{f404}'),
];

/// 系统/进程开销图标（statusline 的 `cpu` / `mem` 段用）。
///
/// 为何进核心而不是插件：图标是外观，字形与"字体不支持怎么降级"都应该只有一份
/// （同 FILE/DIR/MODE 三组的理由）。nerd font 关掉时 `icon_sys` 返回**空串** ⇒
/// 调用方自然退回纯文字。
/// 字形只取 **Font Awesome 4 段**(f000–f2ff):那是所有 nerd font 变体都带的区段。
/// 反例:`\u{f538}`(md-memory)在 Material Design 段,字体没带 MDI 就是豆腐块 —— 实测踩过。
static SYS_ICONS: &[(&str, char)] = &[("cpu", '\u{f2db}'), ("mem", '\u{f1c0}')];

static COMPLETION_ICONS: &[(&str, char)] = &[
    ("1", '\u{f031}'),
    ("2", '\u{ea8c}'),
    ("3", '\u{f121}'),
    ("4", '\u{eb5b}'),
    ("5", '\u{eb5f}'),
    ("6", '\u{ea88}'),
    ("7", '\u{eb5b}'),
    ("8", '\u{eb61}'),
    ("9", '\u{ea8b}'),
    ("10", '\u{eb65}'),
    ("11", '\u{ea90}'),
    ("12", '\u{ea8f}'),
    ("13", '\u{ea95}'),
    ("14", '\u{eb62}'),
    ("15", '\u{eb66}'),
    ("16", '\u{eb5c}'),
    ("17", '\u{eb60}'),
    ("18", '\u{eb36}'),
    ("19", '\u{f07b}'),
    ("20", '\u{eb5e}'),
    ("21", '\u{eb5d}'),
    ("22", '\u{ea91}'),
    ("23", '\u{ea86}'),
    ("24", '\u{eb64}'),
    ("25", '\u{ea92}'),
];

/// 当前字形集：nerd / ascii / none。
#[derive(Clone, Copy, PartialEq, Eq)]
enum GlyphSet {
    Nerd,
    Ascii,
    None,
}

fn glyph_set_in(st: &crate::host::HostState) -> GlyphSet {
    match st.icons_glyph_set.get() {
        1 => GlyphSet::Ascii,
        2 => GlyphSet::None,
        _ => GlyphSet::Nerd,
    }
}

/// 兼容旧 API：`helix.icons.enabled(bool)`。false = ASCII 降级（不是“完全无图标”）。
pub fn set_icons_enabled_in(st: &crate::host::HostState, on: bool) {
    let _ = set_glyph_set_in(st, if on { "nerd" } else { "ascii" });
}

pub fn icons_enabled_in(st: &crate::host::HostState) -> bool {
    glyph_set_in(st) == GlyphSet::Nerd
}

/// `helix.icons.glyph_set("nerd" | "ascii" | "none")` / `setup.icons.glyph_set`。
pub fn set_glyph_set_in(st: &crate::host::HostState, name: &str) -> Result<(), String> {
    let v = match name {
        "nerd" => 0,
        "ascii" => 1,
        "none" => 2,
        other => return Err(format!("未知 glyph_set {other:?}（支持 nerd/ascii/none）")),
    };
    if st.icons_glyph_set.get() != v {
        st.icons_glyph_set.set(v);
        crate::state::bump_theme_revision_in(st);
    }
    Ok(())
}

pub fn glyph_set_name_in(st: &crate::host::HostState) -> &'static str {
    match glyph_set_in(st) {
        GlyphSet::Nerd => "nerd",
        GlyphSet::Ascii => "ascii",
        GlyphSet::None => "none",
    }
}

// ── 图标主题（可数据化覆盖）──────────────────────────────────────

#[derive(Default, Clone)]
pub(crate) struct IconSet {
    files: HashMap<String, String>,
    special: HashMap<String, String>,
    dirs: HashMap<String, String>,
    modes: HashMap<String, String>,
    diagnostic: HashMap<String, String>,
    git: HashMap<String, String>,
    sys: HashMap<String, String>,
    completion: HashMap<String, String>,
}

/// `runtime/icons/<name>.toml` 的结构。所有段可选；未写的键继承编译默认。
#[derive(Deserialize, Default)]
struct ThemeFile {
    #[serde(default)]
    files: HashMap<String, String>,
    #[serde(default)]
    special: HashMap<String, String>,
    #[serde(default)]
    dirs: HashMap<String, String>,
    #[serde(default)]
    modes: HashMap<String, String>,
    #[serde(default)]
    diagnostic: HashMap<String, String>,
    #[serde(default)]
    git: HashMap<String, String>,
    #[serde(default)]
    sys: HashMap<String, String>,
    #[serde(default)]
    completion: HashMap<String, String>,
}

fn fill(map: &mut HashMap<String, String>, table: &[(&str, char)]) {
    for (k, v) in table {
        map.insert((*k).to_string(), v.to_string());
    }
}

pub(crate) fn build_default_set() -> IconSet {
    let mut s = IconSet::default();
    fill(&mut s.files, FILE_ICONS);
    fill(&mut s.special, SPECIAL_ICONS);
    fill(&mut s.dirs, DIR_ICONS);
    fill(&mut s.modes, MODE_ICONS);
    fill(&mut s.diagnostic, DIAGNOSTIC_GLYPHS);
    fill(&mut s.git, GIT_ICONS);
    fill(&mut s.sys, SYS_ICONS);
    fill(&mut s.completion, COMPLETION_ICONS);
    s
}

fn with_active_in<T>(st: &crate::host::HostState, f: impl FnOnce(&IconSet) -> T) -> T {
    let active = st.icons_active_set.borrow();
    if let Some(set) = active.as_ref() {
        return f(set);
    }
    drop(active);
    let default = st.icons_default_set.borrow();
    f(default.as_ref().expect("default icon set initialized"))
}

/// 设置主题搜索目录。顺序 = **高 → 低优先级**（与 `runtime_dirs` / `themes` 一致，先命中先用）。
pub fn set_icons_dirs_in(st: &crate::host::HostState, dirs: Vec<PathBuf>) {
    *st.icons_dirs.borrow_mut() = dirs;
}

fn theme_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
fn parse_theme(text: &str) -> Result<IconSet, String> {
    with_icons(|h| parse_theme_in(h, text))
}

fn parse_theme_in(st: &crate::host::HostState, text: &str) -> Result<IconSet, String> {
    let t: ThemeFile = toml::from_str(text).map_err(|e| format!("解析图标主题失败: {e}"))?;
    let mut s = st
        .icons_default_set
        .borrow()
        .as_ref()
        .expect("default icon set initialized")
        .clone();
    s.files.extend(t.files);
    s.special.extend(t.special);
    s.dirs.extend(t.dirs);
    s.modes.extend(t.modes);
    s.diagnostic.extend(t.diagnostic);
    s.git.extend(t.git);
    s.sys.extend(t.sys);
    s.completion.extend(t.completion);
    Ok(s)
}

/// 载入 `runtime/icons/<name>.toml`（用户层覆盖内置层）。
/// `name == "default"` 且文件不存在时回退编译默认，不算错误。
pub fn load_theme_in(st: &crate::host::HostState, name: &str) -> Result<(), String> {
    let name = if name.trim().is_empty() {
        "default"
    } else {
        name.trim()
    };
    if !theme_name_ok(name) {
        return Err(format!("非法的图标主题名 {name:?}（只允许字母/数字/_/-）"));
    }

    // 目录顺序 = 高 → 低；先命中先用（与 themes 一致）。
    let mut chosen: Option<PathBuf> = None;
    {
        let dirs = st.icons_dirs.borrow();
        for dir in dirs.iter() {
            let p = dir.join(format!("{name}.toml"));
            if p.is_file() {
                chosen = Some(p);
                break;
            }
        }
    }

    let set = match chosen {
        Some(path) => {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("读图标主题 {}: {e}", path.display()))?;
            parse_theme_in(st, &text)?
        }
        None if name == "default" => st
            .icons_default_set
            .borrow()
            .as_ref()
            .expect("default icon set initialized")
            .clone(),
        None => {
            return Err(format!(
                "图标主题 '{name}' 不存在（查找目录里没有 {name}.toml）"
            ))
        }
    };

    *st.icons_active_set.borrow_mut() = Some(set);
    crate::state::bump_theme_revision_in(st);
    Ok(())
}

/// 应用 `helix.setup` 里的图标配置；兼容旧的 `plugins.icons.nerd_font`。
pub fn apply_setup_in(
    st: &crate::host::HostState,
    setup: Option<&serde_json::Value>,
) -> Result<(), String> {
    let icons = setup.and_then(|s| s.get("icons"));
    let theme = icons
        .and_then(|v| v.get("theme"))
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let mut glyph = icons
        .and_then(|v| v.get("glyph_set"))
        .and_then(|v| v.as_str())
        .map(str::to_string);

    if glyph.is_none() {
        if let Some(false) = setup
            .and_then(|s| s.get("plugins"))
            .and_then(|p| p.get("icons"))
            .and_then(|i| i.get("nerd_font"))
            .and_then(|v| v.as_bool())
        {
            glyph = Some("ascii".to_string());
        }
    }

    let loaded = load_theme_in(st, theme);
    if loaded.is_err() && theme != "default" {
        let _ = load_theme_in(st, "default");
    }
    set_glyph_set_in(st, glyph.as_deref().unwrap_or("nerd"))?;
    loaded
}

#[cfg(test)]
pub(crate) fn reset_icons_for_test() {
    with_icons(|h| {
        *h.icons_active_set.borrow_mut() = None;
        h.icons_dirs.borrow_mut().clear();
        h.icons_glyph_set.set(0);
    });
}

fn file_name_lower(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase()
}

/// 文件类型图标。优先级：
/// **特殊文件名(special) → 扩展名 → 默认项(files[""])**。
pub fn icon_file_in(st: &crate::host::HostState, path: &str) -> String {
    if glyph_set_in(st) != GlyphSet::Nerd {
        return String::new();
    }
    with_active_in(st, |s| {
        let name = file_name_lower(path);
        if let Some(v) = s.special.get(&name) {
            return v.clone();
        }
        let ext = if name.contains('.') {
            name.rsplit('.').next().unwrap_or("")
        } else {
            ""
        };
        s.files
            .get(ext)
            .or_else(|| s.files.get(""))
            .cloned()
            .unwrap_or_default()
    })
}

/// 目录图标。ASCII 模式用 `▸`/`▾`；none 模式返回空。
pub fn icon_dir_in(st: &crate::host::HostState, expanded: bool) -> String {
    let ascii = if expanded { "▾" } else { "▸" };
    match glyph_set_in(st) {
        GlyphSet::Nerd => with_active_in(st, |s| {
            s.dirs
                .get(if expanded { "open" } else { "closed" })
                .cloned()
                .unwrap_or_else(|| ascii.to_string())
        }),
        GlyphSet::Ascii => ascii.to_string(),
        GlyphSet::None => String::new(),
    }
}

macro_rules! icon_lookup_fn {
    ($fname:ident, $field:ident, $doc:literal) => {
        #[doc = $doc]
        pub fn $fname(st: &crate::host::HostState, key: &str) -> String {
            if glyph_set_in(st) != GlyphSet::Nerd {
                return String::new();
            }
            with_active_in(st, |s| s.$field.get(key).cloned().unwrap_or_default())
        }
    };
}

icon_lookup_fn!(icon_mode_in, modes, "模式图标(normal/insert/select)");
icon_lookup_fn!(icon_git_in, git, "git 状态标记");
icon_lookup_fn!(icon_completion_in, completion, "补全类型图标(LSP kind)");
icon_lookup_fn!(
    icon_sys_in,
    sys,
    "系统/进程开销图标(cpu/mem);字体不支持时返回空串"
);

/// 诊断标记的**默认**字形(与上面的 JS 覆盖集是两条通道)
pub fn icon_diagnostic_in(st: &crate::host::HostState, key: &str) -> String {
    if glyph_set_in(st) != GlyphSet::Nerd {
        return String::new();
    }
    with_active_in(st, |s| s.diagnostic.get(key).cloned().unwrap_or_default())
}

// ── 旧隐式入口（测试用）──────────────────────────────────────────

/// 旧隐式入口（测试用）：文件类型图标。
#[cfg(test)]
pub fn icon_file(path: &str) -> String {
    with_icons(|h| icon_file_in(h, path))
}

/// 旧隐式入口（测试用）：目录图标。
#[cfg(test)]
pub fn icon_dir(expanded: bool) -> String {
    with_icons(|h| icon_dir_in(h, expanded))
}

/// 旧隐式入口（测试用）：模式图标。
#[cfg(test)]
pub fn icon_mode(key: &str) -> String {
    with_icons(|h| icon_mode_in(h, key))
}

/// 旧隐式入口（测试用）：git 状态图标。
#[cfg(test)]
pub fn icon_git(key: &str) -> String {
    with_icons(|h| icon_git_in(h, key))
}

/// 旧隐式入口（测试用）：补全类型图标。
#[cfg(test)]
pub fn icon_completion(key: &str) -> String {
    with_icons(|h| icon_completion_in(h, key))
}

/// 旧隐式入口（测试用）：系统/进程开销图标。
#[cfg(test)]
pub fn icon_sys(key: &str) -> String {
    with_icons(|h| icon_sys_in(h, key))
}

/// 旧隐式入口（测试用）：诊断标记默认字形。
#[cfg(test)]
pub fn icon_diagnostic(key: &str) -> String {
    with_icons(|h| icon_diagnostic_in(h, key))
}

/// 旧隐式入口（测试用）：`helix.icons.enabled(bool)`。
#[cfg(test)]
pub fn set_icons_enabled(on: bool) {
    with_icons(|h| set_icons_enabled_in(h, on));
}

/// 旧隐式入口（测试用）：图标是否启用。
#[cfg(test)]
pub fn icons_enabled() -> bool {
    with_icons(icons_enabled_in)
}

/// 旧隐式入口（测试用）：设置字形集。
#[cfg(test)]
pub fn set_glyph_set(name: &str) -> Result<(), String> {
    with_icons(|h| set_glyph_set_in(h, name))
}

/// 旧隐式入口（测试用）：当前字形集名。
#[cfg(test)]
pub fn glyph_set_name() -> &'static str {
    with_icons(glyph_set_name_in)
}

/// 旧隐式入口（测试用）：设置主题搜索目录。
#[cfg(test)]
pub fn set_icons_dirs(dirs: Vec<PathBuf>) {
    with_icons(|h| set_icons_dirs_in(h, dirs));
}

/// 旧隐式入口（测试用）：载入图标主题。
#[cfg(test)]
pub fn load_theme(name: &str) -> Result<(), String> {
    with_icons(|h| load_theme_in(h, name))
}

/// 旧隐式入口（测试用）：应用 setup 图标配置。
#[cfg(test)]
pub fn apply_setup(setup: Option<&serde_json::Value>) -> Result<(), String> {
    with_icons(|h| apply_setup_in(h, setup))
}

// ── JS 绑定(直接返回值,不走 UiRequest:图标是核心数据,无需往返)──

fn icon_str_fn(
    args: &[JsValue],
    ctx: &mut Context,
    f: impl FnOnce(&crate::host::HostState, &str) -> String,
) -> boa_engine::JsResult<JsValue> {
    let k: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let st = crate::host::host_state(ctx);
    Ok(JsValue::from(JsString::from(f(st, &k))))
}

pub(crate) fn js_icons_file(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    icon_str_fn(args, ctx, icon_file_in)
}
pub(crate) fn js_icons_mode(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    icon_str_fn(args, ctx, icon_mode_in)
}
pub(crate) fn js_icons_diagnostic(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    icon_str_fn(args, ctx, icon_diagnostic_in)
}
pub(crate) fn js_icons_git(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    icon_str_fn(args, ctx, icon_git_in)
}
pub(crate) fn js_icons_sys(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    icon_str_fn(args, ctx, icon_sys_in)
}
pub(crate) fn js_icons_completion(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    icon_str_fn(args, ctx, icon_completion_in)
}
pub(crate) fn js_icons_dir(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let expanded: bool = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let st = crate::host::host_state(ctx);
    Ok(JsValue::from(JsString::from(icon_dir_in(st, expanded))))
}
/// `helix.icons.enabled(bool?)` —— 无参时**返回**当前状态(便于插件自检)
pub(crate) fn js_icons_enabled(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    if let Some(v) = args.first().filter(|v| !v.is_undefined()) {
        let on: bool = v.try_js_into(ctx)?;
        set_icons_enabled_in(crate::host::host_state(ctx), on);
    }
    Ok(JsValue::from(icons_enabled_in(crate::host::host_state(
        ctx,
    ))))
}

pub fn native_fns() -> Vec<(&'static str, boa_engine::NativeFunction, usize)> {
    vec![
        (
            "file",
            boa_engine::NativeFunction::from_fn_ptr(js_icons_file),
            1,
        ),
        (
            "dir",
            boa_engine::NativeFunction::from_fn_ptr(js_icons_dir),
            1,
        ),
        (
            "mode",
            boa_engine::NativeFunction::from_fn_ptr(js_icons_mode),
            1,
        ),
        (
            "diagnostic",
            boa_engine::NativeFunction::from_fn_ptr(js_icons_diagnostic),
            1,
        ),
        (
            "git",
            boa_engine::NativeFunction::from_fn_ptr(js_icons_git),
            1,
        ),
        (
            "sys",
            boa_engine::NativeFunction::from_fn_ptr(js_icons_sys),
            1,
        ),
        (
            "completion",
            boa_engine::NativeFunction::from_fn_ptr(js_icons_completion),
            1,
        ),
        (
            "enabled",
            boa_engine::NativeFunction::from_fn_ptr(js_icons_enabled),
            1,
        ),
    ]
}

#[cfg(test)]
mod table_tests {
    use super::*;

    /// 表非空且计数与源表一致(防"生成脚本解析失败留下不完整表"—— 实测踩过:
    /// 第一版正则只认裸键名,**漏掉了所有带引号的键**(special 组整组 + file 组的 "7z" 等))
    #[test]
    fn icon_tables_are_populated() {
        assert_eq!(FILE_ICONS.len(), 87, "file 组条目数");
        assert_eq!(SPECIAL_ICONS.len(), 17, "special 组条目数");
        assert_eq!(DIR_ICONS.len(), 2, "dir 组条目数");
        assert_eq!(MODE_ICONS.len(), 3, "mode 组条目数");
        assert_eq!(DIAGNOSTIC_GLYPHS.len(), 4, "diagnostic 组条目数");
        assert_eq!(GIT_ICONS.len(), 7, "git 组条目数");
        assert_eq!(SYS_ICONS.len(), 2, "sys 组条目数(cpu/mem)");
        assert_eq!(icon_sys("cpu"), "\u{f2db}".to_string(), "cpu 图标");
        assert_eq!(icon_sys("mem"), "\u{f1c0}".to_string(), "mem 图标");
        assert_eq!(icon_sys("nope"), "", "未知键 ⇒ 空串(调用方退回纯文字)");
        assert_eq!(COMPLETION_ICONS.len(), 25, "completion 组条目数");
        assert_eq!(
            icon_file("src/main.rs"),
            "\u{e7a8}".to_string(),
            "rust 图标"
        );
        assert_eq!(
            icon_file("a/b/App.tsx"),
            "\u{e7ba}".to_string(),
            "取最后一段扩展名"
        );
        // 特殊文件名优先于扩展名(与原 JS 实现一致)
        assert_eq!(
            icon_file(".gitignore"),
            "\u{f1d3}".to_string(),
            "special 组命中"
        );
        assert_eq!(
            icon_file("MAKEFILE"),
            "\u{f489}".to_string(),
            "special 按小写查"
        );
        assert_eq!(
            icon_file("README"),
            "\u{f48a}".to_string(),
            "readme 在 special 里"
        );
        // 无扩展名 / 未知扩展名 → 回退到 `file[""]` 默认项(源表第 102 行确实有)
        assert_eq!(
            icon_file("noext"),
            "\u{f016}".to_string(),
            "无扩展名 → 默认文件图标"
        );
        assert_eq!(
            icon_file("a.zzz-unknown"),
            "\u{f016}".to_string(),
            "未知扩展名也回退到默认"
        );
        assert_eq!(icon_mode("normal"), "\u{f04b}".to_string());
    }

    /// 降级策略**只有一处**:关掉后除目录外一律空串,目录用 ▸/▾
    #[test]
    fn disabled_falls_back_in_one_place() {
        set_icons_enabled(false);
        assert_eq!(icon_file("a.rs"), "", "关闭后不显示文件图标");
        assert_eq!(icon_mode("normal"), "");
        assert_eq!(icon_dir(false), "▸", "目录用 ASCII 回退");
        assert_eq!(icon_dir(true), "▾");
        set_icons_enabled(true);
        assert_eq!(
            icon_dir(false),
            "\u{f07b}".to_string(),
            "恢复后回到 nerd font"
        );
        assert_eq!(icon_dir(true), "\u{f07c}".to_string());
    }

    /// `helix.icons.*` 直接返回(不走 UiRequest)
    #[test]
    fn js_icons_namespace_returns_values() {
        crate::init();
        crate::load_script(
            r##"
            helix.echo("f:" + helix.icons.file("x.py"));
            helix.echo("m:" + helix.icons.mode("insert"));
            helix.echo("d:" + helix.icons.dir(true));
            helix.echo("on:" + helix.icons.enabled());
            helix.icons.enabled(false);
            helix.echo("off:" + helix.icons.file("x.py"));
            helix.echo("dir:" + helix.icons.dir(false));
            helix.icons.enabled(true);
            "##,
        )
        .unwrap();
        let msgs = crate::take_messages();
        assert_eq!(msgs[0], "f:\u{e606}".to_string());
        assert_eq!(msgs[1], "m:\u{f040}".to_string());
        assert_eq!(msgs[2], "d:\u{f07c}".to_string());
        assert_eq!(msgs[3], "on:true");
        assert_eq!(msgs[4], "off:", "关闭后文件图标为空");
        assert_eq!(msgs[5], "dir:▸");
    }

    /// B 方案：默认表数据化到 `runtime/icons/default.toml`，但两边必须一致。
    #[test]
    fn default_theme_file_matches_compiled_tables() {
        let text = include_str!("../../runtime/icons/default.toml");
        let set = parse_theme(text).unwrap();
        assert_eq!(set.files.len(), FILE_ICONS.len(), "files 条目数");
        assert_eq!(set.special.len(), SPECIAL_ICONS.len(), "special 条目数");
        assert_eq!(set.dirs.len(), DIR_ICONS.len(), "dirs 条目数");
        assert_eq!(set.modes.len(), MODE_ICONS.len(), "modes 条目数");
        assert_eq!(set.diagnostic.len(), DIAGNOSTIC_GLYPHS.len(), "diagnostic");
        assert_eq!(set.git.len(), GIT_ICONS.len(), "git 条目数");
        assert_eq!(set.sys.len(), SYS_ICONS.len(), "sys 条目数");
        assert_eq!(set.completion.len(), COMPLETION_ICONS.len(), "completion");
        assert_eq!(set.files.get("rs").map(String::as_str), Some("\u{e7a8}"));
        assert_eq!(
            set.special.get(".gitignore").map(String::as_str),
            Some("\u{f1d3}")
        );
    }

    /// 用户主题只覆盖写到的键；glyph_set 控制降级。
    #[test]
    fn theme_overrides_and_glyph_sets() {
        let _guard = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reset_icons_for_test();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("custom.toml"), "[files]\nrs = \"R\"\n").unwrap();
        set_icons_dirs(vec![dir.path().to_path_buf()]);
        load_theme("custom").unwrap();
        assert_eq!(icon_file("a.rs"), "R", "主题覆盖 rs");
        assert_eq!(icon_file("a.py"), "\u{e606}", "未写的键继承默认");
        set_glyph_set("ascii").unwrap();
        assert_eq!(icon_file("a.rs"), "", "ascii 不显示文件图标");
        assert_eq!(icon_dir(false), "▸", "ascii 目录回退");
        set_glyph_set("none").unwrap();
        assert_eq!(icon_dir(false), "", "none 连目录图标也不显示");
        reset_icons_for_test();
    }
}
