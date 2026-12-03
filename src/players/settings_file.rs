//! A profile's game settings file, in the form its version's game keeps them.
//!
//! - [`Form::Ini`]: `<profile>/settings.ini`, `key=value` lines (the stable and older games).
//! - [`Form::Toml`]: `<profile>/settings/settings.toml`, one table per mod (Longshot's
//!   docs/dev/reference/profiles.md, "The settings file"), for a game whose build record lists [`FEATURE`]. Before the
//!   game has written it (blank or missing), the game reads an older file into it once: `settings/settings.ini`, which
//!   longshot-builder copies from the profile's `settings.ini` before a start when neither is there
//!   (build_core::settings_folder::choose). The launcher edits the same file the builder's own language does
//!   (build_driver::folder::settings_path), so a change reaches the game's next start.
//!
//! The game writes its settings whole when it saves them, so a change made while it plays the profile is lost: callers
//! check that no game plays it, under the profile's edit lock, which the builder's play takes before it starts the game.
use anyhow::Result;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

/// The game capability (`longshot_build.json`'s `features`, `longshot-builder info`'s `capabilities.game`) that says
/// the game keeps a profile's settings in `settings/settings.toml`.
pub(crate) const FEATURE: &str = "settings_folder";

/// The profile's settings at its top, the older games' (and what the builder copies into `settings/` once).
const INI: &str = "settings.ini";
/// The folder of the game's settings in a profile, and the files in it.
const DIR: &str = "settings";
const TOML: &str = "settings.toml";
/// The table the game keeps its language in (Longshot's game/mods/interface, `game_language`).
const LANGUAGE_TABLE: &str = "[\"system/interface\"]";

/// How a game keeps a profile's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    Ini,
    Toml,
}

impl Form {
    /// The form of the game a build record (`longshot_build.json`) is of: its `features`' [`FEATURE`].
    pub(crate) fn of_record(record: &serde_json::Value) -> Self {
        let listed = record["features"]
            .as_array()
            .is_some_and(|features| features.iter().any(|f| f == FEATURE));
        if listed { Self::Toml } else { Self::Ini }
    }
}

/// The file a change is written to, its own text before (`None`: not there), and the settings the game would read now
/// (the text a change is made to).
pub(crate) struct Current {
    pub path: PathBuf,
    pub own: Option<String>,
    pub text: Option<String>,
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The profile's settings file in `form`, as the game reads it at its next start.
pub(crate) fn current(profile: &Path, form: Form) -> Result<Current> {
    let top = profile.join(INI);
    if form == Form::Ini {
        let own = read(&top)?;
        return Ok(Current {
            path: top,
            text: own.clone(),
            own,
        });
    }
    let dir = profile.join(DIR);
    let toml = dir.join(TOML);
    let written = read(&toml)?;
    if written.as_deref().is_some_and(|t| !t.trim().is_empty()) {
        return Ok(Current {
            path: toml,
            text: written.clone(),
            own: written,
        });
    }
    let ini = dir.join(INI);
    let own = read(&ini)?;
    // (none in the folder yet: the builder copies the profile's top settings.ini in before the start, when there is no
    // settings.toml at all)
    let text = match &own {
        Some(_) => own.clone(),
        None if written.is_none() => read(&top)?,
        None => None,
    };
    Ok(Current {
        path: ini,
        own,
        text,
    })
}

/// Whether the profile has settings of its own, in `form`.
pub(crate) fn has_any(profile: &Path, form: Form) -> bool {
    current(profile, form).is_ok_and(|c| c.text.is_some())
}

/// `text` written whole to `path` (beside it, then moved over), its folder made.
pub(crate) fn write(path: &Path, text: &str) -> Result<()> {
    crate::fsx::atomic_write(
        path,
        None,
        true,
        |file| Ok(file.write_all(text.as_bytes())?),
    )
}

/// `path` put back to `before` (`None`: removed).
pub(crate) fn restore(path: &Path, before: Option<String>) -> Result<()> {
    match before {
        Some(text) => write(path, &text),
        None => match fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        },
    }
}

fn is_toml(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "toml")
}

/// The game's language as the file at `path` holds it (its text `text`): its last `game_language`.
pub(crate) fn language(path: &Path, text: &str) -> Option<String> {
    if !is_toml(path) {
        return text
            .lines()
            .filter_map(|line| line.strip_prefix("game_language="))
            .next_back()
            .map(str::to_owned);
    }
    let mut found = None;
    for_language_lines(text, |line| {
        let (_, value) = line.split_once('=')?;
        let value = value.trim();
        let inner = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))?;
        found = Some(inner.to_owned());
        Some(())
    });
    found
}

/// Whether the file has a `game_language` at all (one the game may not know is still the player's).
pub(crate) fn has_language(path: &Path, text: &str) -> bool {
    if !is_toml(path) {
        return text.lines().any(|line| line.starts_with("game_language="));
    }
    let mut any = false;
    for_language_lines(text, |_| {
        any = true;
        Some(())
    });
    any
}

/// `f` called with each `game_language` line in the language's table of TOML `text`.
fn for_language_lines(text: &str, mut f: impl FnMut(&str) -> Option<()>) {
    let mut in_table = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_table = is_language_table(t);
        } else if in_table && key_of(t) == Some("game_language") {
            f(t);
        }
    }
}

