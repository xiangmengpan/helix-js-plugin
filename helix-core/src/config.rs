use helix_loader::workspace_trust::WorkspaceTrust;

use crate::syntax::{
    config::{Configuration, LanguageConfiguration},
    Loader, LoaderError,
};

/// Language configuration based on built-in languages.toml.
pub fn default_lang_config() -> Configuration {
    helix_loader::config::default_lang_config()
        .try_into()
        .expect("Could not deserialize built-in languages.toml")
}

/// Language configuration loader based on built-in languages.toml.
pub fn default_lang_loader() -> Loader {
    Loader::new(default_lang_config()).expect("Could not compile loader for default config")
}

#[derive(Debug)]
pub enum LanguageLoaderError {
    DeserializeError(toml::de::Error),
    ConfigError(toml::de::Error, String),
    LoaderError(LoaderError),
    /// `init.js` 的 `helix.setup({ languages, "language-servers" })` 结构不合法。
    InvalidSetup(String),
}

impl std::fmt::Display for LanguageLoaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DeserializeError(err) => write!(f, "Failed to parse language config: {err}"),
            Self::ConfigError(err, context) => {
                write!(f, "Failed to parse language config {context}: {err}")
            }
            Self::LoaderError(err) => write!(f, "Failed to compile language config: {err}"),
            Self::InvalidSetup(err) => write!(f, "Invalid init.js language setup: {err}"),
        }
    }
}

impl std::error::Error for LanguageLoaderError {}

/// Language configuration based on user configured languages.toml.
pub fn user_lang_config(trust: &WorkspaceTrust) -> Result<Configuration, toml::de::Error> {
    helix_loader::config::user_lang_config(trust)?.try_into()
}

/// Language configuration loader based on user configured languages.toml.
pub fn user_lang_loader(trust: &WorkspaceTrust) -> Result<Loader, LanguageLoaderError> {
    user_lang_loader_with_setup(trust, None)
}

/// 在 `languages.toml`（含受信任 workspace）之上叠加 init.js 的
/// `helix.setup({ languages, "language-servers" })`，返回合并后的
/// [`Configuration`]（尚未编译成 [`Loader`]）。
///
/// 叠加发生在文件合并之后 ⇒ init.js 优先。普通 grammar 仍按 `languages.toml`
/// 的 `[[grammar]]` / `[grammar]` 处理；本函数只改语言/服务器定义，不负责安装。
pub fn user_lang_config_with_setup(
    trust: &WorkspaceTrust,
    setup: Option<&serde_json::Value>,
) -> Result<Configuration, LanguageLoaderError> {
    let mut config_val = helix_loader::config::user_lang_config(trust)
        .map_err(LanguageLoaderError::DeserializeError)?;

    if let Some(setup) = setup {
        config_val = helix_loader::config::apply_setup_overlay(config_val, setup)
            .map_err(LanguageLoaderError::InvalidSetup)?;
    }

    config_from_toml(config_val)
}

fn config_from_toml(config_val: toml::Value) -> Result<Configuration, LanguageLoaderError> {
    config_val.clone().try_into().map_err(|e| {
        if let Some(languages) = config_val.get("language").and_then(|v| v.as_array()) {
            for lang in languages.iter() {
                let res: Result<LanguageConfiguration, _> = lang.clone().try_into();
                if let Err(inner_err) = res {
                    let context = match lang.get("name") {
                        Some(name) => format!("for language {}", name),
                        None => "for unknown language".to_owned(),
                    };
                    return LanguageLoaderError::ConfigError(inner_err, context);
                }
            }
        }
        LanguageLoaderError::ConfigError(e, String::new())
    })
}

/// 语言配置 loader：`user_lang_config_with_setup` 的 [`Loader`] 版本。
pub fn user_lang_loader_with_setup(
    trust: &WorkspaceTrust,
    setup: Option<&serde_json::Value>,
) -> Result<Loader, LanguageLoaderError> {
    let config = user_lang_config_with_setup(trust, setup)?;
    Loader::new(config).map_err(LanguageLoaderError::LoaderError)
}

