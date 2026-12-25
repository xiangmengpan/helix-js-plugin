pub mod default;
pub mod macros;

pub use crate::commands::MappableCommand;
pub use default::default;

use arc_swap::{ArcSwap, Guard};
use helix_view::{document::Mode, info::Info, input::KeyEvent};
use indexmap::IndexMap;
use macros::key;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap},
    ops::{Deref, DerefMut},
    sync::Arc,
};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct KeyTrieNode {
    /// A label for keys coming under this node, like "Goto mode"
    #[serde(skip)]
    name: String,
    #[serde(flatten)]
    map: IndexMap<KeyEvent, KeyTrie>,
    #[serde(skip)]
    pub is_sticky: bool,
}

impl KeyTrieNode {
    pub fn new(name: &str, map: IndexMap<KeyEvent, KeyTrie>) -> Self {
        Self {
            name: name.to_string(),
            map,
            is_sticky: false,
        }
    }

    /// 前缀节点的说明（如 `Goto` / `Window`）；`:keys` 用它补回分组标签。
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Merge another Node in. Leaves and subnodes from the other node replace
    /// corresponding keyevent in self, except when both other and self have
    /// subnodes for same key. In that case the merge is recursive.
    pub fn merge(&mut self, mut other: Self) {
        for (key, trie) in std::mem::take(&mut other.map) {
            if let Some(KeyTrie::Node(node)) = self.map.get_mut(&key) {
                if let KeyTrie::Node(other_node) = trie {
                    node.merge(other_node);
                    continue;
                }
            }
            self.map.insert(key, trie);
        }
    }

    pub fn infobox(&self) -> Info {
        Info::new(self.name.clone(), &self.entries())
    }

    /// 前缀提示:优先 JS keymap hint 模板。
    ///
    /// `None` = **不画**（两种来源：JS 显式 `{hide: true}`；或当前模式没有键位条目）。
    /// 无回调/回调返回 null ⇒ 内置 Info（英文 doc 兜底）。
    pub fn hint_info(
        &self,
        st: Option<&helix_js::host::HostState>,
        editor: &helix_view::Editor,
    ) -> Option<Info> {
        match keymap_hint_for_pairs(editor, st, &self.name, &self.entries()) {
            Some(helix_js::KeymapHint::Hide) => None,
            Some(helix_js::KeymapHint::Text { text, position }) => {
                let width = text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as u16;
                let height = text.lines().count() as u16;
                let mut info = Info {
                    title: Cow::Owned(self.name.clone()),
                    text,
                    width: width.saturating_add(2),
                    height,
                    position: Default::default(),
                };
                info.position = hint_position(&position);
                Some(info)
            }
            None => Some(self.infobox()),
        }
    }

    /// 键位条目：(键组合, 说明)——JS keymap 提示(keymap hint 模板)与内置 Info 共用数据
    pub fn entries(&self) -> Vec<(String, String)> {
        let mut body: Vec<(BTreeSet<KeyEvent>, &str)> = Vec::with_capacity(self.len());
        for (&key, trie) in self.iter() {
            let desc = match trie {
                KeyTrie::MappableCommand(cmd) => {
                    if cmd.name() == "no_op" {
                        continue;
                    }
                    let doc = cmd.doc();
                    if doc.trim().is_empty() {
                        cmd.name()
                    } else {
                        doc
                    }
                }
                KeyTrie::Node(n) => {
                    if n.name.trim().is_empty() {
                        "[prefix]"
                    } else {
                        &n.name
                    }
                }
                KeyTrie::Sequence(_) => "[Multiple commands]",
            };
            match body.iter().position(|(_, d)| d == &desc) {
                Some(pos) => {
                    body[pos].0.insert(key);
                }
                None => body.push((BTreeSet::from([key]), desc)),
            }
        }

        body.into_iter()
            .map(|(events, desc)| {
                let events = events.iter().map(ToString::to_string).collect::<Vec<_>>();
                (events.join(", "), desc.to_string())
            })
            .collect()
    }
}

/// Resolve a keymap prefix hint from the in-process host hook when present,
/// otherwise from a protocol runtime that advertised a keymap hint hook.
pub(crate) fn resolve_keymap_hint(
    editor: &helix_view::Editor,
    st: Option<&helix_js::host::HostState>,
    title: &str,
    mode: Option<&str>,
    prefix: Option<&str>,
    entries: &[helix_js::KeymapHintEntry],
) -> Option<helix_js::KeymapHint> {
    // Keymap hints are resolved at key-event boundaries (never in paint) and
    // feed `editor.autoinfo` immediately; keep that path synchronous while the
    // worker/runtime caches still avoid repeat evaluation.
    if let Some(st) = st {
        if helix_js::keymap_hint_registered_in(st) {
            return helix_js::keymap_hint_ctx_in(st, title, mode, prefix, entries);
        }
    }
    crate::plugin_protocol::with_protocol_plugins(editor, |plugins| {
        plugins.query_keymap_hint(
            title,
            mode,
            prefix,
            entries,
            st,
            std::time::Duration::from_millis(250),
        )
    })
}

pub(crate) fn keymap_hint_for_pairs(
    editor: &helix_view::Editor,
    st: Option<&helix_js::host::HostState>,
    title: &str,
    entries: &[(String, String)],
) -> Option<helix_js::KeymapHint> {
    let entries: Vec<helix_js::KeymapHintEntry> = entries
        .iter()
        .map(|(keys, doc)| helix_js::KeymapHintEntry {
            keys: keys.clone(),
            doc: doc.clone(),
            command: None,
            owner: None,
            kind: "command",
        })
        .collect();
    resolve_keymap_hint(editor, st, title, None, None, &entries)
}

/// JS 位置字符串 → InfoPosition(未知值回退右下角)
pub fn hint_position(pos: &str) -> helix_view::info::InfoPosition {
    match pos {
        "bottom-left" => helix_view::info::InfoPosition::BottomLeft,
        "top-right" => helix_view::info::InfoPosition::TopRight,
        "top-left" => helix_view::info::InfoPosition::TopLeft,
        "center" => helix_view::info::InfoPosition::Center,
        "hintline" => helix_view::info::InfoPosition::HintLine,
        _ => helix_view::info::InfoPosition::BottomRight,
    }
}

impl PartialEq for KeyTrieNode {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}

impl Deref for KeyTrieNode {
    type Target = IndexMap<KeyEvent, KeyTrie>;

    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl DerefMut for KeyTrieNode {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.map
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum KeyTrie {
    MappableCommand(MappableCommand),
    Sequence(Vec<MappableCommand>),
    Node(KeyTrieNode),
}

impl<'de> Deserialize<'de> for KeyTrie {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(KeyTrieVisitor)
    }
}

struct KeyTrieVisitor;

impl<'de> serde::de::Visitor<'de> for KeyTrieVisitor {
    type Value = KeyTrie;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "a command, list of commands, or sub-keymap")
    }

    fn visit_str<E>(self, command: &str) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        command
            .parse::<MappableCommand>()
            .map(KeyTrie::MappableCommand)
            .map_err(E::custom)
    }

    fn visit_seq<S>(self, mut seq: S) -> Result<Self::Value, S::Error>
    where
        S: serde::de::SeqAccess<'de>,
    {
        let mut commands = Vec::new();
        while let Some(command) = seq.next_element::<String>()? {
            commands.push(
                command
                    .parse::<MappableCommand>()
                    .map_err(serde::de::Error::custom)?,
            )
        }

        // Prevent macro keybindings from being used in command sequences.
        // This is meant to be a temporary restriction pending a larger
        // refactor of how command sequences are executed.
        if commands
            .iter()
            .any(|cmd| matches!(cmd, MappableCommand::Macro { .. }))
        {
            return Err(serde::de::Error::custom(
                "macro keybindings may not be used in command sequences",
            ));
        }

        Ok(KeyTrie::Sequence(commands))
    }

    fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
    where
        M: serde::de::MapAccess<'de>,
    {
        let mut mapping = IndexMap::new();
        while let Some((key, value)) = map.next_entry::<KeyEvent, KeyTrie>()? {
            mapping.insert(key, value);
        }
        Ok(KeyTrie::Node(KeyTrieNode::new("", mapping)))
    }
}

