//! The Game language choices of the current profile: the game's 16 ([`LANGS`]), then the game languages the profile's
//! mods add (a mod's `gameLanguages`, Longshot's docs/modding/i18n.md#game-languages), as the profile's own builder says
//! them (`Longshot.exe --profile P --output json mod languages`, Longshot's docs/modding/tools.md). The launcher keeps
//! no copy of the game's rules: a builder without the command (an older game) is asked nothing more, and the choices
//! are the game's 16.
use super::{LANGS, LANGUAGE_NAMES};
use crate::{Game, MainWindow};
use anyhow::{Context, Result};
use serde_json::Value;
use slint::{ComponentHandle, ModelRc, SharedString};
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::SystemTime;

/// A game language a mod adds: its id (what `game_language=` holds), its name on the row, and the game's language it is
/// built on (what a build of the profile is asked for while the profile plays in it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Added {
    pub id: String,
    pub name: String,
    pub base: String,
}

/// What the languages were asked of: the builder, the profile, and when its list, its mods' list and each folder and
/// manifest under its mods' folder last changed (so a mod added, removed, switched on or off or edited asks again).
type Key = (PathBuf, PathBuf, Vec<(PathBuf, Option<SystemTime>)>);

/// The languages the current profile's mods add, as its builder last said them; what they were asked of; and the last
/// question asked (its number and key): only its answer is published, so a slow answer for an older profile or mods
/// tree never overwrites a newer one.
struct State {
    key: Option<Key>,
    added: Vec<Added>,
    asked: u64,
    pending: Option<Key>,
}

static ADDED: RwLock<State> = RwLock::new(State {
    key: None,
    added: Vec::new(),
    asked: 0,
    pending: None,
});

fn state() -> std::sync::RwLockWriteGuard<'static, State> {
    ADDED.write().unwrap_or_else(|e| e.into_inner())
}

fn added() -> Vec<Added> {
    ADDED
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .added
        .clone()
}

/// The Game language choices: each one's code, then its name.
pub(crate) fn choices() -> (Vec<String>, Vec<String>) {
    let extra = added();
    let codes = LANGS
        .iter()
        .map(|c| (*c).to_owned())
        .chain(extra.iter().map(|a| a.id.clone()));
    let names = LANGUAGE_NAMES
        .iter()
        .map(|n| (*n).to_owned())
        .chain(extra.iter().map(|a| a.name.clone()));
    (codes.collect(), names.collect())
}

/// `text`'s first word as a choice's code, any case: the game's spelling of one of its languages, or a mod's language's
/// id as the builder said it.
pub(crate) fn known(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?;
    LANGS
        .iter()
        .find(|c| c.eq_ignore_ascii_case(word))
        .map(|c| (*c).to_owned())
        .or_else(|| {
            added()
                .into_iter()
                .find(|a| a.id.eq_ignore_ascii_case(word))
                .map(|a| a.id)
        })
}

/// A code's name on the row; the code itself for one neither the game nor a mod has.
pub(crate) fn name_of(code: &str) -> String {
    if let Some(i) = LANGS.iter().position(|c| *c == code) {
        return LANGUAGE_NAMES[i].to_owned();
    }
    added()
        .into_iter()
        .find(|a| a.id == code)
        .map_or_else(|| code.to_owned(), |a| a.name)
}

/// The game's language a mod's language `code` is built on, when the builder said it.
pub(crate) fn base_of(code: &str) -> Option<String> {
    added().into_iter().find(|a| a.id == code).map(|a| a.base)
}

/// Whether `code` is one of the game's own 16.
pub(crate) fn stock(code: &str) -> bool {
    LANGS.contains(&code)
}

/// The mods' languages of a `mod languages` document (`languages` entries whose `mod` is a mod's, not null).
pub(crate) fn from_document(doc: &Value) -> Result<Vec<Added>> {
    ensure_format(doc)?;
    let all = doc["languages"]
        .as_array()
        .context("The builder's languages are unreadable.")?;
    Ok(all
        .iter()
        .filter(|l| l["mod"].is_string())
        .filter_map(|l| {
            let (id, name) = (l["id"].as_str()?, l["name"].as_str()?);
            let base = LANGS.iter().find(|c| Some(**c) == l["base"].as_str())?;
            (!id.is_empty() && !name.is_empty() && id.len() <= 35 && name.len() <= 64).then(|| {
                Added {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    base: (*base).to_owned(),
                }
            })
        })
        .collect())
}

