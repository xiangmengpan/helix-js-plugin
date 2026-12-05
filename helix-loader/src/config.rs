use std::str::from_utf8;

use crate::workspace_trust::{TrustQuery, WorkspaceTrust};

/// Default built-in languages.toml.
pub fn default_lang_config() -> toml::Value {
    let default_config = include_bytes!("../../languages.toml");
    toml::from_str(from_utf8(default_config).unwrap())
        .expect("Could not parse built-in languages.toml to valid toml")
}

/// User configured languages.toml file, merged with the default config.
///
/// Workspace-local `.helix/languages.toml` is merged in only when the current
/// workspace is trusted for [`TrustQuery::LocalConfig`].
pub fn user_lang_config(trust: &WorkspaceTrust) -> Result<toml::Value, toml::de::Error> {
    let global_config = crate::lang_config_file();
    let workspace_config = crate::workspace_lang_config_file();
    // 生成层：server-manager 的受管语言挂接。放在用户配置之后合并，
    // 保持旧行为（受管段原先追加在用户 languages.toml 末尾）。
    let managed_config = crate::managed_lang_config_file();

    let files = if trust.query_current(TrustQuery::LocalConfig).is_trusted() {
        vec![global_config, workspace_config, managed_config]
    } else {
        vec![global_config, managed_config]
    };

    let config = files
        .iter()
        .filter_map(|file| {
            std::fs::read_to_string(file)
                .map(|config| toml::from_str(&config))
                .ok()
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .fold(default_lang_config(), |a, b| {
            crate::merge_toml_values(a, b, 3)
        });

    Ok(config)
}

/// 把 `init.js` 的 `helix.setup({...})` 中与语言/语法相关的段转成
/// `languages.toml` 的叠加层。
///
/// 支持：
/// - `languages`: `{ rust: { ... } }` -> `[[language]]`（对象键即语言名）
/// - `language-servers`: `{ ra: { ... } }` -> `[language-server]`
/// - `grammars`: `{ rust: { source: { git, rev } } }` -> `[[grammar]]`
///   （也接受 `{ rust: { git, rev } }` 简写，自动包成 `source`）
/// - `use-grammars`: `{ only: [...] } | { except: [...] }`
///
/// 语言/语法名由对象键决定，对象里再写 `name` 会报错，避免两处不一致。
pub fn setup_lang_overlay(setup: &serde_json::Value) -> Result<Option<toml::Value>, String> {
    use serde_json::Value as Json;
    use toml::Value as Toml;

    let Some(obj) = setup.as_object() else {
        return Err("顶层必须是对象".to_string());
    };

    let mut out = toml::Table::new();

    if let Some(languages) = obj.get("languages") {
        let Some(languages) = languages.as_object() else {
            return Err("languages 必须是 { 语言名: { ... } } 对象".to_string());
        };
        let mut items = Vec::with_capacity(languages.len());
        for (name, value) in languages {
            let Some(mut table) = value.as_object().cloned() else {
                return Err(format!("languages.{name} 必须是对象"));
            };
            if table.contains_key("name") {
                return Err(format!(
                    "languages.{name} 不要再写 name；对象键已经是语言名"
                ));
            }
            table.insert("name".to_string(), Json::String(name.clone()));
            let item = Toml::try_from(Json::Object(table))
                .map_err(|err| format!("languages.{name} 无法转成 TOML: {err}"))?;
            items.push(item);
        }
        out.insert("language".to_string(), Toml::Array(items));
    }

    if let Some(servers) = obj.get("language-servers") {
        let value = Toml::try_from(servers.clone())
            .map_err(|err| format!("language-servers 无法转成 TOML: {err}"))?;
        if !value.is_table() {
            return Err("language-servers 必须是对象".to_string());
        }
        out.insert("language-server".to_string(), value);
    }

    if let Some(grammars) = obj.get("grammars") {
        let Some(grammars) = grammars.as_object() else {
            return Err("grammars 必须是 { 语法名: { source: {...} } } 对象".to_string());
        };
        let mut items = Vec::with_capacity(grammars.len());
        for (name, value) in grammars {
            let Some(mut table) = value.as_object().cloned() else {
                return Err(format!("grammars.{name} 必须是对象"));
            };
            if table.contains_key("name") {
                return Err(format!("grammars.{name} 不要再写 name；对象键已经是语法名"));
            }

            // 简写：`{ rust: { git, rev, subpath } }` -> `{ source: { ... } }`
            if !table.contains_key("source") {
                let shorthand = ["git", "path"].iter().any(|key| table.contains_key(*key));
                if !shorthand {
                    return Err(format!(
                        "grammars.{name} 需要 source，或直接写 git/path 简写"
                    ));
                }
                let mut source = serde_json::Map::new();
                for key in ["git", "path", "rev", "subpath"] {
                    if let Some(value) = table.remove(key) {
                        source.insert(key.to_string(), value);
                    }
                }
                table.insert("source".to_string(), Json::Object(source));
            } else if table.keys().any(|key| key != "source") {
                return Err(format!(
                    "grammars.{name} 写了 source 后不要再写 git/path/rev"
                ));
            }

            table.insert("name".to_string(), Json::String(name.clone()));
            let item = Toml::try_from(Json::Object(table))
                .map_err(|err| format!("grammars.{name} 无法转成 TOML: {err}"))?;
            items.push(item);
        }
        out.insert("grammar".to_string(), Toml::Array(items));
    }

    if let Some(selection) = obj.get("use-grammars") {
        let Some(table) = selection.as_object() else {
            return Err("use-grammars 必须是 { only: [...] } 或 { except: [...] }".to_string());
        };
        let has_only = table.contains_key("only");
        let has_except = table.contains_key("except");
        if has_only == has_except {
            return Err("use-grammars 必须且只能有 only / except 之一".to_string());
        }
        let value = Toml::try_from(selection.clone())
            .map_err(|err| format!("use-grammars 无法转成 TOML: {err}"))?;
        out.insert("use-grammars".to_string(), value);
    }

    if out.is_empty() {
        Ok(None)
    } else {
        Ok(Some(Toml::Table(out)))
    }
}

/// 在已合并的 `languages.toml` 上应用 `setup_lang_overlay`。
///
/// `grammars` / `languages` / `language-servers` 按既有 `merge_toml_values`
/// 规则合并（数组按 `name`）；`use-grammars` 是整体替换，避免 `only` 与
/// 内置的 `except` 混在一起导致反序列化失败。
pub fn apply_setup_overlay(
    config: toml::Value,
    setup: &serde_json::Value,
) -> Result<toml::Value, String> {
    let Some(mut overlay) = setup_lang_overlay(setup)? else {
        return Ok(config);
    };
    let selection = overlay
        .as_table_mut()
        .and_then(|table| table.remove("use-grammars"));
    let mut merged = crate::merge_toml_values(config, overlay, 3);
    if let Some(selection) = selection {
        let Some(table) = merged.as_table_mut() else {
            return Err("languages.toml 顶层不是表".to_string());
        };
        table.insert("use-grammars".to_string(), selection);
    }
    Ok(merged)
}

#[cfg(test)]
mod setup_overlay_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn setup_overlay_maps_languages_servers_grammars_and_selection() {
        let overlay = setup_lang_overlay(&json!({
            "languages": {
                "rust": { "file-types": ["rs"], "language-servers": ["ra"] },
            },
            "language-servers": {
                "ra": { "command": "rust-analyzer" },
            },
            "grammars": {
                "rust": { "source": { "git": "https://example/rust", "rev": "abc" } },
            },
            "use-grammars": { "only": ["rust"] },
        }))
        .unwrap()
        .unwrap();

        assert_eq!(overlay["language"][0]["name"].as_str(), Some("rust"));
        assert_eq!(
            overlay["language-server"]["ra"]["command"].as_str(),
            Some("rust-analyzer")
        );
        assert_eq!(overlay["grammar"][0]["name"].as_str(), Some("rust"));
        assert_eq!(overlay["grammar"][0]["source"]["rev"].as_str(), Some("abc"));
        assert_eq!(overlay["use-grammars"]["only"][0].as_str(), Some("rust"));
    }

    #[test]
    fn setup_overlay_accepts_shorthand_grammar_source() {
        let overlay = setup_lang_overlay(&json!({
            "grammars": {
                "rust": { "git": "https://example/rust", "rev": "abc", "subpath": "grammar" },
            },
        }))
        .unwrap()
        .unwrap();

        assert_eq!(
            overlay["grammar"][0]["source"]["git"].as_str(),
            Some("https://example/rust")
        );
        assert_eq!(
            overlay["grammar"][0]["source"]["subpath"].as_str(),
            Some("grammar")
        );
    }

    #[test]
    fn setup_overlay_rejects_bad_grammar_shapes() {
        assert!(setup_lang_overlay(&json!({ "grammars": { "rust": {} } })).is_err());
        assert!(setup_lang_overlay(&json!({
            "grammars": { "rust": { "name": "rust", "git": "x" } }
        }))
        .is_err());
        assert!(setup_lang_overlay(&json!({
            "grammars": { "rust": { "source": { "git": "x" }, "git": "y" } }
        }))
        .is_err());
        assert!(setup_lang_overlay(&json!({
            "use-grammars": { "only": ["rust"], "except": ["python"] }
        }))
        .is_err());
    }

    #[test]
    fn apply_overlay_merges_grammars_and_replaces_selection() {
        let base: toml::Value = toml::from_str(
            r#"
use-grammars = { except = ["wren"] }

[[grammar]]
name = "rust"
source = { git = "https://example/old", rev = "old" }
"#,
        )
        .unwrap();

        let merged = apply_setup_overlay(
            base,
            &json!({
                "grammars": {
                    "rust": { "source": { "git": "https://example/new", "rev": "new" } },
                    "python": { "source": { "git": "https://example/python", "rev": "p" } },
                },
                "use-grammars": { "only": ["rust"] },
            }),
        )
        .unwrap();

        let grammars = merged["grammar"].as_array().unwrap();
        assert_eq!(grammars.len(), 2);
        let rust = grammars
            .iter()
            .find(|g| g["name"].as_str() == Some("rust"))
            .expect("rust grammar");
        assert_eq!(rust["source"]["git"].as_str(), Some("https://example/new"));

        // `only` 整体替换掉内置的 `except`，而不是把两者合并。
        assert_eq!(merged["use-grammars"]["only"][0].as_str(), Some("rust"));
        assert!(merged["use-grammars"].get("except").is_none());
    }
}
