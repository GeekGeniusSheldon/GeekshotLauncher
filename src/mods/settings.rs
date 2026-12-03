//! A mod's declared settings as the builder reads and writes them (`mod settings <id>`, `--set KEY=JSON`, `--reset KEY`):
//! the launcher keeps no copy of the setting format. A choice is sent by its option's index, never its label; a secret's
//! value is never shown; what the builder says is not editable (a save's, a run's, while the game plays) is shown only.
use super::{
    Screen,
    builder::{args, field, names, word},
};
use crate::ModSetting;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::path::Path;

impl Screen {
    /// The selected mod's settings with their values, read again.
    pub(super) fn load_settings(&mut self, root: &Path) -> Result<()> {
        let id = word(field(self.selected(), "id"))?.to_owned();
        let (result, _) = self.run(root, &args(&["settings", &id]))?;
        self.settings = result["settings"]
            .as_array()
            .context("The builder returned no settings.")?
            .clone();
        self.showing_settings = true;
        Ok(())
    }

    /// A setting saved (`--set id=<json>`), or put back to its default (`--reset id`), then read again.
    pub(super) fn set_setting(
        &mut self,
        root: &Path,
        index: usize,
        value: Option<(String, String)>,
    ) -> Result<()> {
        self.message.clear();
        self.failed = false;
        let setting = self
            .settings
            .get(index)
            .context("Choose a setting first.")?
            .clone();
        ensure!(
            setting["editable"] == true,
            "{}",
            self.words.t("This setting is changed in the game.")
        );
        let id = word(field(self.selected(), "id"))?.to_owned();
        let key = word(field(&setting, "id"))?.to_owned();
        let command = match &value {
            Some((text, pad)) => args(&[
                "settings",
                &id,
                "--set",
                &format!("{key}={}", json(&setting, text, pad)),
            ]),
            None => args(&["settings", &id, "--reset", &key]),
        };
        crate::players::ensure_idle()?;
        self.run(root, &command)?;
        let label = field(&setting, "label");
        let label = if label.is_empty() {
            key.as_str()
        } else {
            label
        };
        self.load_settings(root)?;
        self.message = if setting["restart"] == true {
            self.words
                .f("{0}: changed; it applies at the next start.", &[label])
        } else {
            self.words.f("{0}: changed.", &[label])
        };
        Ok(())
    }

    /// The settings as rows for the page.
    pub(super) fn setting_rows(&self) -> Vec<ModSetting> {
        let w = &self.words;
        self.settings
            .iter()
            .map(|s| {
                let kind = field(s, "type");
                let secret = s["secret"] == true;
                let default = s["is_default"] == true;
                let mut notes = vec![match (field(s, "store"), field(s, "scope")) {
                    ("options", _) => w.t("Kept with this profile's game settings."),
                    ("run", _) => w.t("For this run of the game only: changed in the game."),
                    (_, "global") => w.t("Kept once on this PC."),
                    (_, "profile") => w.t("Kept with this profile."),
                    _ => w.t("Kept with each save: changed in the game."),
                }];
                if s["restart"] == true {
                    notes.push(w.t("Applies at the next start."));
                }
                if !default && !secret {
                    notes.push(w.t("Changed from its default."));
                }
                if secret {
                    notes.push(if default {
                        w.t("No value set.")
                    } else {
                        w.t("A value is set (hidden).")
                    });
                }
                let value = &s["value"];
                let (text, pad) = match kind {
                    "keybind" => (
                        field(value, "key").to_owned(),
                        field(value, "pad").to_owned(),
                    ),
                    _ if secret => (String::new(), String::new()),
                    "toggle" => ((value == true).to_string(), String::new()),
                    "choice" => (value.as_u64().unwrap_or(0).to_string(), String::new()),
                    _ => (shown(s), String::new()),
                };
                let number = |key: &str| s[key].as_f64().map(|n| n.to_string());
                let placeholder = match (kind, number("min"), number("max")) {
                    ("color", ..) => "#rrggbb".to_owned(),
                    ("slider" | "number", Some(lo), Some(hi)) => w.f("{0} to {1}", &[&lo, &hi]),
                    ("number", Some(lo), None) => w.f("at least {0}", &[&lo]),
                    ("number", None, Some(hi)) => w.f("at most {0}", &[&hi]),
                    _ if secret && !default => w.t("Type a new value to replace the one set"),
                    _ if secret => w.t("Type a value"),
                    _ => field(s, "defaultText").to_owned(),
                };
                let unit = field(s, "unit");
                let label = if field(s, "label").is_empty() {
                    field(s, "id")
                } else {
                    field(s, "label")
                };
                ModSetting {
                    label: if unit.is_empty() {
                        label.into()
                    } else {
                        format!("{label} ({unit})").into()
                    },
                    help: field(s, "help").into(),
                    note: notes.join(" ").into(),
                    kind: if matches!(kind, "toggle" | "choice" | "keybind") {
                        kind
                    } else {
                        "field"
                    }
                    .into(),
                    value: text.into(),
                    pad: pad.into(),
                    shown: if secret { String::new() } else { shown(s) }.into(),
                    placeholder: placeholder.into(),
                    options: slint::ModelRc::from(
                        names(&s["options"])
                            .into_iter()
                            .map(slint::SharedString::from)
                            .collect::<Vec<_>>()
                            .as_slice(),
                    ),
                    editable: s["editable"] == true,
                    is_default: default,
                }
            })
            .collect()
    }
}

/// Its value as the menu shows it: the builder's read-only `text` (a choice's option label), else the value's own.
fn shown(setting: &Value) -> String {
    if let Some(text) = setting["text"].as_str() {
        return text.to_owned();
    }
    match &setting["value"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The value as the page holds it, as the JSON `--set` takes (the builder checks it: `bad_args` when it is not one of the
/// setting's values). A choice is its option's index.
pub(super) fn json(setting: &Value, text: &str, pad: &str) -> String {
    let string = |s: &str| Value::String(s.to_owned()).to_string();
    match field(setting, "type") {
        "toggle" => if text == "true" { "true" } else { "false" }.to_owned(),
        "choice" => text
            .trim()
            .parse::<u64>()
            .map_or_else(|_| text.trim().to_owned(), |n| n.to_string()),
        "slider" | "number" => {
            let t = text.trim();
            if let Ok(n) = t.parse::<i64>() {
                return n.to_string();
            }
            t.parse::<f64>()
                .or_else(|_| t.replace(',', ".").parse::<f64>())
                .ok()
                .filter(|n| n.is_finite())
                .map_or_else(|| string(t), |n| serde_json::json!(n).to_string())
        }
        "keybind" => {
            let part = |s: &str| {
                if s.trim().is_empty() {
                    Value::Null
                } else {
                    Value::String(s.trim().to_owned())
                }
            };
            serde_json::json!({"key": part(text), "pad": part(pad)}).to_string()
        }
        _ => string(text),
    }
}
