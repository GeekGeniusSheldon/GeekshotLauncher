//! Whether this launcher may look inside Steam's folders at all, and what it last put there.
//!
//! Steam's files belong to the player. The launcher opens them only when the player used the
//! Steam shortcut feature on this home, or, on Linux, when the home predates this rule and one
//! look is still owed: tiles made by an earlier launcher outlive our records, and only Steam
//! knows about them. Everything else, including the Add/Remove label and Settings' toggle, is
//! answered from this record. A home that never asked never causes a read.
use crate::home;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, sync::Mutex};

/// The launcher settings key this record lives under.
pub(crate) const KEY: &str = "steamAccess";

/// A tile this launcher knows it put in Steam's library.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub(crate) struct Tile {
    /// The title Steam shows: `Longshot`, `Longshot (Name)` or `Longshot Launcher`.
    pub(crate) title: String,
    /// The id Steam gave it: artwork, controller layout and play time hang off it.
    pub(crate) app: u32,
    /// The profile folder the tile starts, empty for the launcher's own tile.
    pub(crate) profile: String,
    /// The version folder the tile starts, empty for the launcher's own tile.
    pub(crate) version: String,
}

/// What this home has asked of Steam, and what the launcher remembers writing there.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct Access {
    /// The player used the Steam shortcut feature here, so reads are theirs to ask for.
    #[serde(default)]
    pub(crate) used: bool,
    /// The launcher build that settled the one look a pre-rule home is owed; `None` while owed.
    #[serde(default)]
    pub(crate) import: Option<String>,
    /// What the last look or click put there, so the label needs no read.
    #[serde(default)]
    pub(crate) tiles: Vec<Tile>,
}

static ACCESS_WRITE: Mutex<()> = Mutex::new(());

/// The record as stored, or `None` when this home has never written one.
fn present(home: &Path) -> Option<Access> {
    home::settings(home)
        .ok()?
        .get(KEY)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

/// The record, empty when the settings are unreadable. An unreadable record loses the player's
/// permission, so only the one look a Linux home was already owed remains.
pub(crate) fn load(home: &Path) -> Access {
    present(home).unwrap_or_default()
}

fn save(home: &Path, access: &Access) -> Result<()> {
    let mut patch = serde_json::Map::new();
    patch.insert(KEY.to_owned(), serde_json::to_value(access)?);
    home::patch_settings(home, &Value::Object(patch))
}

/// Whether the launcher may touch Steam's files on this home, from the record alone.
pub(crate) fn decision(access: &Access, prior_activity: bool, windows: bool) -> bool {
    if access.used {
        return true;
    }
    // The .NET launcher hid this feature on Windows and discarded the result there: a legacy
    // home can hold nothing of ours, and a Windows home can only opt in by clicking.
    !windows && prior_activity && access.import.is_none()
}

pub(crate) fn may_look(home: &Path) -> bool {
    decision(&load(home), has_prior_activity(home), cfg!(windows))
}

/// Write the record a home starts with, so a fresh home is settled and never probes Steam.
pub(crate) fn initialise(home: &Path) {
    if present(home).is_some() {
        return;
    }
    let access = Access {
        used: false,
        import: (!has_prior_activity(home)).then(|| crate::update::own_tag().to_owned()),
        tiles: Vec::new(),
    };
    if let Err(error) = save(home, &access) {
        eprintln!("Steam access record: {error}");
    }
}

/// The player asked for a Steam shortcut here: remember that before anything is read.
pub(crate) fn mark_used(home: &Path) -> Result<()> {
    let _guard = ACCESS_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let mut access = load(home);
    access.used = true;
    save(home, &access)
}

/// The one look a home was owed, and everything it verified, in a single write. Repeating it with
/// the same result writes nothing: the live watcher watches this file, so a needless write would
/// start another migration.
pub(crate) fn settle_with(home: &Path, found: &[Tile]) -> Result<()> {
    let _guard = ACCESS_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let mut access = load(home);
    let before = access.clone();
    upsert(&mut access, found);
    let tag = crate::update::own_tag().to_owned();
    if access.import.as_deref() != Some(tag.as_str()) {
        access.import = Some(tag);
    }
    if access == before {
        return Ok(());
    }
    save(home, &access)
}

/// Store what a look verified, replacing what was known for the same profile and version.
fn upsert(access: &mut Access, found: &[Tile]) {
    for tile in found {
        // In place: reordering would read as a change to the watcher and start another migration.
        match access
            .tiles
            .iter_mut()
            .find(|known| known.profile == tile.profile && known.version == tile.version)
        {
            Some(known) => *known = tile.clone(),
            None => access.tiles.push(tile.clone()),
        }
    }
    if !found.is_empty() {
        // We made a tile on this machine: repairing it later is the player's own doing.
        access.used = true;
    }
}

/// Remember the tiles a look found, replacing what was known for the same profile and version.
pub(crate) fn remember(home: &Path, found: &[Tile]) -> Result<()> {
    if found.is_empty() {
        return Ok(());
    }
    let _guard = ACCESS_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let mut access = load(home);
    let before = access.clone();
    upsert(&mut access, found);
    if access == before {
        return Ok(());
    }
    save(home, &access)
}

/// Forget the tile of this profile and version, because Steam no longer has it.
pub(crate) fn forget(home: &Path, profile: &str, version: &str) -> Result<()> {
    let _guard = ACCESS_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let mut access = load(home);
    let before = access.tiles.len();
    access
        .tiles
        .retain(|known| known.profile != profile || known.version != version);
    if access.tiles.len() != before {
        save(home, &access)?;
    }
    Ok(())
}

/// Whether the record says our tile for this profile and version exists.
pub(crate) fn recorded(home: &Path, profile: &str, version: &str) -> bool {
    load(home)
        .tiles
        .iter()
        .any(|tile| tile.profile == profile && tile.version == version)
}

/// Whether this home predates the rule, from local evidence only: versions it built, or the
/// .NET launcher's own settings, which kept the answer to its Steam tick.
pub(crate) fn has_prior_activity(home: &Path) -> bool {
    prior_activity(legacy_answer(home), versions_built(home))
}

/// Whether prior activity warrants one look. An explicit "no" is a veto, including over a home
/// that has versions: the player answered that question, and the answer does not expire.
fn prior_activity(legacy: Legacy, versions: bool) -> bool {
    match legacy {
        #[cfg(any(not(windows), test))]
        Legacy::No => false,
        #[cfg(any(not(windows), test))]
        Legacy::Wants => true,
        Legacy::Silence => versions,
    }
}

fn versions_built(home: &Path) -> bool {
    crate::game::versions::listed(home).is_ok_and(|versions| !versions.is_empty())
}

/// What the .NET launcher's settings say about its Steam tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Legacy {
    /// The player unticked it: never look.
    #[cfg(any(not(windows), test))]
    No,
    /// Ticked, or never asked (the tick defaulted on).
    #[cfg(any(not(windows), test))]
    Wants,
    /// No .NET settings at all.
    Silence,
}