fn ensure_format(doc: &Value) -> Result<()> {
    anyhow::ensure!(
        doc["format"] == 1,
        "The builder's languages are in a format this launcher does not read."
    );
    Ok(())
}

/// Each folder and `mod.json` under a profile's mods folder with when it last changed, as the live watcher reads the
/// tree (a folder with a manifest is a mod: its own folders are not walked), so any change to a mod changes it.
fn mods_tree(dir: &Path, depth: usize, out: &mut Vec<(PathBuf, Option<SystemTime>)>) {
    let changed = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if !dir.is_dir() {
        return;
    }
    out.push((dir.to_owned(), changed(dir)));
    let manifest = dir.join("mod.json");
    if manifest.is_file() {
        out.push((manifest.clone(), changed(&manifest)));
        return;
    }
    if depth >= 4 {
        return;
    }
    let mut children: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| !n.starts_with(['.', '_', '-']) && !matches!(n, "romfs" | "exefs"))
        })
        .collect();
    children.sort();
    for child in children {
        mods_tree(&child, depth + 1, out);
    }
}

fn key_of(program: PathBuf, profile: PathBuf) -> Key {
    let changed = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut files = vec![
        (
            profile.join("profile.json"),
            changed(profile.join("profile.json")),
        ),
        (
            profile.join("mods.json"),
            changed(profile.join("mods.json")),
        ),
    ];
    mods_tree(&profile.join("mods"), 0, &mut files);
    (program, profile, files)
}

/// A question about `key` begun: its number. Another profile's languages are dropped at once, so its choices are never
/// offered for this one while its builder answers. Whether to publish them again comes back too.
fn ask(key: &Key) -> (u64, bool) {
    let mut state = state();
    state.asked = state.asked.wrapping_add(1);
    state.pending = Some(key.clone());
    let other_profile = state.key.as_ref().is_some_and(|k| k.1 != key.1);
    if other_profile {
        state.key = None;
        state.added.clear();
    }
    (state.asked, other_profile)
}

/// The answer to question `asked` about `key` kept, when it is still the last question asked; whether it was.
fn publish(asked: u64, key: Key, added: Vec<Added>) -> bool {
    let mut state = state();
    if state.asked != asked {
        return false;
    }
    state.pending = None;
    state.key = Some(key);
    state.added = added;
    true
}

/// The current profile's choices asked of its builder again, on a thread, when the profile, its builder, its list of
/// mods or anything under its mods' folder changed since they were last asked or are being asked (`force`: whatever
/// changed); then the Game language choices and the profiles' rows (whose saved language may be a mod's, unknown until
/// now) are filled again. A builder that cannot say them (no `mod languages`: an older game) leaves the game's 16.
pub(crate) fn refresh(ui: &MainWindow, home: &Path, force: bool) {
    let Ok(command) = super::mod_command(home) else {
        return;
    };
    let program = PathBuf::from(command.get_program());
    let mut args = command.get_args();
    let profile = args
        .find(|a| *a == "--profile")
        .and_then(|_| args.next())
        .map(PathBuf::from)
        .unwrap_or_default();
    let key = key_of(program, profile);
    {
        let state = ADDED.read().unwrap_or_else(|e| e.into_inner());
        let current = state.pending.as_ref().or(state.key.as_ref());
        if !force && current == Some(&key) {
            return;
        }
    }
    let (asked, cleared) = ask(&key);
    if cleared {
        set_models(ui);
    }
    let weak = ui.as_weak();
    let home = home.to_owned();
    std::thread::spawn(move || {
        let found =
            crate::mods::query(command, &["languages"]).and_then(|(doc, _)| from_document(&doc));
        let added = found.unwrap_or_else(|error| {
            eprintln!("The game's languages are the game's own 16: {error:#}");
            Vec::new()
        });
        if publish(asked, key, added) {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                set_models(&ui);
                let _ = crate::players::refresh(&ui, &home);
            });
        }
    });
}