fn mappable_config_string(command: &MappableCommand) -> String {
    match command {
        MappableCommand::Typable { name, args, .. } if !args.is_empty() => {
            format!(":{name} {args}")
        }
        MappableCommand::Typable { name, .. } => format!(":{name}"),
        MappableCommand::Macro { name, .. } => name.clone(),
        MappableCommand::Static { name, .. } => (*name).to_string(),
    }
}

impl KeyTrie {
    /// 转成 `config.toml` / `init.js` 的键位表 JSON 形状。
    ///
    /// 节点递归成对象；叶子是命令字符串；Sequence 是命令字符串数组。
    /// 只用于 `:config-migrate` 这类“把当前键位导出成配置”的场景。
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            KeyTrie::MappableCommand(command) => {
                serde_json::Value::String(mappable_config_string(command))
            }
            KeyTrie::Sequence(commands) => serde_json::Value::Array(
                commands
                    .iter()
                    .map(|command| serde_json::Value::String(mappable_config_string(command)))
                    .collect(),
            ),
            KeyTrie::Node(node) => {
                let mut map = serde_json::Map::new();
                for (key, trie) in &node.map {
                    // 配置文件用 `KeyEvent::Display`（backspace / C-w / space），
                    // 不是展示用的 `<backspace>` 形式。
                    map.insert(key.to_string(), trie.to_json());
                }
                serde_json::Value::Object(map)
            }
        }
    }

    pub fn reverse_map(&self) -> ReverseKeymap {
        /// 取一个叶节点的名字（命令名 / 宏名）。
        fn node_cmd_name(node: &KeyTrie) -> String {
            match node {
                KeyTrie::MappableCommand(cmd) => cmd.name().to_string(),
                _ => String::new(),
            }
        }
        // recursively visit all nodes in keymap
        fn map_node(cmd_map: &mut ReverseKeymap, node: &KeyTrie, keys: &mut Vec<KeyEvent>) {
            match node {
                // 宏（`@:cmd<ret>` 这种）也要进反查表：插件命令通常这么绑，
                // 早先整类跳过 ⇒ 命令面板里插件命令的"绑定"列永远是空的。
                KeyTrie::MappableCommand(MappableCommand::Macro { .. }) => {
                    let name = node_cmd_name(node);
                    cmd_map.entry(name).or_default().push(keys.clone())
                }
                KeyTrie::MappableCommand(cmd) => {
                    let name = cmd.name();
                    if name != "no_op" {
                        cmd_map.entry(name.into()).or_default().push(keys.clone())
                    }
                }
                KeyTrie::Node(next) => {
                    for (key, trie) in &next.map {
                        keys.push(*key);
                        map_node(cmd_map, trie, keys);
                        keys.pop();
                    }
                }
                KeyTrie::Sequence(_) => {}
            };
        }

        let mut res = HashMap::new();
        map_node(&mut res, self, &mut Vec::new());
        res
    }

    pub fn node(&self) -> Option<&KeyTrieNode> {
        match *self {
            KeyTrie::Node(ref node) => Some(node),
            KeyTrie::MappableCommand(_) | KeyTrie::Sequence(_) => None,
        }
    }

    pub fn node_mut(&mut self) -> Option<&mut KeyTrieNode> {
        match *self {
            KeyTrie::Node(ref mut node) => Some(node),
            KeyTrie::MappableCommand(_) | KeyTrie::Sequence(_) => None,
        }
    }

    /// Merge another KeyTrie in, assuming that this KeyTrie and the other
    /// are both Nodes. Panics otherwise.
    pub fn merge_nodes(&mut self, mut other: Self) {
        let node = std::mem::take(other.node_mut().unwrap());
        self.node_mut().unwrap().merge(node);
    }

    /// Descend a trie following the given path of keys
    pub fn search(&self, keys: &[KeyEvent]) -> Option<&KeyTrie> {
        let mut trie = self;
        for key in keys {
            trie = match trie {
                KeyTrie::Node(map) => map.get(key),
                // leaf encountered while keys left to process
                KeyTrie::MappableCommand(_) | KeyTrie::Sequence(_) => None,
            }?
        }
        Some(trie)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum KeymapResult {
    /// Needs more keys to execute a command. Contains valid keys for next keystroke.
    Pending(KeyTrieNode),
    Matched(MappableCommand),
    /// Matched a sequence of commands to execute.
    MatchedSequence(Vec<MappableCommand>),
    /// Key was not found in the root keymap
    NotFound,
    /// Key is invalid in combination with previous keys. Contains keys leading upto
    /// and including current (invalid) key.
    Cancelled(Vec<KeyEvent>),
}

/// A map of command names to keybinds that will execute the command.
pub type ReverseKeymap = HashMap<String, Vec<Vec<KeyEvent>>>;

pub struct Keymaps {
    /// 具体 ArcSwap：既能 load（按键查询）也能 store（插件键位注入）。
    /// ponytail: 启动快照——config-reload 不再热更新键位（需重启才能重载插件绑定）。
    pub map: ArcSwap<HashMap<Mode, KeyTrie>>,
    /// Stores pending keys waiting for the next key. This is relative to a
    /// sticky node if one is in use.
    state: Vec<KeyEvent>,
    /// Stores the sticky node if one is activated.
    pub sticky: Option<KeyTrieNode>,
    /// **插件绑定的属主**：完整键序列 → 插件名。
    ///
    /// 用途：`:keys` 里给每条绑定标来源（"这个键现在是插件的"），以及覆盖检测时
    /// 说清"被谁抢了"。与 `helix-js` 的 `keymap_owners`（按 `(mode, 原始键串)` 记、
    /// 只服务 `:plugin-unload` 的解绑）是两份数据：这里要的是**解析后**的键序列。
    owners: std::sync::Mutex<HashMap<(Mode, Vec<KeyEvent>), String>>,
    /// `filetype:<语言>` 局部键位（A3）。值是该作用域下每个 mode 的 trie。
    local_filetype: std::sync::Mutex<HashMap<String, HashMap<Mode, KeyTrie>>>,
    /// `buffer:<path>` / `buffer:#<id>` 局部键位。
    local_buffer: std::sync::Mutex<HashMap<String, HashMap<Mode, KeyTrie>>>,
    /// `(doc_id, mode, filetype)` → 合并后的 trie（全局 + filetype + buffer）。
    /// 局部绑定变更时整体清空（键位变更是低频操作）。
    merged_cache: MergedKeymapCache,
}

type MergedKeymapCache = std::sync::Mutex<HashMap<(u64, Mode, Option<String>), Arc<KeyTrie>>>;

/// 一条可枚举的 keymap 绑定（`:keys` 与 JS `helix.keymap.*` 共用）。
///
/// `kind` 是 `command` / `macro` / `sequence` / `node`；`node` 只表示前缀，
/// 用于 `keymap.lookup("g")` 这类查询，不算一条可执行绑定。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KeymapEntry {
    pub mode: String,
    pub keys: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub sticky: bool,
}