/// 把 init.js 的对象式语言配置转成 `languages.toml` 的数组式叠加层：
///
/// ```js
/// helix.setup({
///   languages: {
///     rust: { "file-types": ["rs"], "language-servers": ["rust-analyzer"] },
///   },
///   "language-servers": {
///     "rust-analyzer": { command: "rust-analyzer" },
///   },
/// });
/// ```
///
/// 语言名由**对象键**决定；语言对象里再写 `name` 会报错，避免两处不一致。
#[cfg(test)]
fn language_overlay_from_setup(setup: &serde_json::Value) -> Result<Option<toml::Value>, String> {
    helix_loader::config::setup_lang_overlay(setup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn language_overlay_maps_object_languages_and_servers() {
        let setup = json!({
            "languages": {
                "rust": {
                    "file-types": ["rs"],
                    "language-servers": ["ra"]
                }
            },
            "language-servers": {
                "ra": { "command": "rust-analyzer" }
            }
        });
        let overlay = language_overlay_from_setup(&setup).unwrap().unwrap();
        let languages = overlay.get("language").unwrap().as_array().unwrap();
        assert_eq!(languages.len(), 1);
        assert_eq!(languages[0].get("name").unwrap().as_str(), Some("rust"));
        assert_eq!(
            languages[0].get("file-types").unwrap().as_array().unwrap()[0].as_str(),
            Some("rs")
        );
        assert_eq!(
            overlay
                .get("language-server")
                .unwrap()
                .get("ra")
                .unwrap()
                .get("command")
                .unwrap()
                .as_str(),
            Some("rust-analyzer")
        );
    }

    #[test]
    fn language_overlay_merges_by_name_and_appends_new_languages() {
        let base: toml::Value = toml::from_str(
            r#"
            [[language]]
            name = "rust"
            file-types = ["rs"]
            comment-token = "//"
            "#,
        )
        .unwrap();
        let overlay = language_overlay_from_setup(&json!({
            "languages": {
                "rust": { "language-servers": ["ra"] },
                "zig": { "file-types": ["zig"] }
            }
        }))
        .unwrap()
        .unwrap();
        let merged = helix_loader::merge_toml_values(base, overlay, 3);
        let languages = merged.get("language").unwrap().as_array().unwrap();
        let rust = languages
            .iter()
            .find(|language| language.get("name").unwrap().as_str() == Some("rust"))
            .unwrap();
        assert_eq!(rust.get("comment-token").unwrap().as_str(), Some("//"));
        assert_eq!(
            rust.get("language-servers").unwrap().as_array().unwrap()[0].as_str(),
            Some("ra")
        );
        assert!(languages
            .iter()
            .any(|language| language.get("name").unwrap().as_str() == Some("zig")));
    }

    #[test]
    fn language_overlay_rejects_ambiguous_or_wrong_shapes() {
        assert!(language_overlay_from_setup(&json!({
            "languages": { "rust": { "name": "rust" } }
        }))
        .is_err());
        assert!(language_overlay_from_setup(&json!({
            "languages": { "rust": "not-an-object" }
        }))
        .is_err());
        assert!(language_overlay_from_setup(&json!({
            "language-servers": "not-an-object"
        }))
        .is_err());
        assert!(language_overlay_from_setup(&json!({
            "languages": []
        }))
        .is_err());
    }

    #[test]
    fn config_with_setup_applies_language_overlay() {
        let base: toml::Value = toml::from_str(
            r#"
            [[language]]
            name = "rust"
            scope = "source.rust"
            file-types = ["rs"]
            comment-token = "//"
            "#,
        )
        .unwrap();
        let setup = json!({
            "languages": {
                "rust": { "language-servers": ["ra"] },
                "zig": { "scope": "source.zig", "file-types": ["zig"] }
            },
            "language-servers": {
                "ra": { "command": "rust-analyzer" }
            }
        });

        let merged = helix_loader::config::apply_setup_overlay(base, &setup).unwrap();
        let config = config_from_toml(merged).unwrap();

        let rust = config
            .language
            .iter()
            .find(|language| language.language_id == "rust")
            .unwrap();
        assert_eq!(rust.language_servers[0].name, "ra");
        assert_eq!(config.language_server["ra"].command, "rust-analyzer");
        assert!(config
            .language
            .iter()
            .any(|language| language.language_id == "zig"));
    }
}
