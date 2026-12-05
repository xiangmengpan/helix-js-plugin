//! Phase 5: JS 层变量存储。
//!
//! 这里刻意不复用 Rust 的 `Config`: `helix.var.*` 只保存脚本自己的
//! JSON 值，作用域是 global/buffer/window/pane/content。对象关闭或插件
//! 卸载时按需清理，不把变量写回核心配置。

use std::collections::HashMap;

use serde_json::{json, Value};

use super::{ObjectKey, ObjectKind, ObjectRef};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum VarScope {
    Global,
    Buffer(u64),
    Window(u64),
    Pane(u64),
    Content(u64),
}

impl VarScope {
    pub(crate) fn scope_str(&self) -> String {
        match self {
            Self::Global => "global".into(),
            Self::Buffer(id) => format!("buffer:{id}"),
            Self::Window(id) => format!("window:{id}"),
            Self::Pane(id) => format!("pane:{id}"),
            Self::Content(id) => format!("content:{id}"),
        }
    }

    pub(crate) fn object_kind_key(&self) -> Option<(ObjectKind, ObjectKey)> {
        match self {
            Self::Global => None,
            Self::Buffer(id) => Some((ObjectKind::Buffer, ObjectKey::Num(*id))),
            Self::Window(id) => Some((ObjectKind::Window, ObjectKey::Num(*id))),
            Self::Pane(id) => Some((ObjectKind::Pane, ObjectKey::Num(*id))),
            Self::Content(id) => Some((ObjectKind::Content, ObjectKey::Num(*id))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct VarKey {
    pub(crate) scope: VarScope,
    pub(crate) name: String,
}

impl VarKey {
    pub(crate) fn new(scope: VarScope, name: impl Into<String>) -> Self {
        Self {
            scope,
            name: name.into(),
        }
    }

    pub(crate) fn id(&self) -> String {
        format!("{}/{}", self.scope.scope_str(), self.name)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct VarEntry {
    pub(crate) value: Value,
    pub(crate) owner: Option<String>,
    pub(crate) generation: u64,
}

#[derive(Default)]
pub(crate) struct VarStore {
    entries: HashMap<VarKey, VarEntry>,
    next_generation: u64,
}

impl VarStore {
    fn next_generation(&mut self) -> u64 {
        let generation = self.next_generation.max(1);
        self.next_generation = generation.wrapping_add(1);
        generation
    }

    pub(crate) fn set(&mut self, key: VarKey, value: Value, owner: Option<String>) -> ObjectRef {
        let generation = self
            .entries
            .get(&key)
            .map(|entry| entry.generation)
            .unwrap_or_else(|| self.next_generation());
        self.entries.insert(
            key.clone(),
            VarEntry {
                value,
                owner,
                generation,
            },
        );
        ObjectRef {
            kind: ObjectKind::Var,
            key: ObjectKey::Str(key.id()),
            generation,
        }
    }

    pub(crate) fn get(&self, key: &VarKey) -> Option<&Value> {
        self.entries.get(key).map(|entry| &entry.value)
    }

    pub(crate) fn unset(&mut self, key: &VarKey) -> bool {
        self.entries.remove(key).is_some()
    }

    pub(crate) fn list(&self, scope: Option<&VarScope>) -> Vec<Value> {
        let mut values: Vec<(VarKey, &VarEntry)> = self
            .entries
            .iter()
            .filter(|(key, _)| scope.is_none_or(|scope| &key.scope == scope))
            .map(|(key, entry)| (key.clone(), entry))
            .collect();
        values.sort_by(|a, b| a.0.cmp(&b.0));
        values
            .into_iter()
            .map(|(key, entry)| {
                json!({
                    "name": key.name,
                    "scope": key.scope.scope_str(),
                    "value": entry.value,
                    "owner": entry.owner,
                })
            })
            .collect()
    }

    pub(crate) fn refs(&self, scope: Option<&VarScope>) -> Vec<Value> {
        let mut refs: Vec<(VarKey, u64)> = self
            .entries
            .iter()
            .filter(|(key, _)| scope.is_none_or(|scope| &key.scope == scope))
            .map(|(key, entry)| (key.clone(), entry.generation))
            .collect();
        refs.sort_by(|a, b| a.0.cmp(&b.0));
        refs.into_iter()
            .map(|(key, generation)| {
                ObjectRef {
                    kind: ObjectKind::Var,
                    key: ObjectKey::Str(key.id()),
                    generation,
                }
                .to_json()
            })
            .collect()
    }

    pub(crate) fn ref_for(&self, key: &VarKey) -> Option<ObjectRef> {
        self.entries.get(key).map(|entry| ObjectRef {
            kind: ObjectKind::Var,
            key: ObjectKey::Str(key.id()),
            generation: entry.generation,
        })
    }

    pub(crate) fn find_by_id(&self, id: &str) -> Option<ObjectRef> {
        self.entries
            .iter()
            .find(|(key, _)| key.id() == id)
            .map(|(key, entry)| ObjectRef {
                kind: ObjectKind::Var,
                key: ObjectKey::Str(key.id()),
                generation: entry.generation,
            })
    }

    pub(crate) fn describe(&self, object: &ObjectRef) -> Result<Value, String> {
        if object.kind != ObjectKind::Var {
            return Err(format!("{} is not a var handle", object.kind.as_str()));
        }
        let ObjectKey::Str(id) = &object.key else {
            return Err("var id must be a string".into());
        };
        let (key, entry) = self
            .entries
            .iter()
            .find(|(key, _)| key.id() == *id)
            .ok_or_else(|| format!("unknown var object: id={id}, gen={}", object.generation))?;
        if entry.generation != object.generation {
            return Err(format!(
                "var handle is stale: id={id}, gen={}, current_gen={}",
                object.generation, entry.generation
            ));
        }
        Ok(json!({
            "kind": "var",
            "id": id,
            "gen": entry.generation,
            "alive": true,
            "name": key.name,
            "scope": key.scope.scope_str(),
            "value": entry.value,
            "owner": entry.owner,
        }))
    }

    pub(crate) fn alive(&self, object: &ObjectRef) -> bool {
        self.describe(object).is_ok()
    }

    pub(crate) fn relations(&self, object: &ObjectRef) -> Result<Value, String> {
        self.describe(object)?;
        Ok(json!({
            "buffer_ids": [],
            "window_ids": [],
            "pane_ids": [],
        }))
    }

    pub(crate) fn remove_owner(&mut self, name: &str) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, entry| entry.owner.as_deref() != Some(name));
        before - self.entries.len()
    }

    /// 对象关闭后，下一次 JS 读取时清掉挂在它上面的变量。
    /// global 变量不参与 prune。
    pub(crate) fn prune(&mut self, registry: &super::ObjectRegistry) {
        self.entries.retain(|key, _| {
            let Some((kind, object_key)) = key.scope.object_kind_key() else {
                return true;
            };
            registry.alive_key(kind, &object_key)
        });
    }
}