/// The Game language rows' choices set to [`choices`].
pub(crate) fn set_models(ui: &MainWindow) {
    let (codes, names) = choices();
    let model = |v: Vec<String>| {
        ModelRc::from(
            v.into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>()
                .as_slice(),
        )
    };
    let stock = |v: &[&str]| model(v.iter().map(|s| (*s).to_owned()).collect());
    let g = ui.global::<Game>();
    g.set_languages(model(codes));
    g.set_language_names(model(names));
    g.set_stock_languages(stock(LANGS));
    g.set_stock_language_names(stock(LANGUAGE_NAMES));
}

#[cfg(test)]
pub(crate) fn set_added(added: Vec<Added>) {
    let mut state = state();
    state.key = None;
    state.added = added;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_mods_language_is_a_choice_after_the_games() -> Result<()> {
        let doc = json!({"format": 1, "chosen": null, "left_out": [], "languages": [
            {"id": "en-US", "name": "English (US)", "base": "en-US", "mod": null},
            {"id": "en-US-x-retold", "name": "English (Retold)", "base": "en-US", "mod": "me/retold"}]});
        let added = from_document(&doc)?;
        assert_eq!(
            added,
            [Added {
                id: "en-US-x-retold".into(),
                name: "English (Retold)".into(),
                base: "en-US".into()
            }]
        );
        assert!(from_document(&json!({"format": 2, "languages": []})).is_err());
        set_added(added);
        let (codes, names) = choices();
        assert_eq!(
            (codes.len(), codes[16].as_str(), names[16].as_str()),
            (17, "en-US-x-retold", "English (Retold)")
        );
        assert_eq!(known("EN-us-x-RETOLD").as_deref(), Some("en-US-x-retold"));
        assert_eq!(known("zh-hans").as_deref(), Some("zh-Hans"));
        assert_eq!(known("sv"), None);
        assert_eq!(name_of("en-US-x-retold"), "English (Retold)");
        set_added(Vec::new());
        assert_eq!(known("en-US-x-retold"), None);

        // (a saved mod's language reads as none until the builder's answer is published: the rows are filled again then)
        let dir = tempfile::tempdir()?;
        let profile = dir.path();
        let ini = crate::players::SettingsForm::Ini;
        std::fs::write(
            profile.join("settings.ini"),
            "game_language=en-US-x-retold\n",
        )?;
        assert_eq!(crate::players::game_language(profile, ini), None);
        let key = key_of(PathBuf::from("builder"), profile.to_owned());
        let (old, _) = ask(&key);
        let (new, _) = ask(&key);
        // (a stale answer is dropped; the last question's is kept)
        assert!(!publish(old, key.clone(), Vec::new()));
        assert!(publish(new, key.clone(), from_document(&doc)?));
        assert_eq!(
            crate::players::game_language(profile, ini).as_deref(),
            Some("en-US-x-retold")
        );
        // (a build in the language it is built on keeps it; one in another language replaces it)
        let idle = || Ok(());
        assert!(!crate::players::language_follows_build(
            profile, ini, "en-US", idle
        )?);
        assert_eq!(base_of("en-US-x-retold").as_deref(), Some("en-US"));
        assert!(crate::players::language_follows_build(
            profile, ini, "fr", idle
        )?);
        assert_eq!(
            crate::players::game_language(profile, ini).as_deref(),
            Some("fr")
        );
        // (another profile's question drops this one's languages at once)
        let (_, cleared) = ask(&key_of(PathBuf::from("builder"), dir.path().join("other")));
        assert!(cleared && known("en-US-x-retold").is_none());
        // (a mod's manifest edited changes the key)
        let manifest = profile.join("mods/me/retold");
        std::fs::create_dir_all(&manifest)?;
        let before = key_of(PathBuf::from("builder"), profile.to_owned());
        std::fs::write(manifest.join("mod.json"), "{}")?;
        assert_ne!(before, key_of(PathBuf::from("builder"), profile.to_owned()));
        set_added(Vec::new());
        Ok(())
    }
}
