//! 隐藏内容描述符的跨重启持久化。
//!
//! 这里**只存描述符**（provider / kind / title），不存 live `ContentId`、
//! pty、终端屏幕或面板内部状态。恢复时由 `C-w c` 菜单调用 provider 命令，
//! 创建一份全新的内容；等价于用户重新执行 `:filetree` / `:hterm`。
//!
//! 设计取舍：
//! - 只有能对应到已注册 provider（且 provider 有命令）的内容才写盘；
//!   buffer/editor/picker 永远不写（buffer 的生死由 bufferline/`:bc` 管理）。
//! - 按 provider 去重：同一个 provider 的多个隐藏实例只保留第一个描述符。
//! - 写盘是 best-effort：任何 IO/序列化错误只记 warn，不影响编辑器主流程。
//! - 空状态删除文件，避免留下“已经没有隐藏内容”的陈旧描述符。

use std::collections::{BTreeMap, HashSet};
use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use helix_js::content_api::ContentProviderInfo;
use serde::{Deserialize, Serialize};

/// 当前描述符文件版本。v1 是单 session 平表；v2 按 session 分组，避免多开互相覆盖。
pub const STATE_VERSION: u32 = 2;

/// 一个隐藏内容的恢复入口。只含展示与命令路由所需字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenContentDescriptor {
    /// provider id（不是 ContentId，也不是插件 owner）。
    pub provider: String,
    /// 内容类别字符串（terminal / panel / custom）。仅用于菜单展示。
    pub kind: String,
    /// 上次隐藏时的标题。仅用于菜单展示，不保证恢复后一致。
    pub title: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct HiddenContentState {
    version: u32,
    /// session id -> 该 session 当前隐藏的描述符。
    #[serde(default)]
    sessions: BTreeMap<String, Vec<HiddenContentDescriptor>>,
}

/// 本进程的 session id：pid + 毫秒时间 + 进程内序号，避免同毫秒多实例。
pub fn new_session_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!(
        "{}-{}-{}",
        std::process::id(),
        millis,
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// 状态文件路径：`<data_dir>/hidden-content.json`。
pub fn state_path() -> PathBuf {
    helix_loader::data_dir().join("hidden-content.json")
}

/// 从默认路径读取所有 session 的并集；文件不存在、损坏或版本不认识都返回空表。
pub fn load() -> Vec<HiddenContentDescriptor> {
    load_from(&state_path())
}

/// 从指定路径读取所有 session 的并集。错误只记 warn。
pub fn load_from(path: &Path) -> Vec<HiddenContentDescriptor> {
    let state = read_state(path);
    let mut entries = Vec::new();
    for session_entries in state.sessions.into_values() {
        entries.extend(session_entries);
    }
    dedupe(entries)
}

/// 写默认路径；错误只记 warn。
pub fn save(session: &str, entries: &[HiddenContentDescriptor], touched: &HashSet<String>) {
    if let Err(err) = save_to(&state_path(), session, entries, touched) {
        log::warn!("hidden-content: 写状态失败: {err}");
    }
}

/// 更新指定 session 的条目，并删除 `touched` 里已被本会话消费的 provider。
/// 原子写 + 文件锁；空状态删除文件。
pub fn save_to(
    path: &Path,
    session: &str,
    entries: &[HiddenContentDescriptor],
    touched: &HashSet<String>,
) -> io::Result<()> {
    with_lock(path, || {
        let mut state = read_state(path);
        for providers in state.sessions.values_mut() {
            providers.retain(|entry| !touched.contains(&entry.provider));
        }
        state.sessions.retain(|_, entries| !entries.is_empty());
        let entries = dedupe(entries.iter().cloned());
        if entries.is_empty() {
            state.sessions.remove(session);
        } else {
            state.sessions.insert(session.to_string(), entries);
        }
        write_state(path, &state)
    })
}

/// 插件卸载后清掉不再有已注册 provider/命令的描述符。
///
/// 只读回状态文件再过滤，不触碰 live 内容；live 隐藏内容会在下一次 hide/show
/// 变更点重新写入。integration 构建不写真实 data dir。
pub fn prune_missing_providers(providers: &[ContentProviderInfo]) {
    #[cfg(feature = "integration")]
    {
        let _ = providers;
    }
    #[cfg(not(feature = "integration"))]
    {
        let path = state_path();
        if let Err(err) = with_lock(&path, || {
            let mut state = read_state(&path);
            for entries in state.sessions.values_mut() {
                entries
                    .retain(|descriptor| provider_for_descriptor(descriptor, providers).is_some());
            }
            state.sessions.retain(|_, entries| !entries.is_empty());
            write_state(&path, &state)
        }) {
            log::warn!("hidden-content: 清理失效 provider 失败: {err}");
        }
    }
}

fn read_state(path: &Path) -> HiddenContentState {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return HiddenContentState::default(),
        Err(err) => {
            log::warn!("hidden-content: 读 {} 失败: {err}", path.display());
            return HiddenContentState::default();
        }
    };
    let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(err) => {
            log::warn!(
                "hidden-content: 解析 {} 失败，忽略（按空表处理）: {err}",
                path.display()
            );
            return HiddenContentState::default();
        }
    };
    let version = value.get("version").and_then(|v| v.as_u64()).unwrap_or(0);
    match version {
        2 => match serde_json::from_value::<HiddenContentState>(value) {
            Ok(state) if state.version == STATE_VERSION => state,
            Ok(_) => HiddenContentState::default(),
            Err(err) => {
                log::warn!("hidden-content: v2 结构无效，忽略: {err}");
                HiddenContentState::default()
            }
        },
        1 => {
            // 兼容刚发布的 v1：把平表当作 legacy session。
            let entries: Vec<HiddenContentDescriptor> = value
                .get("entries")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let mut state = HiddenContentState {
                version: STATE_VERSION,
                sessions: BTreeMap::new(),
            };
            let entries = dedupe(entries);
            if !entries.is_empty() {
                state.sessions.insert("legacy".to_string(), entries);
            }
            state
        }
        other => {
            log::warn!(
                "hidden-content: 未知版本 {}（期望 {}），忽略 {}",
                other,
                STATE_VERSION,
                path.display()
            );
            HiddenContentState::default()
        }
    }
}