impl Keymaps {
    pub fn new(map: HashMap<Mode, KeyTrie>) -> Self {
        Self {
            map: ArcSwap::from_pointee(map),
            state: Vec::new(),
            sticky: None,
            owners: std::sync::Mutex::new(HashMap::new()),
            local_filetype: std::sync::Mutex::new(HashMap::new()),
            local_buffer: std::sync::Mutex::new(HashMap::new()),
            merged_cache: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub fn map(&self) -> Guard<Arc<HashMap<Mode, KeyTrie>>> {
        self.map.load()
    }

    /// 插件键位注入：已解析的键序列 → 链式 KeyTrieNode（叶子 MappableCommand）→ merge_keys → store。
    /// 覆盖语义：同键已有绑定（含内置）被插件绑定替换（merge_nodes 叶子替换）。
    pub fn insert_binding(&self, mode: Mode, keys: &[KeyEvent], command: MappableCommand) {
        self.insert_binding_owned(mode, keys, command, None)
    }

    /// 同上，但记下**属主**（插件名）并在 `:keys` 里标注。
    /// 把一条 `keys → command` 包成链式 `KeyTrie`（前缀节点用 `node_name` 标属主）。
    fn binding_trie(keys: &[KeyEvent], command: MappableCommand, node_name: &str) -> KeyTrie {
        let mut trie = KeyTrie::MappableCommand(command);
        for key in keys.iter().rev() {
            let mut map = IndexMap::new();
            map.insert(*key, trie);
            trie = KeyTrie::Node(KeyTrieNode::new(node_name, map));
        }
        trie
    }

    pub fn insert_binding_owned(
        &self,
        mode: Mode,
        keys: &[KeyEvent],
        command: MappableCommand,
        owner: Option<&str>,
    ) {
        // 插件前缀可读性：有 owner 用插件名，否则留空由提示层显示 [prefix]。
        // 以前统一叫 "plugin-map"，which-key 所有插件前缀都长一样。
        let trie = Self::binding_trie(keys, command, owner.unwrap_or(""));
        let mut current = (**self.map.load()).clone();
        merge_keys(&mut current, HashMap::from([(mode, trie)]));
        let current = Arc::new(current);
        self.map.store(Arc::clone(&current));
        self.clear_merged_cache();

        // 属主 + `:keys` 快照：插件的绑定必须在 `:keys` 里看得见（早先快照是启动时那一次，
        // 插件绑的键在 `:keys` 里根本不出现 —— 与"抢键可见"是同一个洞）。
        {
            let mut owners = self.owners.lock().unwrap_or_else(|e| e.into_inner());
            match owner {
                Some(name) => {
                    owners.insert((mode, keys.to_vec()), name.to_string());
                }
                None => {
                    owners.remove(&(mode, keys.to_vec()));
                }
            }
        }
        crate::keymap::set_runtime_keymaps_arc(Arc::clone(&current));
        crate::keymap::set_plugin_owner(mode, &crate::keymap::sequence_label(keys), owner);
    }

    /// 插入一条**局部**绑定（`filetype:<语言>` / `buffer:<路径|#id>`）。
    ///
    /// 局部层只覆盖它声明的键，其余键仍回落到全局（合并 trie，不是整体替换）。
    pub fn insert_local_binding(
        &self,
        scope: &str,
        mode: Mode,
        keys: &[KeyEvent],
        command: MappableCommand,
        owner: Option<&str>,
    ) {
        let trie = Self::binding_trie(keys, command, owner.unwrap_or(""));
        if let Some(ft) = scope.strip_prefix("filetype:") {
            let mut map = self
                .local_filetype
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            merge_local(&mut map, ft, mode, trie);
        } else if let Some(buf) = scope.strip_prefix("buffer:") {
            let mut map = self.local_buffer.lock().unwrap_or_else(|e| e.into_inner());
            merge_local(&mut map, buf, mode, trie);
        } else {
            log::warn!("insert_local_binding: 未知 scope {scope:?}（忽略）");
            return;
        }
        self.clear_merged_cache();
    }

    /// 摘除一条局部绑定（不存在 ⇒ 幂等）。
    pub fn remove_local_binding(&self, scope: &str, mode: Mode, keys: &[KeyEvent]) {
        if let Some(ft) = scope.strip_prefix("filetype:") {
            let mut map = self
                .local_filetype
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(modes) = map.get_mut(ft) {
                if let Some(trie) = modes.get_mut(&mode) {
                    Self::remove_from_trie(trie, keys);
                }
                if modes.get(&mode).is_some_and(trie_is_empty) {
                    modes.remove(&mode);
                }
                if modes.is_empty() {
                    map.remove(ft);
                }
            }
        } else if let Some(buf) = scope.strip_prefix("buffer:") {
            let mut map = self.local_buffer.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(modes) = map.get_mut(buf) {
                if let Some(trie) = modes.get_mut(&mode) {
                    Self::remove_from_trie(trie, keys);
                }
                if modes.get(&mode).is_some_and(trie_is_empty) {
                    modes.remove(&mode);
                }
                if modes.is_empty() {
                    map.remove(buf);
                }
            }
        }
        self.clear_merged_cache();
    }

    /// buffer 关闭时清掉它的局部键位（`buffer:#<id>` 与 `buffer:<path>` 都清）。
    pub fn drop_buffer_scope(&self, id: u64, path: Option<&str>) {
        let mut map = self.local_buffer.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&format!("#{id}"));
        if let Some(path) = path {
            map.remove(path);
        }
        drop(map);
        self.clear_merged_cache();
    }

    fn clear_merged_cache(&self) {
        self.merged_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// 是否有任何局部键位（`get_for_doc` 的快路径判断）。
    pub fn has_local_scopes(&self) -> bool {
        self.has_local()
    }

    /// 回收已关闭 buffer 的局部键位（路径或 `#id` 两种 scope）。
    /// 返回是否真的删了东西（调用方据此刷新 `:keys` 快照）。
    pub fn prune_buffer_scopes(
        &self,
        open_ids: &std::collections::HashSet<u64>,
        open_paths: &std::collections::HashSet<String>,
    ) -> bool {
        let mut map = self.local_buffer.lock().unwrap_or_else(|e| e.into_inner());
        let before = map.len();
        map.retain(|scope, _| match scope.strip_prefix('#') {
            Some(id) => id
                .parse::<u64>()
                .map(|id| open_ids.contains(&id))
                .unwrap_or(false),
            None => open_paths.contains(scope),
        });
        let changed = map.len() != before;
        drop(map);
        if changed {
            self.clear_merged_cache();
        }
        changed
    }

    fn has_local(&self) -> bool {
        !self
            .local_filetype
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
            || !self
                .local_buffer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
    }

    /// 取 `(全局 + filetype + buffer)` 合并后的 trie（按 doc 缓存）。
    fn merged_for(
        &self,
        doc_id: Option<u64>,
        doc_path: Option<&str>,
        filetype: Option<&str>,
        mode: Mode,
    ) -> Arc<KeyTrie> {
        let cache_key = (doc_id.unwrap_or(0), mode, filetype.map(str::to_string));
        if let Some(hit) = self
            .merged_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key)
            .cloned()
        {
            return hit;
        }

        let global = self.map.load();
        let mut trie = global
            .get(&mode)
            .cloned()
            .unwrap_or_else(|| KeyTrie::Node(KeyTrieNode::default()));

        if let Some(ft) = filetype {
            if let Some(local) = self
                .local_filetype
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(ft)
                .and_then(|m| m.get(&mode))
                .cloned()
            {
                trie.merge_nodes(local);
            }
        }
        if let Some(id) = doc_id {
            if let Some(local) = self
                .local_buffer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&format!("#{id}"))
                .and_then(|m| m.get(&mode))
                .cloned()
            {
                trie.merge_nodes(local);
            }
        }
        if let Some(path) = doc_path {
            if let Some(local) = self
                .local_buffer
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(path)
                .and_then(|m| m.get(&mode))
                .cloned()
            {
                trie.merge_nodes(local);
            }
        }

        let trie = Arc::new(trie);
        self.merged_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cache_key, trie.clone());
        trie
    }

    /// 查一条完整键序列当前绑的是什么（覆盖检测用；不存在 ⇒ `None`）
    pub fn lookup_sequence(&self, mode: Mode, keys: &[KeyEvent]) -> Option<KeyTrie> {
        let map = self.map.load();
        let tree = map.get(&mode)?;
        let (first, rest) = keys.split_first()?;
        let mut node = tree.search(std::slice::from_ref(first))?.clone();
        for k in rest {
            node = node.search(std::slice::from_ref(k))?.clone();
        }
        Some(node)
    }

    /// **覆盖检测**：这条键序列现在绑的是什么，换成 `incoming` 算不算"抢"？
    ///
    /// 返回一句人话（`None` = 不构成覆盖：没绑定 / 绑的就是同一条命令）。
    /// 抽成纯函数是为了可测 —— 真正 `set_warning` 的那一行在 `handle_map_key` 里。
    pub fn describe_override(
        &self,
        mode: Mode,
        keys: &[KeyEvent],
        incoming: &MappableCommand,
    ) -> Option<String> {
        match self.lookup_sequence(mode, keys)? {
            KeyTrie::MappableCommand(prev) => {
                (prev.name() != incoming.name()).then(|| format!("原 `:{}`", prev.name()))
            }
            KeyTrie::Node(node) => Some(format!("原前缀节点（{} 个键）", node.len())),
            // 序列/其他形态：说"原有绑定"即可（不猜细节）
            _ => Some("原有绑定".to_string()),
        }
    }

    /// 某条键序列的插件属主（`:keys` 标注用）
    /// 当前 pending 前缀的提示：带 mode/prefix/owner/command 的详细条目。
    ///
    /// 只遍历当前节点的直接子项；owner 用实时 `owners` 表查，不做全量扫描。
    pub fn hint_info_for(
        &self,
        st: Option<&helix_js::host::HostState>,
        editor: &helix_view::Editor,
        mode: Mode,
        node: &KeyTrieNode,
    ) -> Option<Info> {
        let prefix = self.pending().to_vec();
        let entries = self.detailed_entries(mode, node, &prefix);
        let title = if node.name.trim().is_empty() {
            "[prefix]".to_string()
        } else {
            node.name.clone()
        };
        let mode_label = mode.to_string();
        let prefix_label = hint_prefix_label(&prefix);
        match resolve_keymap_hint(
            editor,
            st,
            &title,
            Some(&mode_label),
            Some(&prefix_label),
            &entries,
        ) {
            Some(helix_js::KeymapHint::Hide) => None,
            Some(helix_js::KeymapHint::Text { text, position }) => {
                let width = text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as u16;
                let height = text.lines().count() as u16;
                let mut info = Info {
                    title: Cow::Owned(title),
                    text,
                    width: width.saturating_add(2),
                    height,
                    position: Default::default(),
                };
                info.position = hint_position(&position);
                Some(info)
            }
            None => {
                let body: Vec<(String, String)> = entries
                    .into_iter()
                    .map(|entry| (entry.keys, entry.doc))
                    .collect();
                Some(Info::new(title, &body))
            }
        }
    }

    fn detailed_entries(
        &self,
        mode: Mode,
        node: &KeyTrieNode,
        prefix: &[KeyEvent],
    ) -> Vec<helix_js::KeymapHintEntry> {
        let mut body: Vec<(BTreeSet<KeyEvent>, helix_js::KeymapHintEntry)> =
            Vec::with_capacity(node.len());
        for (&key, trie) in node.iter() {
            let (doc, command, kind) = match trie {
                KeyTrie::MappableCommand(cmd) => {
                    if cmd.name() == "no_op" {
                        continue;
                    }
                    let doc = cmd.doc();
                    let doc = if doc.trim().is_empty() {
                        cmd.name().to_string()
                    } else {
                        doc.to_string()
                    };
                    let kind = match cmd {
                        MappableCommand::Macro { .. } => "macro",
                        _ => "command",
                    };
                    (doc, Some(cmd.name().to_string()), kind)
                }
                KeyTrie::Node(n) => {
                    let doc = if n.name.trim().is_empty() {
                        "[prefix]".to_string()
                    } else {
                        n.name.clone()
                    };
                    (doc, None, "node")
                }
                KeyTrie::Sequence(_) => ("[Multiple commands]".to_string(), None, "sequence"),
            };
            let mut full = prefix.to_vec();
            full.push(key);
            let owner = self.binding_owner(mode, &full);
            let entry = helix_js::KeymapHintEntry {
                keys: String::new(),
                doc,
                command,
                owner,
                kind,
            };
            match body.iter().position(|(_, existing)| {
                existing.doc == entry.doc
                    && existing.command == entry.command
                    && existing.owner == entry.owner
                    && existing.kind == entry.kind
            }) {
                Some(pos) => {
                    body[pos].0.insert(key);
                }
                None => body.push((BTreeSet::from([key]), entry)),
            }
        }
        body.into_iter()
            .map(|(events, mut entry)| {
                entry.keys = events
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                entry
            })
            .collect()
    }

    pub fn binding_owner(&self, mode: Mode, keys: &[KeyEvent]) -> Option<String> {
        self.owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(mode, keys.to_vec()))
            .cloned()
    }

    /// 摘掉一条绑定（`insert_binding` 的**逆操作**）。
    ///
    /// 为何需要：键位是**全局表**（`view.keymaps`）✗ ——“只在这个 buffer 生效”无法直接表达。
    /// 替代做法：**开屏时绑、关屏时解绑**（dashboard 用）⇒ 需要真正的“摘除”，
    /// 而不是把键改成 `no_op` ✗（那会**吞掉**按键，让 `f` 变死键）。
    ///
    /// 语义：沿键序列走到叶并摘除；若中间节点因此**变空**，向上回收 ✓；
    /// 键序列不存在 → **幂等**（不报错）✓
    pub fn remove_binding(&self, mode: Mode, keys: &[KeyEvent]) {
        let mut current = (**self.map.load()).clone();
        if let Some(trie) = current.get_mut(&mode) {
            Self::remove_from_trie(trie, keys);
        }
        let current = Arc::new(current);
        self.map.store(Arc::clone(&current));
        self.clear_merged_cache();
        self.owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(mode, keys.to_vec()));
        crate::keymap::set_runtime_keymaps_arc(Arc::clone(&current));
        crate::keymap::set_plugin_owner(mode, &crate::keymap::sequence_label(keys), None);
    }

    /// 在 trie 里沿 `keys` 摘除叶；若节点因此变空，返回 `true`（交由调用者摘掉该节点）✓
    fn remove_from_trie(trie: &mut KeyTrie, keys: &[KeyEvent]) -> bool {
        let (Some((first, rest)), KeyTrie::Node(node)) = (keys.split_first(), &mut *trie) else {
            return false;
        };
        if rest.is_empty() {
            node.map.shift_remove(first);
        } else if let Some(child) = node.map.get_mut(first) {
            if Self::remove_from_trie(child, rest) {
                node.map.shift_remove(first);
            }
        }
        node.map.is_empty()
    }

    /// Returns list of keys waiting to be disambiguated in current mode.
    pub fn pending(&self) -> &[KeyEvent] {
        &self.state
    }

    pub fn sticky(&self) -> Option<&KeyTrieNode> {
        self.sticky.as_ref()
    }

    pub fn contains_key(&self, mode: Mode, key: KeyEvent) -> bool {
        let keymaps = &*self.map();
        let keymap = &keymaps[&mode];
        keymap
            .search(self.pending())
            .and_then(KeyTrie::node)
            .is_some_and(|node| node.contains_key(&key))
    }

    /// Lookup `key` in the keymap to try and find a command to execute. Escape
    /// key cancels pending keystrokes. If there are no pending keystrokes but a
    /// sticky node is in use, it will be cleared.
    pub fn get(&mut self, mode: Mode, key: KeyEvent) -> KeymapResult {
        let keymaps = self.map.load();
        let keymap = &keymaps[&mode];
        resolve_key(&mut self.state, &mut self.sticky, key, keymap)
    }

    /// 用调用方自己的 pending 缓冲解析 Normal 键（不改 `self.state`）。
    ///
    /// 供终端等非文档内容复用 Helix Normal keymap（含用户 `[keys.normal]` 与
    /// 插件 `helix.map("normal", …)` 覆盖），而不干扰编辑器叶子的按键状态。
    pub fn resolve_normal_with(&self, pending: &mut Vec<KeyEvent>, key: KeyEvent) -> KeymapResult {
        let keymaps = self.map.load();
        let mut sticky = None;
        let keymap = &keymaps[&Mode::Normal];
        resolve_key(pending, &mut sticky, key, keymap)
    }

    /// 带 **buffer / filetype 局部层**的查询（A3）。
    ///
    /// 合并顺序：全局 → `filetype:<语言>` → `buffer:<路径|#id>`（后者覆盖前者）。
    /// 只有存在局部绑定时才付合并/缓存成本；没有就是 `get`。
    pub fn get_for_doc(
        &mut self,
        mode: Mode,
        key: KeyEvent,
        doc_id: Option<u64>,
        doc_path: Option<&str>,
        filetype: Option<&str>,
    ) -> KeymapResult {
        if !self.has_local() {
            return self.get(mode, key);
        }
        let merged = self.merged_for(doc_id, doc_path, filetype, mode);
        resolve_key(&mut self.state, &mut self.sticky, key, &merged)
    }

    /// 把当前 keymap 展平成可枚举的绑定列表（只读，不碰 `state`/`sticky`）。
    pub fn dump_entries(&self) -> Vec<KeymapEntry> {
        let map = self.map.load();
        let mut entries = Vec::new();
        for (mode, trie) in map.iter() {
            let mut prefix = Vec::new();
            collect_keymap_entries(
                *mode,
                trie,
                &mut prefix,
                &|mode, keys| self.binding_owner(mode, keys),
                &mut entries,
            );
        }
        entries.sort_by(|a, b| a.mode.cmp(&b.mode).then_with(|| a.keys.cmp(&b.keys)));
        entries
    }
}

