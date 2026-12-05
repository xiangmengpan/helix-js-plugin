//! JS 侧统一对象模型的 Phase 0：对象身份 + 注册表 + 只读查询。
//!
//! 这里刻意**不**暴露 Rust 的 `Document` / `View` / `LayoutTree`。JS 拿到的是
//! `{ kind, id, gen }` 引用；真正的读取走宿主快照，写入以后统一排队成 `UiRequest`。
//! 这样对象生命周期、跨宿主隔离和“JS 不进每帧热路径”都还能守住。

use std::collections::HashMap;
use std::collections::HashSet;

use serde_json::{json, Value};

pub(crate) mod var;

pub(crate) use var::VarStore;

/// 统一对象类型。Command/Keymap/Var 通过各自命名空间读取；Content 用来让
/// 隐藏/可见内容也拥有稳定的 `{kind,id,gen}` 引用。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ObjectKind {
    Buffer,
    Window,
    Pane,
    Content,
    Command,
    Keymap,
    Var,
}

impl ObjectKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Buffer => "buffer",
            Self::Window => "window",
            Self::Pane => "pane",
            Self::Content => "content",
            Self::Command => "command",
            Self::Keymap => "keymap",
            Self::Var => "var",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "buffer" => Some(Self::Buffer),
            "window" => Some(Self::Window),
            "pane" => Some(Self::Pane),
            "content" => Some(Self::Content),
            "command" => Some(Self::Command),
            "keymap" => Some(Self::Keymap),
            "var" => Some(Self::Var),
            _ => None,
        }
    }

    pub(crate) fn all() -> [Self; 7] {
        [
            Self::Buffer,
            Self::Window,
            Self::Pane,
            Self::Content,
            Self::Command,
            Self::Keymap,
            Self::Var,
        ]
    }
}

/// 对象 id：buffer/pane/window 现在是数字；command/keymap/var 以后可以是字符串。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ObjectKey {
    Num(u64),
    Str(String),
}

