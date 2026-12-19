//! Shared reload diagnostics for config refresh and plugin reloads.
//!
//! Both `:config-reload` and `:plugin-reload` / `helix.reload_plugins()` report the
//! same way: collect warnings/errors/messages, pick one severity (error > warning >
//! info), log every warning/error, and write one summary to the status line without
//! overwriting a more severe outcome.

use helix_core::diagnostic::Severity;
use helix_view::Editor;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReloadKind {
    Config { origin: &'static str },
    Plugins { base: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReloadReport {
    pub kind: ReloadKind,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub messages: Vec<String>,
    pub replayed_bindings: usize,
}

impl ReloadReport {
    pub fn config(
        origin: &'static str,
        warnings: Vec<String>,
        errors: Vec<String>,
        replayed_bindings: usize,
    ) -> Self {
        Self {
            kind: ReloadKind::Config { origin },
            warnings,
            errors,
            messages: Vec::new(),
            replayed_bindings,
        }
    }

    pub fn plugins(
        base: impl Into<String>,
        messages: Vec<String>,
        warnings: Vec<String>,
        errors: Vec<String>,
    ) -> Self {
        Self {
            kind: ReloadKind::Plugins { base: base.into() },
            warnings,
            errors,
            messages,
            replayed_bindings: 0,
        }
    }

    pub fn severity(&self) -> Severity {
        if !self.errors.is_empty() {
            Severity::Error
        } else if !self.warnings.is_empty() {
            Severity::Warning
        } else {
            Severity::Info
        }
    }

    /// One-line summary used as the status-line payload.
    pub fn summary(&self) -> String {
        match &self.kind {
            ReloadKind::Config { origin } => format!(
                "Config refreshed (source: {}; {} plugin bindings replayed; {} warnings, {} errors)",
                origin,
                self.replayed_bindings,
                self.warnings.len(),
                self.errors.len()
            ),
            ReloadKind::Plugins { base } => {
                if let Some(first) = self.errors.first() {
                    format!("{base}; {} config error(s): {first}", self.errors.len())
                } else if let Some(first) = self.warnings.first() {
                    format!("{base}; {} warning(s): {first}", self.warnings.len())
                } else if !self.messages.is_empty() {
                    format!("{base} · {}", self.messages.join(" "))
                } else {
                    base.clone()
                }
            }
        }
    }

    /// Text for the status line; config reports append the first detail after the
    /// count summary, plugin reports already embed their first diagnostic.
    pub fn display_text(&self) -> String {
        match &self.kind {
            ReloadKind::Config { .. } => {
                match self.errors.first().or_else(|| self.warnings.first()) {
                    Some(detail) => format!("{}: {detail}", self.summary()),
                    None => self.summary(),
                }
            }
            ReloadKind::Plugins { .. } => self.summary(),
        }
    }

    /// Log all diagnostics to the editor log, then apply the worst-severity status.
    pub fn apply_to_editor(&self, editor: &mut Editor, log_target: &str) {
        for warning in &self.warnings {
            log::warn!("{log_target}: {warning}");
        }
        for error in &self.errors {
            log::error!("{log_target}: {error}");
        }
        let text = self.display_text();
        match self.severity() {
            Severity::Error => editor.set_error(text),
            Severity::Warning => editor.set_warning(text),
            _ => editor.set_status(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_summary_includes_origin_counts_and_first_detail() {
        let report = ReloadReport::config(
            "init.js setup",
            vec!["warn a".into()],
            vec!["bad key".into()],
            3,
        );
        assert_eq!(
            report.summary(),
            "Config refreshed (source: init.js setup; 3 plugin bindings replayed; 1 warnings, 1 errors)"
        );
        assert_eq!(report.severity(), Severity::Error);
        assert_eq!(
            report.display_text(),
            format!("{}: bad key", report.summary())
        );
    }

    #[test]
    fn plugin_summary_prefers_errors_then_warnings_then_messages() {
        let ok = ReloadReport::plugins(
            "plugins reloaded",
            vec!["one".into()],
            Vec::new(),
            Vec::new(),
        );
        assert_eq!(ok.summary(), "plugins reloaded · one");
        assert_eq!(ok.severity(), Severity::Info);

        let warning = ReloadReport::plugins(
            "plugins reloaded",
            vec!["one".into()],
            vec!["warn".into()],
            Vec::new(),
        );
        assert_eq!(warning.summary(), "plugins reloaded; 1 warning(s): warn");
        assert_eq!(warning.severity(), Severity::Warning);
        assert_eq!(
            warning.display_text(),
            "plugins reloaded; 1 warning(s): warn"
        );

        let error = ReloadReport::plugins(
            "plugin 'x' reloaded",
            Vec::new(),
            Vec::new(),
            vec!["bad.key".into()],
        );
        assert_eq!(
            error.summary(),
            "plugin 'x' reloaded; 1 config error(s): bad.key"
        );
        assert_eq!(error.severity(), Severity::Error);
        assert_eq!(error.display_text(), error.summary());

        let plain = ReloadReport::plugins("plugins reloaded", Vec::new(), Vec::new(), Vec::new());
        assert_eq!(plain.summary(), "plugins reloaded");
    }
}