impl Default for Keymaps {
    fn default() -> Self {
        Self::new(default())
    }
}

/// Merge default config keys with user overwritten keys for custom user config.
/// 运行时普通模式 keymap 的快照（`Application` 建 Keymaps 时写入）。
///
/// `:keys` 需要"用户覆盖后的表"，但它只有 `&mut Editor`，拿不到 `EditorView::keymaps`
/// ⇒ 学运行时键表同一套做法：配置加载后把合并结果存一份全局。
type RuntimeKeymapSnapshot = std::sync::Arc<std::collections::HashMap<Mode, KeyTrie>>;

static RUNTIME_KEYMAPS: std::sync::OnceLock<std::sync::RwLock<Option<RuntimeKeymapSnapshot>>> =
    std::sync::OnceLock::new();

fn runtime_slot() -> &'static std::sync::RwLock<Option<RuntimeKeymapSnapshot>> {
    RUNTIME_KEYMAPS.get_or_init(|| std::sync::RwLock::new(None))
}

/// 配置加载后写入（`Application::new`）。
pub fn set_runtime_keymaps(keys: &std::collections::HashMap<Mode, KeyTrie>) {
    set_runtime_keymaps_arc(std::sync::Arc::new(keys.clone()));
}

/// 写入已经共享的运行时表（插件绑定时避免再次克隆整棵 trie）。
pub fn set_runtime_keymaps_arc(keys: RuntimeKeymapSnapshot) {
    *runtime_slot().write().unwrap_or_else(|e| e.into_inner()) = Some(keys);
}