fn write_state(path: &Path, state: &HiddenContentState) -> io::Result<()> {
    if state.sessions.is_empty() {
        return match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut state = HiddenContentState {
        version: STATE_VERSION,
        sessions: state.sessions.clone(),
    };
    for entries in state.sessions.values_mut() {
        *entries = dedupe(std::mem::take(entries));
    }
    let text = serde_json::to_string_pretty(&state).map_err(io::Error::other)?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            // Windows 上 rename 不能覆盖已有文件：删掉旧文件再试一次。
            if path.exists() {
                std::fs::remove_file(path)?;
                if let Err(err) = std::fs::rename(&tmp, path) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err);
                }
                Ok(())
            } else {
                let _ = std::fs::remove_file(&tmp);
                Err(rename_err)
            }
        }
    }
}

/// 单文件读改写用短锁串行化；进程崩溃留下的锁超过 10s 视为陈旧。
fn with_lock<T>(path: &Path, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let lock = path.with_extension("lock");
    if let Some(dir) = lock.parent() {
        std::fs::create_dir_all(dir)?;
    }
    for _ in 0..100 {
        match OpenOptions::new().write(true).create_new(true).open(&lock) {
            Ok(_) => {
                let result = f();
                let _ = std::fs::remove_file(&lock);
                return result;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                let stale = std::fs::metadata(&lock)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|mtime| mtime.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(10));
                if stale {
                    let _ = std::fs::remove_file(&lock);
                    continue;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::other("hidden-content: 获取状态锁超时"))
}

/// 按 provider 去重，保留第一次出现的描述符（输入顺序通常是 ContentId 顺序）。
pub fn dedupe(
    entries: impl IntoIterator<Item = HiddenContentDescriptor>,
) -> Vec<HiddenContentDescriptor> {
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .filter(|entry| {
            !entry.provider.trim().is_empty()
                && !entry.kind.trim().is_empty()
                && seen.insert(entry.provider.clone())
        })
        .collect()
}

/// 为一个内容挑选可恢复的 provider。
///
/// 只有同时满足以下条件才返回描述符：
/// - 内容有插件 `owner`（核心内容 `None`，不持久化）；
/// - 存在命令非空的 provider，其 id 或 owner 与内容 owner 匹配；
/// - provider 的 kind 与内容 kind 一致（`custom` provider 可匹配任意内容 kind）。
///
/// `buffer` / `editor` / `picker` 不参与持久化：它们没有 provider 恢复入口，
/// 而且 buffer 的 canonical 状态在 bufferline / Document，不在这里。
pub fn descriptor_for_content(
    owner: Option<&str>,
    kind: &str,
    title: &str,
    providers: &[ContentProviderInfo],
) -> Option<HiddenContentDescriptor> {
    if !matches!(kind, "terminal" | "panel" | "custom") {
        return None;
    }
    let provider = provider_for_content(owner, kind, providers)?;
    Some(HiddenContentDescriptor {
        provider: provider.id.clone(),
        kind: kind.to_string(),
        title: title.to_string(),
    })
}

/// 内容 owner + kind → provider。用于保存描述符和标记“用户已打开/关闭该 provider”。
pub fn provider_for_content<'a>(
    owner: Option<&str>,
    kind: &str,
    providers: &'a [ContentProviderInfo],
) -> Option<&'a ContentProviderInfo> {
    let owner = owner?;
    // 同一插件可能注册多个同 owner 的 provider：kind 已过滤；若仍有多个，
    // 取第一个即可（描述符按 provider 去重，顺序在隐藏内容列表中稳定）。
    providers.iter().find(|provider| {
        !provider.command.trim().is_empty()
            && (provider.id == owner || provider.owner.as_deref() == Some(owner))
            && (provider.kind == kind || provider.kind == "custom")
    })
}