impl ObjectKey {
    fn to_json(&self) -> Value {
        match self {
            Self::Num(id) => json!(id),
            Self::Str(id) => json!(id),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ObjectRef {
    pub(crate) kind: ObjectKind,
    pub(crate) key: ObjectKey,
    pub(crate) generation: u64,
}

impl ObjectRef {
    pub(crate) fn to_json(&self) -> Value {
        json!({
            "kind": self.kind.as_str(),
            "id": self.key.to_json(),
            "gen": self.generation,
        })
    }
}

struct ObjectEntry {
    generation: u64,
    alive: bool,
    value: Value,
}

fn push_unique(list: &mut Vec<Value>, value: Value) {
    if !list.contains(&value) {
        list.push(value);
    }
}

/// 宿主侧的对象注册表。快照 epoch 变了才重新对账，JS 调用时才做，
/// 不在 helix-term 的每帧路径上解析 JSON。
#[derive(Default)]
pub(crate) struct ObjectRegistry {
    ready: bool,
    epoch: u64,
    entries: HashMap<(ObjectKind, ObjectKey), ObjectEntry>,
    next_generation: u64,
}

impl ObjectRegistry {
    pub(crate) fn needs_reconcile(&self, epoch: u64) -> bool {
        !self.ready || self.epoch != epoch
    }

    fn next_generation(&mut self) -> u64 {
        let generation = self.next_generation.max(1);
        self.next_generation = generation.wrapping_add(1);
        generation
    }

    fn upsert(&mut self, kind: ObjectKind, key: ObjectKey, value: Value) {
        // content 快照自己的 `kind` 是内容种类（terminal/panel/...）；对象层的
        // `kind` 固定是 "content"，所以把原值保留到 `content_kind`。
        let value = if kind == ObjectKind::Content {
            let mut value = value;
            let content_kind = value.get("kind").cloned();
            if let (Some(map), Some(content_kind)) = (value.as_object_mut(), content_kind) {
                map.insert("content_kind".into(), content_kind);
            }
            value
        } else {
            value
        };
        let needs_generation = self
            .entries
            .get(&(kind, key.clone()))
            .is_none_or(|entry| !entry.alive);
        let generation = needs_generation.then(|| self.next_generation());

        if let Some(entry) = self.entries.get_mut(&(kind, key.clone())) {
            if let Some(generation) = generation {
                entry.generation = generation;
            }
            entry.alive = true;
            entry.value = value;
        } else {
            let generation = generation.expect("new object must get a generation");
            self.entries.insert(
                (kind, key),
                ObjectEntry {
                    generation,
                    alive: true,
                    value,
                },
            );
        }
    }

    fn ingest(&mut self, kind: ObjectKind, json: &str, field: &str) {
        let list = serde_json::from_str::<Value>(json)
            .ok()
            .and_then(|root| root.get(field).and_then(Value::as_array).cloned())
            .unwrap_or_default();

        let mut seen = HashSet::new();
        for value in list {
            let Some(id) = value.get("id").and_then(Value::as_u64) else {
                continue;
            };
            let key = ObjectKey::Num(id);
            seen.insert(key.clone());
            self.upsert(kind, key, value);
        }

        let dead: Vec<ObjectKey> = self
            .entries
            .iter()
            .filter(|((entry_kind, key), entry)| {
                *entry_kind == kind && entry.alive && !seen.contains(key)
            })
            .map(|((_, key), _)| key.clone())
            .collect();
        for key in dead {
            if let Some(entry) = self.entries.get_mut(&(kind, key)) {
                entry.alive = false;
            }
        }
    }

    pub(crate) fn reconcile(&mut self, epoch: u64, buffers: &str, windows: &str, panes: &str) {
        if !self.needs_reconcile(epoch) {
            return;
        }
        self.ready = true;
        self.epoch = epoch;
        self.ingest(ObjectKind::Buffer, buffers, "buffers");
        self.ingest(ObjectKind::Window, windows, "windows");
        self.ingest(ObjectKind::Pane, panes, "panes");
        self.ingest(ObjectKind::Content, panes, "contents");
    }

    pub(crate) fn list(&self, kind: ObjectKind) -> Vec<Value> {
        let mut refs: Vec<ObjectRef> = self
            .entries
            .iter()
            .filter(|((entry_kind, _), entry)| *entry_kind == kind && entry.alive)
            .map(|((_, key), entry)| ObjectRef {
                kind,
                key: key.clone(),
                generation: entry.generation,
            })
            .collect();
        refs.sort_by(|a, b| a.key.cmp(&b.key));
        refs.into_iter().map(|r| r.to_json()).collect()
    }

    pub(crate) fn get(&self, kind: ObjectKind, key: &ObjectKey) -> Option<Value> {
        self.entries
            .get(&(kind, key.clone()))
            .filter(|entry| entry.alive)
            .map(|entry| {
                ObjectRef {
                    kind,
                    key: key.clone(),
                    generation: entry.generation,
                }
                .to_json()
            })
    }

    pub(crate) fn alive_key(&self, kind: ObjectKind, key: &ObjectKey) -> bool {
        self.entries
            .get(&(kind, key.clone()))
            .is_some_and(|entry| entry.alive)
    }

    pub(crate) fn current(&self, kind: ObjectKind, current_buffer: Option<u64>) -> Option<Value> {
        match kind {
            ObjectKind::Buffer => current_buffer.and_then(|id| self.get(kind, &ObjectKey::Num(id))),
            ObjectKind::Pane | ObjectKind::Window => {
                let mut objects: Vec<(&ObjectKey, &ObjectEntry)> = self
                    .entries
                    .iter()
                    .filter_map(|((entry_kind, key), entry)| {
                        (*entry_kind == kind && entry.alive).then_some((key, entry))
                    })
                    .collect();
                objects.sort_by(|a, b| a.0.cmp(b.0));
                objects
                    .into_iter()
                    .find(|(_, entry)| {
                        entry
                            .value
                            .get("focused")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                    })
                    .map(|(key, entry)| {
                        ObjectRef {
                            kind,
                            key: key.clone(),
                            generation: entry.generation,
                        }
                        .to_json()
                    })
            }
            _ => None,
        }
    }

    fn entry(&self, object: &ObjectRef) -> Option<&ObjectEntry> {
        self.entries.get(&(object.kind, object.key.clone()))
    }

    fn ensure_alive(&self, object: &ObjectRef) -> Result<&ObjectEntry, String> {
        match self.entry(object) {
            Some(entry) if entry.alive && entry.generation == object.generation => Ok(entry),
            Some(entry) if entry.alive => Err(format!(
                "{} handle is stale: id={}, gen={}, current_gen={}",
                object.kind.as_str(),
                object.key.to_json(),
                object.generation,
                entry.generation
            )),
            Some(_) => Err(format!(
                "{} object is closed: id={}, gen={}",
                object.kind.as_str(),
                object.key.to_json(),
                object.generation
            )),
            None => Err(format!(
                "unknown {} object: id={}, gen={}",
                object.kind.as_str(),
                object.key.to_json(),
                object.generation
            )),
        }
    }

    pub(crate) fn alive(&self, object: &ObjectRef) -> bool {
        self.ensure_alive(object).is_ok()
    }

    /// 校验引用仍然存活；不泄露内部 entry 类型。
    pub(crate) fn validate(&self, object: &ObjectRef) -> Result<(), String> {
        self.ensure_alive(object).map(|_| ())
    }

    pub(crate) fn describe(&self, object: &ObjectRef) -> Result<Value, String> {
        let entry = self.ensure_alive(object)?;
        let mut value = match &entry.value {
            Value::Object(map) => Value::Object(map.clone()),
            other => json!({ "value": other }),
        };
        let map = value
            .as_object_mut()
            .expect("describe always produces an object");
        map.insert("kind".into(), json!(object.kind.as_str()));
        map.insert("id".into(), object.key.to_json());
        map.insert("gen".into(), json!(object.generation));
        map.insert("alive".into(), json!(true));
        Ok(value)
    }

    pub(crate) fn relations(&self, object: &ObjectRef) -> Result<Value, String> {
        let entry = self.ensure_alive(object)?;
        let id = object.key.to_json();
        let mut buffer_ids: Vec<Value> = Vec::new();
        let mut window_ids: Vec<Value> = Vec::new();
        let mut pane_ids: Vec<Value> = Vec::new();

        match object.kind {
            ObjectKind::Buffer => {
                push_unique(&mut buffer_ids, id.clone());
                for ((kind, key), candidate) in &self.entries {
                    if !candidate.alive {
                        continue;
                    }
                    match kind {
                        ObjectKind::Window if candidate.value.get("buffer_id") == Some(&id) => {
                            push_unique(&mut window_ids, key.to_json());
                            if let Some(pane_id) =
                                candidate.value.get("pane_id").and_then(Value::as_u64)
                            {
                                push_unique(&mut pane_ids, json!(pane_id));
                            }
                        }
                        ObjectKind::Pane if candidate.value.get("buffer_id") == Some(&id) => {
                            push_unique(&mut pane_ids, key.to_json());
                        }
                        _ => {}
                    }
                }
            }
            ObjectKind::Window => {
                if let Some(buffer_id) = entry.value.get("buffer_id").and_then(Value::as_u64) {
                    push_unique(&mut buffer_ids, json!(buffer_id));
                }
                if let Some(pane_id) = entry.value.get("pane_id").and_then(Value::as_u64) {
                    push_unique(&mut pane_ids, json!(pane_id));
                }
                push_unique(&mut window_ids, id.clone());
            }
            ObjectKind::Content => {
                if let Some(pane_id) = entry.value.get("pane_id").and_then(Value::as_u64) {
                    push_unique(&mut pane_ids, json!(pane_id));
                }
            }
            ObjectKind::Pane => {
                if let Some(buffer_id) = entry.value.get("buffer_id").and_then(Value::as_u64) {
                    push_unique(&mut buffer_ids, json!(buffer_id));
                }
                for ((kind, key), candidate) in &self.entries {
                    if *kind == ObjectKind::Window
                        && candidate.alive
                        && candidate.value.get("pane_id") == Some(&id)
                    {
                        push_unique(&mut window_ids, key.to_json());
                        if let Some(buffer_id) =
                            candidate.value.get("buffer_id").and_then(Value::as_u64)
                        {
                            push_unique(&mut buffer_ids, json!(buffer_id));
                        }
                    }
                }
                push_unique(&mut pane_ids, id.clone());
                if let Some(leaves) = entry.value.get("leaves").and_then(Value::as_array) {
                    for leaf in leaves {
                        push_unique(&mut pane_ids, leaf.clone());
                    }
                }
            }
            _ => {}
        }

        Ok(json!({
            "buffer_ids": buffer_ids,
            "window_ids": window_ids,
            "pane_ids": pane_ids,
        }))
    }
}