/// 插件绑定的**全局属主快照**（键 = mode + 完整键序列的显示形态）。
///
/// 为什么是全局：`:keys` 只有 `&mut Editor`，拿不到 `EditorView::keymaps`（同
/// `RUNTIME_KEYMAPS` 的理由）。写入点在 `Keymaps::insert_binding_owned` / `remove_binding`。
static PLUGIN_OWNERS: std::sync::OnceLock<
    std::sync::RwLock<std::collections::HashMap<(Mode, String), String>>,
> = std::sync::OnceLock::new();

fn owners_slot() -> &'static std::sync::RwLock<std::collections::HashMap<(Mode, String), String>> {
    PLUGIN_OWNERS.get_or_init(|| std::sync::RwLock::new(std::collections::HashMap::new()))
}

/// 键序列 → 统一的显示串（`:keys` 与写入方必须用**同一个**函数，否则标注永远对不上）
pub fn sequence_label(keys: &[KeyEvent]) -> String {
    keys.iter()
        .map(|k| k.key_sequence_format())
        .collect::<Vec<_>>()
        .join("")
}

/// 提示回调用的前缀：键之间用空格分隔，如 `space G` / `C-w` / `space G s`。
///
/// `sequence_label` 用的是 `<space>G` 这种紧凑、带尖括号的格式（owner / `:keys` 用），
/// 与 `docs/api/ui.md` 的 `prefix: "space G"` 以及 which-key 的中文表都不一致。
fn hint_prefix_label(keys: &[KeyEvent]) -> String {
    keys.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

fn collect_keymap_entries(
    mode: Mode,
    trie: &KeyTrie,
    prefix: &mut Vec<KeyEvent>,
    owner_of: &dyn Fn(Mode, &[KeyEvent]) -> Option<String>,
    out: &mut Vec<KeymapEntry>,
) {
    match trie {
        KeyTrie::MappableCommand(command) => {
            // `no_op` 是显式“吞键”占位，不是用户能理解的绑定；不暴露。
            if command.name() == "no_op" {
                return;
            }
            let kind = if matches!(command, MappableCommand::Macro { .. }) {
                "macro"
            } else {
                "command"
            };
            out.push(KeymapEntry {
                mode: mode.to_string(),
                keys: sequence_label(prefix),
                kind,
                command: Some(command.name().to_string()),
                commands: None,
                label: None,
                doc: (!command.doc().is_empty()).then(|| command.doc().to_string()),
                owner: owner_of(mode, prefix),
                sticky: false,
            });
        }
        KeyTrie::Sequence(commands) => {
            out.push(KeymapEntry {
                mode: mode.to_string(),
                keys: sequence_label(prefix),
                kind: "sequence",
                command: None,
                commands: Some(commands.iter().map(|c| c.name().to_string()).collect()),
                label: None,
                doc: None,
                owner: owner_of(mode, prefix),
                sticky: false,
            });
        }
        KeyTrie::Node(node) => {
            // 根节点键为空，不单独列出；其余前缀节点保留，供 lookup("g") 用。
            if !prefix.is_empty() {
                out.push(KeymapEntry {
                    mode: mode.to_string(),
                    keys: sequence_label(prefix),
                    kind: "node",
                    command: None,
                    commands: None,
                    label: (!node.name.is_empty()).then(|| node.name.clone()),
                    doc: None,
                    owner: None,
                    sticky: node.is_sticky,
                });
            }
            for (key, child) in node.map.iter() {
                prefix.push(*key);
                collect_keymap_entries(mode, child, prefix, owner_of, out);
                prefix.pop();
            }
        }
    }
}

/// 把全局运行时 keymap 展平成 JS 快照。启动、config reload、插件 MapKey 后调用。
pub fn serialize_keymaps() -> String {
    let mut entries = Vec::new();
    for mode in [Mode::Normal, Mode::Select, Mode::Insert] {
        let mut prefix = Vec::new();
        with_runtime_keymap(mode, |trie| {
            collect_keymap_entries(
                mode,
                trie,
                &mut prefix,
                &|mode, keys| plugin_owner(mode, &sequence_label(keys)),
                &mut entries,
            );
        });
    }
    entries.sort_by(|a, b| a.mode.cmp(&b.mode).then_with(|| a.keys.cmp(&b.keys)));
    serde_json::json!({ "entries": entries }).to_string()
}

/// 记/删一条插件绑定的全局属主快照
pub fn set_plugin_owner(mode: Mode, label: &str, owner: Option<&str>) {
    let mut slot = owners_slot().write().unwrap_or_else(|e| e.into_inner());
    match owner {
        Some(name) => {
            slot.insert((mode, label.to_string()), name.to_string());
        }
        None => {
            slot.remove(&(mode, label.to_string()));
        }
    }
}

/// 查某条键序列的插件属主（`:keys` 标注用）
pub fn plugin_owner(mode: Mode, label: &str) -> Option<String> {
    owners_slot()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(mode, label.to_string()))
        .cloned()
}