/// 描述符 → 当前仍注册、仍有命令的 provider。启动加载时用它跳过失效项。
pub fn provider_for_descriptor<'a>(
    descriptor: &HiddenContentDescriptor,
    providers: &'a [ContentProviderInfo],
) -> Option<&'a ContentProviderInfo> {
    providers.iter().find(|provider| {
        !provider.command.trim().is_empty()
            && (provider.id == descriptor.provider
                || provider.owner.as_deref() == Some(descriptor.provider.as_str()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(provider: &str, kind: &str, title: &str) -> HiddenContentDescriptor {
        HiddenContentDescriptor {
            provider: provider.into(),
            kind: kind.into(),
            title: title.into(),
        }
    }

    fn provider(id: &str, kind: &str, command: &str, owner: Option<&str>) -> ContentProviderInfo {
        ContentProviderInfo {
            id: id.into(),
            title: id.into(),
            kind: kind.into(),
            default_key: None,
            command: command.into(),
            owner: owner.map(str::to_string),
        }
    }

    #[test]
    fn save_load_roundtrip_dedupes_by_provider() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hidden-content.json");
        let entries = vec![
            descriptor("terminal", "terminal", "zsh"),
            descriptor("terminal", "terminal", "bash"),
            descriptor("filetree", "panel", "文件树"),
        ];
        save_to(&path, "test", &entries, &HashSet::new()).unwrap();

        let loaded = load_from(&path);
        assert_eq!(
            loaded,
            vec![
                descriptor("terminal", "terminal", "zsh"),
                descriptor("filetree", "panel", "文件树"),
            ],
            "同一 provider 只保留第一个描述符"
        );
    }

    #[test]
    fn empty_state_removes_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hidden-content.json");
        save_to(
            &path,
            "test",
            &[descriptor("terminal", "terminal", "zsh")],
            &HashSet::new(),
        )
        .unwrap();
        assert!(path.exists());
        save_to(&path, "test", &[], &HashSet::new()).unwrap();
        assert!(!path.exists(), "空状态应删除文件，而不是留空表");
    }

    #[test]
    fn corrupt_or_unknown_version_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hidden-content.json");

        std::fs::write(&path, "{not json").unwrap();
        assert!(load_from(&path).is_empty());

        std::fs::write(&path, r#"{"version":99,"sessions":{}}"#).unwrap();
        assert!(load_from(&path).is_empty(), "未知版本不恢复");
    }

    #[test]
    fn descriptor_requires_owner_provider_and_command() {
        let providers = vec![
            provider("terminal", "terminal", "hterm", Some("terminal")),
            provider("filetree", "panel", "filetree", Some("filetree")),
            provider("dead", "panel", "", Some("dead")),
            provider("core", "panel", "core-cmd", None),
        ];

        assert_eq!(
            descriptor_for_content(Some("terminal"), "terminal", "zsh", &providers),
            Some(descriptor("terminal", "terminal", "zsh"))
        );
        assert_eq!(
            descriptor_for_content(Some("filetree"), "panel", "panel 1", &providers),
            Some(descriptor("filetree", "panel", "panel 1"))
        );
        assert!(descriptor_for_content(None, "terminal", "zsh", &providers).is_none());
        assert!(descriptor_for_content(Some("unknown"), "panel", "x", &providers).is_none());
        assert!(
            descriptor_for_content(Some("dead"), "panel", "x", &providers).is_none(),
            "没有命令的 provider 不可恢复"
        );
        assert!(
            descriptor_for_content(Some("terminal"), "buffer", "file.rs", &providers).is_none(),
            "buffer 永不持久化"
        );
        assert!(
            descriptor_for_content(Some("terminal"), "panel", "mismatch", &providers).is_none(),
            "owner 匹配但 kind 不符时不应误配"
        );
    }

    #[test]
    fn sessions_merge_and_touch_removes_from_all() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hidden-content.json");
        let terminal = descriptor("terminal", "terminal", "zsh");
        let filetree = descriptor("filetree", "panel", "文件树");
        save_to(&path, "a", &[terminal.clone()], &HashSet::new()).unwrap();
        save_to(&path, "b", &[filetree.clone()], &HashSet::new()).unwrap();
        assert_eq!(load_from(&path), vec![terminal.clone(), filetree.clone()]);

        let touched = HashSet::from(["terminal".to_string()]);
        save_to(&path, "a", &[], &touched).unwrap();
        assert_eq!(
            load_from(&path),
            vec![filetree],
            "一个 session 消费后应从所有分组移除"
        );
    }

    #[test]
    fn v1_flat_state_is_loaded_as_legacy_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hidden-content.json");
        std::fs::write(
            &path,
            r#"{"version":1,"entries":[{"provider":"terminal","kind":"terminal","title":"zsh"}]}"#,
        )
        .unwrap();
        assert_eq!(
            load_from(&path),
            vec![descriptor("terminal", "terminal", "zsh")]
        );
    }

    #[test]
    fn concurrent_session_writes_do_not_clobber_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hidden-content.json");
        let path_a = path.clone();
        let path_b = path.clone();
        let terminal = descriptor("terminal", "terminal", "zsh");
        let filetree = descriptor("filetree", "panel", "文件树");
        let a = std::thread::spawn(move || {
            for _ in 0..20 {
                save_to(
                    &path_a,
                    "a",
                    std::slice::from_ref(&terminal),
                    &HashSet::new(),
                )
                .unwrap();
            }
        });
        let b = std::thread::spawn(move || {
            for _ in 0..20 {
                save_to(
                    &path_b,
                    "b",
                    std::slice::from_ref(&filetree),
                    &HashSet::new(),
                )
                .unwrap();
            }
        });
        a.join().unwrap();
        b.join().unwrap();
        let loaded = load_from(&path);
        assert!(loaded.contains(&descriptor("terminal", "terminal", "zsh")));
        assert!(loaded.contains(&descriptor("filetree", "panel", "文件树")));
    }

    #[test]
    fn descriptor_lookup_skips_missing_provider() {
        let providers = vec![provider("terminal", "terminal", "hterm", Some("terminal"))];
        assert!(
            provider_for_descriptor(&descriptor("terminal", "terminal", "zsh"), &providers)
                .is_some()
        );
        assert!(
            provider_for_descriptor(&descriptor("filetree", "panel", "文件树"), &providers)
                .is_none()
        );
    }
}