fn is_language_table(header: &str) -> bool {
    header.split_whitespace().collect::<String>() == LANGUAGE_TABLE
}

fn key_of(line: &str) -> Option<&str> {
    let (key, _) = line.split_once('=')?;
    Some(key.trim().trim_matches('"'))
}

/// `text` (the file at `path`'s) with its game language `code`, every other line kept as it was: an INI's
/// `game_language=` line last; a TOML's `game_language = "<code>"` in the language's table (made when it has none).
pub(crate) fn with_language(path: &Path, text: &str, code: &str) -> String {
    if !is_toml(path) {
        let mut out: String = text
            .lines()
            .filter(|line| !line.starts_with("game_language="))
            .map(|line| format!("{line}\n"))
            .collect();
        out.push_str(&format!("game_language={code}\n"));
        return out;
    }
    let line = format!("game_language = \"{code}\"\n");
    let mut out = String::with_capacity(text.len() + line.len());
    let (mut in_table, mut put) = (false, false);
    for raw in text.split_inclusive('\n') {
        let t = raw.trim();
        if t.starts_with('[') {
            in_table = is_language_table(t);
            out.push_str(raw);
            if !raw.ends_with('\n') {
                out.push('\n');
            }
            if in_table && !put {
                out.push_str(&line);
                put = true;
            }
            continue;
        }
        if in_table && key_of(t) == Some("game_language") {
            continue;
        }
        out.push_str(raw);
    }
    if !put {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&format!("\n{LANGUAGE_TABLE}\n{line}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_form_is_the_build_record_s() {
        assert_eq!(
            Form::of_record(&json!({"features": ["profile", FEATURE]})),
            Form::Toml
        );
        assert_eq!(
            Form::of_record(&json!({"features": ["profile", "game_language"]})),
            Form::Ini
        );
        assert_eq!(Form::of_record(&json!({})), Form::Ini);
    }

    #[test]
    fn the_toml_language_is_set_in_its_table_and_nothing_else_moves() {
        let path = Path::new("settings.toml");
        let text = "# Longshot's settings\n\n[\"system/graphics\"]\nvsync = \"on\"\r\n\n[\"system/interface\"]\nhud = false\ngame_language = \"ja\"\n\n[lines]\npad_a = \"1,2\"\ngame_language = \"not this\"\n";
        assert_eq!(language(path, text).as_deref(), Some("ja"));
        assert!(has_language(path, text));
        let set = with_language(path, text, "zh-Hans");
        assert_eq!(
            set,
            "# Longshot's settings\n\n[\"system/graphics\"]\nvsync = \"on\"\r\n\n[\"system/interface\"]\ngame_language = \"zh-Hans\"\nhud = false\n\n[lines]\npad_a = \"1,2\"\ngame_language = \"not this\"\n"
        );
        assert_eq!(language(path, &set).as_deref(), Some("zh-Hans"));
        // (no table: one made at the end)
        let plain = "[\"system/graphics\"]\nvsync = \"on\"";
        assert!(!has_language(path, plain));
        let set = with_language(path, plain, "fr");
        assert_eq!(
            set,
            "[\"system/graphics\"]\nvsync = \"on\"\n\n[\"system/interface\"]\ngame_language = \"fr\"\n"
        );
        assert_eq!(language(path, &set).as_deref(), Some("fr"));
        assert_eq!(
            language(path, "[\"system/interface\"]\ngame_language = 'de'\n").as_deref(),
            Some("de")
        );
    }

    #[test]
    fn a_toml_profile_s_file_is_the_one_the_game_reads_next() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let p = temp.path();
        let ini = p.join("settings/settings.ini");
        // (nothing yet: the folder's old file, which the game reads into settings.toml)
        let c = current(p, Form::Toml)?;
        assert_eq!(
            (c.path.as_path(), c.own, c.text),
            (ini.as_path(), None, None)
        );
        // (the profile's settings.ini from before, which the builder copies in first)
        fs::write(p.join(INI), "vsync=1\n")?;
        let c = current(p, Form::Toml)?;
        assert_eq!(
            (c.path.as_path(), c.own.as_deref(), c.text.as_deref()),
            (ini.as_path(), None, Some("vsync=1\n"))
        );
        assert!(has_any(p, Form::Toml));
        let c = current(p, Form::Ini)?;
        assert_eq!(
            (c.path, c.text.as_deref()),
            (p.join(INI), Some("vsync=1\n"))
        );
        // (a settings.toml the game wrote: that one)
        fs::create_dir_all(p.join(DIR))?;
        fs::write(p.join("settings/settings.toml"), "  \n")?;
        let c = current(p, Form::Toml)?;
        assert_eq!(
            (c.path.as_path(), c.text),
            (ini.as_path(), None),
            "a blank one is none; no copy then"
        );
        fs::write(p.join("settings/settings.toml"), "[lines]\na = 1\n")?;
        let c = current(p, Form::Toml)?;
        assert_eq!(c.path, p.join("settings/settings.toml"));
        assert_eq!(c.text.as_deref(), Some("[lines]\na = 1\n"));
        Ok(())
    }
}