fn with_runtime_keymap<R>(mode: Mode, f: impl FnOnce(&KeyTrie) -> R) -> R {
    let snapshot = runtime_slot()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(trie) = snapshot.as_ref().and_then(|keys| keys.get(&mode)) {
        return f(trie);
    }
    let default_keys: std::collections::HashMap<Mode, KeyTrie> = default::default();
    f(&default_keys[&mode])
}

/// 取某个模式的运行时 keymap（没写过就退回内置默认）。
pub fn runtime_keymap(mode: Mode) -> std::sync::Arc<KeyTrie> {
    with_runtime_keymap(mode, |trie| std::sync::Arc::new(trie.clone()))
}

/// "这条覆盖已经提示过了"的去重表。
///
/// 为什么需要：`helix.map` 每次插件加载都会重放（`:plugin-reload` 也走同一路径），
/// 不做去重的话每 reload 一次就弹一次同样的警告 —— 那就成了噪音，用户会直接把警告关掉。
static WARNED_OVERRIDES: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

/// 记一条覆盖提示；返回 `true` = **第一次**见到（调用方据此决定要不要真的提示）。
pub fn note_new_override(id: &str) -> bool {
    WARNED_OVERRIDES
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashSet::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_string())
}

/// 单键解析（`Keymaps::get` 与 `get_for_doc` 共用）。
///
/// 拆成自由函数是为了避开 `self.map` 的 guard 与 `&mut self` 的借用冲突：
/// 调用方只把 `state`/`sticky` 两个字段借进来，`keymap` 来自独立的 guard。
fn resolve_key(
    state: &mut Vec<KeyEvent>,
    sticky: &mut Option<KeyTrieNode>,
    key: KeyEvent,
    keymap: &KeyTrie,
) -> KeymapResult {
    if key!(Esc) == key {
        if !state.is_empty() {
            // Note that Esc is not included here
            return KeymapResult::Cancelled(std::mem::take(state));
        }
        *sticky = None;
    }

    let first = state.first().unwrap_or(&key);
    let trie_node = match sticky {
        Some(trie) => Cow::Owned(KeyTrie::Node(trie.clone())),
        None => Cow::Borrowed(keymap),
    };

    let trie = match trie_node.search(&[*first]) {
        Some(KeyTrie::MappableCommand(cmd)) => {
            return KeymapResult::Matched(cmd.clone());
        }
        Some(KeyTrie::Sequence(cmds)) => {
            return KeymapResult::MatchedSequence(cmds.clone());
        }
        None => return KeymapResult::NotFound,
        Some(t) => t,
    };

    state.push(key);
    match trie.search(&state[1..]) {
        Some(KeyTrie::Node(map)) => {
            if map.is_sticky {
                state.clear();
                *sticky = Some(map.clone());
            }
            KeymapResult::Pending(map.clone())
        }
        Some(KeyTrie::MappableCommand(cmd)) => {
            state.clear();
            KeymapResult::Matched(cmd.clone())
        }
        Some(KeyTrie::Sequence(cmds)) => {
            state.clear();
            KeymapResult::MatchedSequence(cmds.clone())
        }
        None => KeymapResult::Cancelled(std::mem::take(state)),
    }
}

/// 把一条局部绑定合并进 `scope → mode → trie` 表（同键覆盖）。
fn merge_local(
    map: &mut HashMap<String, HashMap<Mode, KeyTrie>>,
    scope: &str,
    mode: Mode,
    trie: KeyTrie,
) {
    let modes = map.entry(scope.to_string()).or_default();
    let entry = modes
        .entry(mode)
        .or_insert_with(|| KeyTrie::Node(KeyTrieNode::default()));
    entry.merge_nodes(trie);
}

/// 空的 trie 节点（`remove_binding` 之后整节点回收用）。
fn trie_is_empty(trie: &KeyTrie) -> bool {
    matches!(trie, KeyTrie::Node(node) if node.map.is_empty())
}

pub fn merge_keys(dst: &mut HashMap<Mode, KeyTrie>, mut delta: HashMap<Mode, KeyTrie>) {
    for (mode, keys) in dst {
        keys.merge_nodes(
            delta
                .remove(mode)
                .unwrap_or_else(|| KeyTrie::Node(KeyTrieNode::default())),
        )
    }
}

#[cfg(test)]
mod tests {
    /// `remove_binding` 是 `insert_binding` 的逆操作:摘叶 + 空节点回收 + 幂等 ✓
    ///
    /// 两点踩坑记录(都是本测试前几版失败的原因 ✗):
    ///  1. 构造必须**从默认键表起步** —— `insert_binding` 只 merge 进**已有模式**,
    ///     空表(`Keymaps::new(HashMap::new())`)里永远合不进去 ✗
    ///  2. 探针必须用 **`get`** —— `contains_key` 的语义是"给定 **pending 前缀**后该节点是否含此键",
    ///     前缀为空时**恒为 false** ✗,并且在该模式无条目时还会索引 panic ✗
    ///
    ///   还有:别假设任何键"默认未绑"(如 `Q` 默认就是绑的 ✗)⇒ 只断言"是否命中**我们绑的那条**" ✓
    #[test]
    fn entries_fall_back_to_command_name_and_prefix_label() {
        // 空 doc 的命令显示命令名，而不是空字符串。
        let keymaps = Keymaps::new(default());
        let node = KeyTrieNode::new(
            "demo",
            indexmap::IndexMap::from([(
                "N".parse::<KeyEvent>().unwrap(),
                KeyTrie::MappableCommand(MappableCommand::Typable {
                    name: "wh-nodoc".to_string(),
                    args: String::new(),
                    doc: String::new(),
                }),
            )]),
        );
        assert!(
            node.entries()
                .iter()
                .any(|(keys, doc)| keys == "N" && doc == "wh-nodoc"),
            "无 doc 命令应回退到命令名: {:?}",
            node.entries()
        );
        assert!(
            node.entries().iter().all(|(_, doc)| !doc.trim().is_empty()),
            "不应出现空说明"
        );

        // 空节点名回退为 [prefix]。
        let root = KeyTrieNode::new(
            "root",
            indexmap::IndexMap::from([(
                "x".parse::<KeyEvent>().unwrap(),
                KeyTrie::Node(KeyTrieNode::new("", indexmap::IndexMap::new())),
            )]),
        );
        assert!(root
            .entries()
            .iter()
            .any(|(keys, doc)| keys == "x" && doc == "[prefix]"));

        // 插件前缀节点使用 owner 作为标题。
        keymaps.insert_binding_owned(
            Mode::Normal,
            &[
                "!".parse::<KeyEvent>().unwrap(),
                "!".parse::<KeyEvent>().unwrap(),
            ],
            MappableCommand::no_op,
            Some("demo-plugin"),
        );
        let map = keymaps.map.load();
        let node = map[&Mode::Normal]
            .search(&["!".parse::<KeyEvent>().unwrap()])
            .and_then(KeyTrie::node)
            .expect("prefix node");
        assert_eq!(node.name, "demo-plugin");
    }

    #[test]
    fn remove_binding_is_inverse_of_insert() {
        // 注:`get` 取 `&mut self`(要记录 pending 状态)✗ ⇒ 必须 `mut` ✓
        let mut keymaps = Keymaps::new(default());
        // 别和并行用例 `override_owner_is_recorded_and_cleared` 共用 `Q`：
        // `remove_binding` 会清进程级 owner 标注，共用键会互相干扰。
        let k: KeyEvent = "F11".parse().unwrap();

        keymaps.insert_binding(Mode::Normal, &[k], MappableCommand::no_op);
        // 注:`MappableCommand::no_op` 是**函数指针** ✗ ⇒ 不能用 `matches!` 模式匹配;
        // 照既有测试用 `assert_eq!` 比较**值** ✓
        assert_eq!(
            keymaps.get(Mode::Normal, k),
            KeymapResult::Matched(MappableCommand::no_op),
            "插入后应命中我们绑的命令"
        );

        keymaps.remove_binding(Mode::Normal, &[k]);
        assert_ne!(
            keymaps.get(Mode::Normal, k),
            KeymapResult::Matched(MappableCommand::no_op),
            "摘除后不应再命中那条命令"
        );

        // 幂等:再摘一次不 panic;不存在的键序列也不 panic ✓
        keymaps.remove_binding(Mode::Normal, &[k]);
        keymaps.remove_binding(Mode::Normal, &["F12".parse().unwrap()]);
    }