/// `steamTile` is the tick the .NET launcher kept (camelCase, as it wrote its JSON); absent means it defaulted on. A `false` in
/// any of its files is the player's answer and vetoes the rest.
#[cfg(not(windows))]
fn legacy_answer(home: &Path) -> Legacy {
    let mut answer = Legacy::Silence;
    for name in ["settings.json", "builds.json"] {
        let path = home.join(name);
        if !path.is_file() {
            continue;
        }
        let Ok(value) = home::read_json(&path) else {
            continue;
        };
        if value.as_object().is_none_or(|fields| fields.is_empty()) {
            continue;
        }
        let tick = value.get("steamTile").or_else(|| value.get("SteamTile"));
        match tick.and_then(Value::as_bool) {
            Some(false) => return Legacy::No,
            Some(true) => answer = Legacy::Wants,
            None if answer == Legacy::Silence => answer = Legacy::Wants,
            None => (),
        }
    }
    answer
}

#[cfg(windows)]
fn legacy_answer(_home: &Path) -> Legacy {
    // The .NET launcher hid the tick on Windows and discarded the route there: a legacy home
    // here never held one of our tiles.
    Legacy::Silence
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_used_home_may_look_anywhere() {
        let access = Access {
            used: true,
            ..Access::default()
        };
        assert!(decision(&access, false, false));
        assert!(decision(&access, false, true));
    }

    #[test]
    fn a_fresh_home_reads_nothing() {
        let access = Access {
            used: false,
            import: Some("v1".into()),
            tiles: Vec::new(),
        };
        assert!(!decision(&access, false, false));
        assert!(!decision(&access, true, false));
    }

    #[test]
    fn a_windows_home_reads_nothing_unless_used() {
        let owed = Access {
            used: false,
            import: None,
            tiles: Vec::new(),
        };
        assert!(!decision(&owed, true, true));
    }

    #[test]
    fn a_pre_rule_linux_home_owes_one_look() {
        let owed = Access {
            used: false,
            import: None,
            tiles: Vec::new(),
        };
        assert!(decision(&owed, true, false));
        assert!(!decision(&owed, false, false), "nothing to look for");
    }

    #[test]
    fn a_settled_pre_rule_home_stops_looking() {
        let settled = Access {
            used: false,
            import: Some("v2".into()),
            tiles: Vec::new(),
        };
        assert!(!decision(&settled, true, false));
    }

    #[test]
    fn initialise_settles_a_fresh_home() {
        let home = temp();
        initialise(home.path());
        let access = load(home.path());
        assert!(!access.used);
        assert!(access.import.is_some());
        assert!(access.tiles.is_empty());
        assert!(!may_look(home.path()));
    }

    #[cfg(not(windows))]
    #[test]
    fn initialise_keeps_a_pre_rule_home_owed() {
        let home = temp();
        std::fs::write(home.path().join("settings.json"), br#"{"steamTile":true}"#).unwrap();
        initialise(home.path());
        assert!(!load(home.path()).used);
        assert!(load(home.path()).import.is_none());
    }

    #[test]
    fn tiles_round_trip_and_forget_one_at_a_time() {
        let home = temp();
        let tile = Tile {
            title: "Longshot".into(),
            app: 42,
            profile: "default".into(),
            version: "/games/v1".into(),
        };
        remember(home.path(), std::slice::from_ref(&tile)).unwrap();
        assert!(recorded(home.path(), "default", "/games/v1"));
        assert!(!recorded(home.path(), "default", "/games/v2"));
        assert!(load(home.path()).used, "a tile of ours authorises repair");
        forget(home.path(), "default", "/games/v2").unwrap();
        assert!(recorded(home.path(), "default", "/games/v1"));
        forget(home.path(), "default", "/games/v1").unwrap();
        assert!(!recorded(home.path(), "default", "/games/v1"));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_dotnet_tick_counts_unless_the_player_said_no() {
        let home = temp();
        std::fs::write(home.path().join("settings.json"), br#"{"steamTile":false}"#).unwrap();
        assert_eq!(legacy_answer(home.path()), Legacy::No);
        std::fs::write(home.path().join("settings.json"), br#"{"steamTile":true}"#).unwrap();
        assert_eq!(legacy_answer(home.path()), Legacy::Wants);
        std::fs::write(home.path().join("settings.json"), br#"{"format":2}"#).unwrap();
        assert_eq!(
            legacy_answer(home.path()),
            Legacy::Wants,
            "the tick defaulted on"
        );
    }

    #[test]
    fn an_explicit_no_beats_a_listed_version() {
        assert!(
            !prior_activity(Legacy::No, true),
            "the answer does not expire"
        );
        assert!(prior_activity(Legacy::Wants, false));
        assert!(prior_activity(Legacy::Silence, true));
        assert!(!prior_activity(Legacy::Silence, false));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_pre_rule_home_stops_owing_after_one_look() {
        let home = temp();
        std::fs::write(home.path().join("settings.json"), br#"{"steamTile":true}"#).unwrap();
        initialise(home.path());
        assert!(
            may_look(home.path()),
            "the home may hold a tile from before"
        );
        settle_with(home.path(), &[]).unwrap();
        assert!(!may_look(home.path()), "the one look is spent");
    }

    #[cfg(not(windows))]
    #[test]
    fn an_explicit_no_is_not_settled_away() {
        // The player unticked the box: not even the one look happens, so there is nothing to spend.
        let home = temp();
        std::fs::write(home.path().join("settings.json"), br#"{"steamTile":false}"#).unwrap();
        initialise(home.path());
        assert!(!may_look(home.path()));
        assert!(!load(home.path()).used);
    }

    #[cfg(unix)]
    #[test]
    fn remembering_a_known_tile_keeps_its_place_and_writes_nothing() {
        let home = temp();
        let a = Tile {
            title: "A".into(),
            app: 1,
            profile: "default".into(),
            version: "/games/v1".into(),
        };
        let b = Tile {
            title: "B".into(),
            app: 2,
            profile: "default".into(),
            version: "/games/v2".into(),
        };
        remember(home.path(), std::slice::from_ref(&a)).unwrap();
        remember(home.path(), std::slice::from_ref(&b)).unwrap();
        let order = || -> Vec<String> {
            load(home.path())
                .tiles
                .iter()
                .map(|tile| tile.title.clone())
                .collect()
        };
        assert_eq!(order(), ["A", "B"]);
        let settings = home.path().join(home::SETTINGS_FILE);
        let before = inode(&settings);
        remember(home.path(), std::slice::from_ref(&a)).unwrap();
        assert_eq!(inode(&settings), before, "a known tile writes nothing");
        assert_eq!(order(), ["A", "B"], "and keeps its place");
    }

    #[cfg(unix)]
    fn inode(path: &Path) -> u64 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).unwrap().ino()
    }

    /// The live watcher watches the settings file, so a needless write would start another
    /// migration. Settling and recording the tiles must happen once, together.
    #[cfg(unix)]
    #[test]
    fn settling_records_once_and_repeats_quietly() {
        let home = temp();
        initialise(home.path());
        let settings = home.path().join(home::SETTINGS_FILE);
        let settled = inode(&settings);
        settle_with(home.path(), &[]).unwrap();
        assert_eq!(inode(&settings), settled, "a settled home writes nothing");
        let tile = Tile {
            title: "Longshot".into(),
            app: 7,
            profile: "default".into(),
            version: "/games/v1".into(),
        };
        settle_with(home.path(), std::slice::from_ref(&tile)).unwrap();
        let written = inode(&settings);
        assert_ne!(written, settled, "tiles and settlement are one write");
        assert!(recorded(home.path(), "default", "/games/v1"));
        assert!(load(home.path()).used);
        settle_with(home.path(), std::slice::from_ref(&tile)).unwrap();
        assert_eq!(inode(&settings), written, "the same result writes nothing");
    }
}