    use super::macros::keymap;
    use super::*;
    use crate::commands::MappableCommand;
    use helix_core::hashmap;
    use helix_view::input::{KeyCode, KeyEvent, KeyModifiers};
    use indexmap::indexmap;

    #[test]
    #[should_panic]
    fn duplicate_keys_should_panic() {
        keymap!({ "Normal mode"
            "i" => normal_mode,
            "i" => goto_definition,
        });
    }

    #[test]
    fn check_duplicate_keys_in_default_keymap() {
        // will panic on duplicate keys, assumes that `Keymaps` uses keymap! macro
        Keymaps::default();
    }

    #[test]
    fn merge_partial_keys() {
        let keymap = hashmap! {
            Mode::Normal => keymap!({ "Normal mode"
                "i" => normal_mode,
                "无" => insert_mode,
                "z" => jump_backward,
                "g" => { "Merge into goto mode"
                    "$" => goto_line_end,
                    "g" => delete_char_forward,
                },
            })
        };
        let mut merged_keyamp = default();
        merge_keys(&mut merged_keyamp, keymap.clone());
        assert_ne!(keymap, merged_keyamp);

        let mut keymap = Keymaps::new(merged_keyamp.clone());
        assert_eq!(
            keymap.get(Mode::Normal, key!('i')),
            KeymapResult::Matched(MappableCommand::normal_mode),
            "Leaf should replace leaf"
        );
        assert_eq!(
            keymap.get(Mode::Normal, key!('无')),
            KeymapResult::Matched(MappableCommand::insert_mode),
            "New leaf should be present in merged keymap"
        );
        // Assumes that z is a node in the default keymap
        assert_eq!(
            keymap.get(Mode::Normal, key!('z')),
            KeymapResult::Matched(MappableCommand::jump_backward),
            "Leaf should replace node"
        );

        let keymap = merged_keyamp.get_mut(&Mode::Normal).unwrap();
        // Assumes that `g` is a node in default keymap
        assert_eq!(
            keymap.search(&[key!('g'), key!('$')]).unwrap(),
            &KeyTrie::MappableCommand(MappableCommand::goto_line_end),
            "Leaf should be present in merged subnode"
        );
        // Assumes that `gg` is in default keymap
        assert_eq!(
            keymap.search(&[key!('g'), key!('g')]).unwrap(),
            &KeyTrie::MappableCommand(MappableCommand::delete_char_forward),
            "Leaf should replace old leaf in merged subnode"
        );
        // Assumes that `ge` is in default keymap
        assert_eq!(
            keymap.search(&[key!('g'), key!('e')]).unwrap(),
            &KeyTrie::MappableCommand(MappableCommand::goto_last_line),
            "Old leaves in subnode should be present in merged node"
        );

        assert!(
            merged_keyamp
                .get(&Mode::Normal)
                .and_then(|key_trie| key_trie.node())
                .unwrap()
                .len()
                > 1
        );
        assert!(!merged_keyamp
            .get(&Mode::Insert)
            .and_then(|key_trie| key_trie.node())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn order_should_be_set() {
        let keymap = hashmap! {
            Mode::Normal => keymap!({ "Normal mode"
                "space" => { ""
                    "s" => { ""
                        "v" => vsplit,
                        "c" => hsplit,
                    },
                },
            })
        };
        let mut merged_keymap = default();
        merge_keys(&mut merged_keymap, keymap.clone());
        assert_ne!(keymap, merged_keymap);
        let keymap = merged_keymap.get_mut(&Mode::Normal).unwrap();
        // Make sure mapping works
        assert_eq!(
            keymap.search(&[key!(' '), key!('s'), key!('v')]).unwrap(),
            &KeyTrie::MappableCommand(MappableCommand::vsplit),
            "Leaf should be present in merged subnode"
        );
        // Merged nodes were ordered at the end
        let node = keymap.search(&[key!(' '), key!('s')]).unwrap();
        assert_eq!(
            node.node().unwrap().keys().copied().collect::<Vec<_>>(),
            vec![key!('v'), key!('c')]
        );
    }

    #[test]
    fn hint_prefix_label_uses_spaces() {
        let keys = [key!(' '), key!('G'), key!('s')];
        assert_eq!(hint_prefix_label(&keys), "space G s");
        assert_eq!(
            hint_prefix_label(&["C-w".parse::<KeyEvent>().unwrap()]),
            "C-w"
        );
    }

    #[test]
    fn cw_is_input_router_prefix_and_space_w_keeps_window_menu() {
        let keymaps = Keymaps::default().map();
        let root = keymaps.get(&Mode::Normal).unwrap();
        // C-w 已由 input_router 接管为 Pane 模式前缀，不再在 Normal keymap 里；
        // Space-w 仍是上游 Window 菜单。
        assert!(
            root.search(&["C-w".parse::<KeyEvent>().unwrap()]).is_none(),
            "C-w should be handled by input_router, not the Normal keymap"
        );
        assert!(
            root.search(&[key!(' '), key!('w')]).is_some(),
            "Space-w should still open the Window menu"
        );
        assert_eq!(
            root.search(&[key!('z')]).unwrap(),
            root.search(&[key!('Z')]).unwrap(),
            "Mismatch for view mode on `z` and `Z`"
        );
    }

    #[test]
    fn reverse_map() {
        let normal_mode = keymap!({ "Normal mode"
            "i" => insert_mode,
            "g" => { "Goto"
                "g" => goto_file_start,
                "e" => goto_file_end,
            },
            "j" | "k" => move_line_down,
        });
        let keymap = normal_mode;
        let mut reverse_map = keymap.reverse_map();

        // sort keybindings in order to have consistent tests
        // HashMaps can be compared but we can still get different ordering of bindings
        // for commands that have multiple bindings assigned
        for v in reverse_map.values_mut() {
            v.sort()
        }

        assert_eq!(
            reverse_map,
            HashMap::from([
                ("insert_mode".to_string(), vec![vec![key!('i')]]),
                (
                    "goto_file_start".to_string(),
                    vec![vec![key!('g'), key!('g')]]
                ),
                (
                    "goto_file_end".to_string(),
                    vec![vec![key!('g'), key!('e')]]
                ),
                (
                    "move_line_down".to_string(),
                    vec![vec![key!('j')], vec![key!('k')]]
                ),
            ]),
            "Mismatch"
        )
    }

    /// Deserialize into KeyTrieNode
    #[test]
    fn deserialize_node() {
        let keys = r#"
"+" = "select_all"
a = "append_mode"
        "#;
        let expectation = KeyTrie::Node(KeyTrieNode::new(
            "",
            indexmap! {
                key!('+') => KeyTrie::MappableCommand(
                    MappableCommand::select_all
                ),
                key!('a') => KeyTrie::MappableCommand(
                    MappableCommand::append_mode
                ),
            },
        ));

        assert_eq!(toml::from_str(keys), Ok(expectation));

        // Other fields in KeyTrieNode CANNOT be deserialized
        let invalid = r#"
name = "name"
is_sticky = false
        "#;
        let result = toml::from_str::<KeyTrieNode>(invalid);
        assert!(result.is_err_and(|error| error.message().contains("Invalid key code 'is_sticky'")));
    }

    #[test]
    fn escaped_keymap() {
        let keys = r#"
"+" = [
    "select_all",
    ":pipe sed -E 's/\\s+$//g'",
]
        "#;

        let key = KeyEvent {
            code: KeyCode::Char('+'),
            modifiers: KeyModifiers::NONE,
        };

        let expectation = KeyTrie::Node(KeyTrieNode::new(
            "",
            indexmap! {
                key => KeyTrie::Sequence(vec!{
                    MappableCommand::select_all,
                    MappableCommand::Typable {
                        name: "pipe".to_string(),
                        args: "sed -E 's/\\s+$//g'".to_string(),
                        doc: "".to_string(),
                    },
                })
            },
        ));

        assert_eq!(toml::from_str(keys), Ok(expectation));
    }

    #[test]
    fn dump_entries_flattens_commands_nodes_and_owners() {
        let keymaps = Keymaps::new(default());
        let z: KeyEvent = "Z".parse().unwrap();
        let q: KeyEvent = "Q".parse().unwrap();
        keymaps.insert_binding_owned(
            Mode::Normal,
            &[z, z],
            MappableCommand::select_mode,
            Some("demo"),
        );
        keymaps.insert_binding(Mode::Normal, &[z, q], MappableCommand::no_op);

        let entries = keymaps.dump_entries();
        let demo = entries
            .iter()
            .find(|entry| entry.mode == "normal" && entry.keys == "ZZ")
            .expect("ZZ should be flattened");
        assert_eq!(demo.kind, "command");
        assert_eq!(demo.command.as_deref(), Some("select_mode"));
        assert_eq!(demo.owner.as_deref(), Some("demo"));

        assert!(
            entries
                .iter()
                .any(|entry| entry.mode == "normal" && entry.keys == "g" && entry.kind == "node"),
            "prefix nodes should be listed for lookup"
        );
        assert!(
            !entries
                .iter()
                .any(|entry| entry.mode == "normal" && entry.keys == "ZQ"),
            "no_op should not be exposed"
        );
    }
}

#[cfg(test)]
mod reverse_macro_tests {
    use super::{KeyTrie, KeyTrieNode, Mode};
    use indexmap::indexmap;

    /// 宏（`@:cmd<ret>`）也要出现在反查表里 —— 命令面板据此显示插件命令的绑定。
    #[test]
    fn reverse_map_includes_macros() {
        use std::str::FromStr;
        let cmd = crate::commands::MappableCommand::from_str("@:debug-variables<ret>").unwrap();
        let k: helix_view::input::KeyEvent = "A-1".parse().unwrap();
        let trie = KeyTrie::Node(KeyTrieNode::new(
            "test",
            indexmap! { k => KeyTrie::MappableCommand(cmd) },
        ));
        let rev = trie.reverse_map();
        let _ = Mode::Normal;
        let hit = rev
            .iter()
            .find(|(name, _)| name.contains("debug-variables"))
            .map(|(name, _)| name.clone());
        assert!(
            hit.is_some(),
            "宏应进反查表: {:?}",
            rev.keys().collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
mod plugin_binding_tests {
    use super::*;
    use crate::commands::MappableCommand;
    use helix_view::input::KeyEvent;

    /// D 阶段的三个不变量：
    ///  1. `lookup_sequence` 能看出"这个序列现在绑的是什么"（覆盖检测的前提）；
    ///  2. `insert_binding_owned` 把属主记下来，`binding_owner` / 全局快照都能查到；
    ///  3. `remove_binding` 是逆操作 —— 属主与全局标注一起清掉（否则 `:keys` 会永远标着"插件"）。
    #[test]
    fn override_owner_is_recorded_and_cleared() {
        let keymaps = Keymaps::new(default());
        let keys: Vec<KeyEvent> = vec!["Q".parse().unwrap()];
        let label = sequence_label(&keys);

        // 默认 `Q` 是内置绑定 ⇒ lookup_sequence 应能看到"原来是谁"
        let before = keymaps
            .lookup_sequence(Mode::Normal, &keys)
            .expect("Q 默认应已绑定");
        assert!(
            matches!(before, KeyTrie::MappableCommand(_)),
            "应该是叶子而不是前缀: {before:?}"
        );
        assert!(
            keymaps.binding_owner(Mode::Normal, &keys).is_none(),
            "默认键没有插件属主"
        );
        assert!(plugin_owner(Mode::Normal, &label).is_none());

        // 插件抢这个键
        let cmd: MappableCommand = "wclose".parse().unwrap();
        keymaps.insert_binding_owned(Mode::Normal, &keys, cmd, Some("demo"));
        assert_eq!(
            keymaps.binding_owner(Mode::Normal, &keys).as_deref(),
            Some("demo"),
            "Keymaps 侧属主"
        );
        assert_eq!(
            plugin_owner(Mode::Normal, &label).as_deref(),
            Some("demo"),
            "全局快照（`:keys` 读它）"
        );
        // `:keys` 的可见性：抢来的键必须出现在运行时快照里
        let snapshot = runtime_keymap(Mode::Normal);
        assert!(
            snapshot.search(&keys).is_some(),
            "插件绑定应进 runtime 快照（否则 :keys 里根本看不到）"
        );

        // 解绑 ⇒ 属主与标注一起消失
        keymaps.remove_binding(Mode::Normal, &keys);
        assert!(keymaps.binding_owner(Mode::Normal, &keys).is_none());
        assert!(
            plugin_owner(Mode::Normal, &label).is_none(),
            "标注必须一起清"
        );
    }

    /// `describe_override`：三种形态各说清一句话，同一条命令重复绑不算覆盖
    #[test]
    fn describe_override_messages() {
        let keymaps = Keymaps::new(default());
        let keys: Vec<KeyEvent> = vec!["Q".parse().unwrap()];
        let other: MappableCommand = "wclose".parse().unwrap();

        let msg = keymaps
            .describe_override(Mode::Normal, &keys, &other)
            .expect("`Q` 有内置绑定 ⇒ 应判为覆盖");
        assert!(msg.contains("原 `:"), "要点出被顶掉的命令: {msg}");

        // 绑同一条命令 ⇒ 不算覆盖（reload 重放就是这种情况，不该反复提示）
        let same: MappableCommand = "record_macro".parse().unwrap();
        let existing = match keymaps.lookup_sequence(Mode::Normal, &keys).unwrap() {
            KeyTrie::MappableCommand(c) => c,
            other => panic!("Q 应是叶子: {other:?}"),
        };
        assert!(
            keymaps
                .describe_override(Mode::Normal, &keys, &existing)
                .is_none(),
            "同命令重复绑不该算覆盖: {}",
            same.name()
        );

        // 未绑定的序列 ⇒ 不算覆盖（不假设任何键"默认未绑"，这里挑一个确实没定义的：z 9）
        let free: Vec<KeyEvent> = vec!["z".parse().unwrap(), "9".parse().unwrap()];
        assert!(keymaps
            .describe_override(Mode::Normal, &free, &other)
            .is_none());
    }

    /// 去重表：同一条覆盖只提示一次（`:plugin-reload` 会重放绑定，否则每次都弹）
    #[test]
    fn override_notice_is_deduplicated() {
        let id = format!("Normal:w:demo:test-{}", std::process::id());
        assert!(note_new_override(&id), "第一次应提示");
        assert!(!note_new_override(&id), "第二次应静默");
    }

    #[test]
    fn keytrie_to_json_exports_nodes_and_leaves() {
        let keymaps = Keymaps::new(default());
        let g: KeyEvent = "g".parse().unwrap();
        let json = keymaps
            .lookup_sequence(Mode::Normal, &[g])
            .expect("默认 g 是前缀节点")
            .to_json();
        assert!(
            json.get("g").and_then(|v| v.as_str()).is_some(),
            "gg 应导出成 g → :... 命令串: {json}"
        );

        let x: KeyEvent = "x".parse().unwrap();
        let leaf = keymaps
            .lookup_sequence(Mode::Normal, &[x])
            .expect("默认 x 是叶子");
        let leaf_json = leaf.to_json();
        assert!(
            leaf_json.is_string() || leaf_json.is_array(),
            "叶子应是命令串或命令数组: {leaf_json}"
        );
    }
}
