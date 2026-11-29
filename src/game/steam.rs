mod access;
mod library;
mod vdf;
use super::process::{Cancel, Context, executable};
use crate::home;
use anyhow::{Context as _, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, SystemTime},
};

static LIBRARY_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The profile folder a tile starts, as the record keeps it.
fn profile_key(profile: &Path) -> String {
    profile
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// The version folder a tile starts, as the record keeps it.
fn version_key(version: &Path) -> String {
    version.to_string_lossy().into_owned()
}

fn name(profile: &Path, data: &serde_json::Value) -> String {
    if profile.file_name().is_some_and(|n| n == "default") {
        return "Longshot".into();
    }
    let title = data["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| profile.file_name()?.to_str())
        .unwrap_or("Profile");
    format!("Longshot ({title})")
}

pub(super) fn installed(
    home: &Path,
    profile: &Path,
    record: &serde_json::Value,
    builder: &Path,
) -> bool {
    installed_with(home, profile, record, builder, &library::library)
}

fn installed_with(
    home: &Path,
    profile: &Path,
    record: &serde_json::Value,
    builder: &Path,
    discover: &dyn Fn() -> Option<PathBuf>,
) -> bool {
    let version = builder.parent().unwrap_or(builder);
    let key = profile_key(profile);
    let version = version_key(version);
    if !access::may_look(home) {
        return access::recorded(home, &key, &version);
    }
    let title = name(profile, record);
    // The snapshot and the record it produces are one observation: a removal cannot land between.
    let _guard = LIBRARY_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let Some(path) = discover() else {
        // Steam cannot be found right now: keep the last answer instead of claiming it is gone.
        return access::recorded(home, &key, &version);
    };
    let Some(library) = library::Shortcuts::open(&path) else {
        return access::recorded(home, &key, &version);
    };
    let found = library
        .owned_in(home, builder, profile, &title)
        .into_iter()
        .next();
    match found {
        Some((title, app)) => {
            let _ = access::remember(
                home,
                &[access::Tile {
                    title,
                    app,
                    profile: key,
                    version,
                }],
            );
            true
        }
        None => {
            let _ = access::forget(home, &key, &version);
            false
        }
    }
}

pub(super) fn shortcut(
    ctx: &Context,
    version: &Path,
    remove: bool,
    cancel: &Cancel,
    notify: &mut dyn FnMut(&str, Option<f32>),
) -> Result<String> {
    // The player asked for this: remember it before anything is read. A read-only home still gets
    // its shortcut; it just cannot keep the permission.
    if let Err(error) = access::mark_used(&ctx.home) {
        eprintln!("Steam access record: {error}");
    }
    let path = library::library().context("Sign in to Steam before managing its shortcuts.")?;
    let library = library::Shortcuts::open(&path)
        .context("Could not read Steam’s shortcuts. Its library was left untouched.")?;
    let base = name(
        &ctx.profile,
        &home::read_json(&ctx.profile.join("profile.json"))?,
    );
    let existing = library
        .owned_in(&ctx.home, &version.join(executable()), &ctx.profile, &base)
        .into_iter()
        .next();
    let title = if let Some((title, _)) = existing {
        title
    } else {
        ensure!(
            !remove,
            "This installation has no Steam shortcut for this profile."
        );
        let installed = super::versions::selected(&ctx.home, Some(version))?;
        let title = format!("{base} · {}", installed.id);
        library.available_title(&title)
    };
    write_shortcut(ctx, version, &title, remove, cancel, notify)
}

/// The tile `title` of this version and profile written (or `remove`d) by the launcher itself: it starts the
/// launcher, which plays through the builder (no builder command writes Steam's library).
fn write_shortcut(
    ctx: &Context,
    version: &Path,
    title: &str,
    remove: bool,
    cancel: &Cancel,
    notify: &mut dyn FnMut(&str, Option<f32>),
) -> Result<String> {
    let _guard = LIBRARY_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    cancel.check()?;
    notify("Updating Steam…", None);
    let path = library::library().context("Sign in to Steam before managing its shortcuts.")?;
    let builder = version.join(executable());
    let existing = library::Shortcuts::open(&path)
        .context("Could not read Steam’s shortcuts. Its library was left untouched.")?
        .owned_in(&ctx.home, &builder, &ctx.profile, title)
        .into_iter()
        .find(|(name, _)| name == title);
    let profile = profile_key(&ctx.profile);
    let version_name = version_key(version);
    let tile = |app| access::Tile {
        title: title.to_owned(),
        app,
        profile: profile.clone(),
        version: version_name.clone(),
    };
    let action = match (remove, existing) {
        (true, None) => {
            let _ = access::forget(&ctx.home, &profile, &version_name);
            "absent"
        }
        (true, Some((_, id))) => {
            library::remove_tile(&path, title, id)?;
            // The record follows the write in the same breath: a crash must not leave it claiming
            // a tile Steam no longer has.
            let _ = access::forget(&ctx.home, &profile, &version_name);
            "removed"
        }
        (false, Some((_, id))) => {
            let changed =
                library::use_launcher(&path, title, id, &builder, &ctx.profile, &ctx.home)?;
            artwork(&path, id)?;
            let _ = access::remember(&ctx.home, &[tile(id)]);
            if changed { "updated" } else { "unchanged" }
        }
        (false, None) => {
            let (exe, options) = library::launcher_command(&builder, &ctx.profile, &ctx.home)?;
            let id = library::add_tile(&path, title, &exe, &options)?;
            artwork(&path, id)?;
            let _ = access::remember(&ctx.home, &[tile(id)]);
            "added"
        }
    };
    Ok(format!(
        "Steam shortcut {action}.{}",
        if !matches!(action, "absent" | "unchanged") && steam_running() {
            " Restart Steam to see the change."
        } else {
            ""
        }
    ))
}

/// The one tile that opens the launcher itself (Settings' "Add Longshot Launcher to Steam"): no `--play`.
const LAUNCHER_TILE: &str = "Longshot Launcher";

/// Whether the signed-in Steam account has the launcher's own tile.
pub(crate) fn launcher_tile_present(home: &Path) -> bool {
    launcher_tile_present_with(home, &library::library)
}

fn launcher_tile_present_with(home: &Path, discover: &dyn Fn() -> Option<PathBuf>) -> bool {
    if !access::may_look(home) {
        return access::recorded(home, "", "");
    }
    // As in `installed_with`: the look and the record it produces are one observation.
    let _guard = LIBRARY_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let Some(path) = discover() else {
        return access::recorded(home, "", "");
    };
    let Some(shortcuts) = library::Shortcuts::open(&path) else {
        return access::recorded(home, "", "");
    };
    match shortcuts.claimed(LAUNCHER_TILE) {
        Some((_, app)) => {
            let _ = access::remember(
                home,
                &[access::Tile {
                    title: LAUNCHER_TILE.into(),
                    app,
                    profile: String::new(),
                    version: String::new(),
                }],
            );
            true
        }
        None => {
            let _ = access::forget(home, "", "");
            false
        }
    }
}

/// The launcher's own tile added (with its artwork) or removed: what to tell the player.
pub(crate) fn set_launcher_tile(home: &Path, enabled: bool) -> Result<String> {
    // The player asked for this: remember it before anything is read.
    if let Err(error) = access::mark_used(home) {
        eprintln!("Steam access record: {error}");
    }
    let _guard = LIBRARY_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let path = library::library().context("Sign in to Steam before managing its shortcuts.")?;
    let shortcuts = library::Shortcuts::open(&path)
        .context("Could not read Steam’s shortcuts. Its library was left untouched.")?;
    let exe = library::argument(&super::process::launcher_executable()?)?;
    let existing = shortcuts.claimed(LAUNCHER_TILE);
    let (action, tile) = match (enabled, existing) {
        (false, None) => ("absent", None),
        (false, Some((_, id))) => {
            library::remove_tile(&path, LAUNCHER_TILE, id)?;
            ("removed", None)
        }
        (true, Some((tile_exe, id))) if tile_exe == exe => {
            artwork(&path, id)?;
            ("unchanged", Some(id))
        }
        (true, existing) => {
            // The launcher moved: its tile follows (a new id, as Steam's own dialog would give it).
            if let Some((_, id)) = existing {
                library::remove_tile(&path, LAUNCHER_TILE, id)?;
            }
            let id = library::add_tile(&path, LAUNCHER_TILE, &exe, "")?;
            artwork(&path, id)?;
            ("added", Some(id))
        }
    };
    match tile {
        Some(app) => {
            let _ = access::remember(
                home,
                &[access::Tile {
                    title: LAUNCHER_TILE.into(),
                    app,
                    profile: String::new(),
                    version: String::new(),
                }],
            );
        }
        None => {
            let _ = access::forget(home, "", "");
        }
    }
    Ok(format!(
        "Steam shortcut {action}.{}",
        if !matches!(action, "absent" | "unchanged") && steam_running() {
            " Restart Steam to see the change."
        } else {
            ""
        }
    ))
}

/// Whether Steam runs now: it holds its library in memory and shows a change at its next start.
fn steam_running() -> bool {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let Ok(mut system) = System::new() else {
        return false;
    };
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    system.processes().values().any(|process| {
        let name = process.name().to_string_lossy().to_ascii_lowercase();
        matches!(
            name.as_str(),
            "steam" | "steam.exe" | "steamwebhelper" | "steamwebhelper.exe"
        )
    })
}

/// Upgrade the signed-in user's previously registered shortcuts in place: each of ours, a builder's tile an earlier
/// launcher wrote among them, now starts the launcher for its version and profile. Unknown targets stay intact.
pub(crate) fn migrate_shortcuts(home: &Path) -> Result<()> {
    migrate_shortcuts_with(home, &library::library)
}

/// The same pass, with discovery injected: a home that never asked for a tile is not looked at, and a home that
/// predates this rule is looked at once. A missing Steam leaves the look owed for a later start.
pub(crate) fn migrate_shortcuts_with(
    home: &Path,
    discover: &dyn Fn() -> Option<PathBuf>,
) -> Result<()> {
    if !access::may_look(home) {
        return Ok(());
    }
    let Some(path) = discover() else {
        // No Steam here yet: leave the one look owed for a later start.
        return Ok(());
    };
    // The look and the record of what it did are one operation: a queued Add or Remove cannot
    // slip between them.
    let _guard = LIBRARY_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    // An account that has never saved a shortcut file has an empty library, not an unknown one.
    // A file we cannot even ask about is a different thing: that is no answer, and the look stays
    // owed for a start where the folder can be read.
    let found = match path.try_exists() {
        Ok(true) => migrate_library(home, &path)?,
        Ok(false) => Vec::new(),
        Err(_) => return Ok(()),
    };
    access::settle_with(home, &found)?;
    Ok(())
}

/// Record this home's standing before anything can look at Steam.
pub(crate) fn initialise_steam_access(home: &Path) {
    access::initialise(home);
}

fn migrate_library(home: &Path, path: &Path) -> Result<Vec<access::Tile>> {
    let snapshot = library::Shortcuts::open(path).context("Could not read Steam’s shortcuts.")?;
    if snapshot.is_empty() {
        return Ok(Vec::new());
    }
    let versions = super::versions::listed(home)?;
    let records = super::registry::described(home)?;
    let mut found = Vec::new();
    for profile in crate::players::list_profiles(home)? {
        let base = name(&profile.dir, &profile.file);
        for version in &versions {
            let record = records
                .iter()
                .find(|entry| entry.folder == version.folder)
                .map(|entry| &entry.record);
            // A shortcut made before an earlier launcher moved this version still names its old folder.
            let historical_owner = |folder: &Path| {
                records
                    .iter()
                    .filter(|entry| library::history(&entry.record).iter().any(|p| p == folder))
                    .count()
            };
            let mut folders = record.map(library::history).unwrap_or_default();
            folders.retain(|old| {
                (!old.exists() || super::registry::record(old).is_none())
                    && historical_owner(old) == 1
                    && !records.iter().any(|entry| &entry.folder == old)
            });
            folders.push(version.folder.clone());
            let target = version.folder.join(executable());
            for folder in folders {
                let builder = folder.join(executable());
                for (name, id) in snapshot.owned_in(home, &builder, &profile.dir, &base) {
                    library::retarget_executable(
                        path,
                        &name,
                        id,
                        &builder,
                        &target,
                        &profile.dir,
                        home,
                    )?;
                    found.push(access::Tile {
                        title: name,
                        app: id,
                        profile: profile_key(&profile.dir),
                        version: version_key(&version.folder),
                    });
                }
            }
        }
    }
    Ok(found)
}

fn artwork(library: &Path, app: u32) -> Result<()> {
    ensure!(
        library.file_name().is_some_and(|n| n == "shortcuts.vdf") && library.is_file(),
        "Steam did not name its shortcuts.vdf."
    );
    let grid = library.parent().unwrap().join("grid");
    fs::create_dir_all(&grid)?;
    let art: [(&str, &[u8]); 4] = [
        ("", include_bytes!("../../assets/steam/capsule_920x430.png")),
        (
            "p",
            include_bytes!("../../assets/steam/capsulep_600x900.png"),
        ),
        (
            "_hero",
            include_bytes!("../../assets/steam/hero_1920x620.png"),
        ),
        (
            "_logo",
            include_bytes!("../../assets/steam/logo_998x323.png"),
        ),
    ];
    for (suffix, bytes) in art {
        let stems = [
            format!("{app}{suffix}"),
            format!("{}{suffix}", game_id(app)),
        ];
        let held = fs::read_dir(&grid)?.flatten().any(|entry| {
            let path = entry.path();
            path.extension().is_some_and(|extension| extension != "tmp")
                && path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|name| stems.iter().any(|s| s == name))
        });
        if held {
            continue;
        }
        for stem in stems {
            let mut temp = tempfile::NamedTempFile::new_in(&grid)?;
            temp.write_all(bytes)?;
            if let Err(err) = temp.persist_noclobber(grid.join(format!("{stem}.png")))
                && err.error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(err.error.into());
            }
        }
    }
    Ok(())
}

fn game_id(app: u32) -> u64 {
    (u64::from(app) << 32) | 0x02000000
}

pub(super) fn route(ctx: &Context, exe: &Path) -> Option<Child> {
    if !cfg!(target_os = "linux")
        || ["SteamGameId", "SteamAppId"]
            .iter()
            .any(|s| home::variable(s).is_some())
        || std::env::var("XDG_CURRENT_DESKTOP")
            .unwrap_or_default()
            .split(':')
            .any(|d| d.eq_ignore_ascii_case("gamescope"))
    {
        return None;
    }
    // Only a home that asked for, or already holds, our tile is routed through Steam.
    if !access::may_look(&ctx.home) {
        return None;
    }
    let library = library::library()?;
    let meta = library.metadata().ok()?;
    if meta.len() > 16 << 20 {
        return None;
    }
    let changed = meta.modified().ok()?;
    // The file's mtime must precede a currently running Steam client's start. An update
    // to a shortcut while Steam runs is visible only after the next Steam restart.
    let boot = fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime ")?.parse::<u64>().ok())?;
    let mut command = Command::new("getconf");
    super::process::restore_host_environment(&mut command);
    let ticks = command.arg("CLK_TCK").output().ok()?;
    let ticks = std::str::from_utf8(&ticks.stdout)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?
        .max(1);
    let active = fs::read_dir("/proc").ok()?.flatten().any(|e| {
        if e.file_name().to_string_lossy().parse::<u32>().is_err()
            || !fs::read_to_string(e.path().join("comm")).is_ok_and(|s| s.trim() == "steam")
        {
            return false;
        }
        let stat = fs::read_to_string(e.path().join("stat")).unwrap_or_default();
        let started = stat
            .rsplit_once(')')
            .and_then(|(_, fields)| fields.split_ascii_whitespace().nth(19))
            .and_then(|s| s.parse::<u64>().ok());
        started
            .and_then(|t| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(boot + t / ticks)))
            .is_some_and(|t| t >= changed && t <= SystemTime::now())
    });
    if !active {
        return None;
    }
    let profile = home::read_json(&ctx.profile.join("profile.json")).ok()?;
    let (_, id) = library::Shortcuts::open(&library)?
        .owned_in(&ctx.home, exe, &ctx.profile, &name(&ctx.profile, &profile))
        .into_iter()
        .next()?;
    let mut command = Command::new("xdg-open");
    super::process::restore_host_environment(&mut command);
    let mut opener = command
        .arg(format!("steam://rungameid/{}", game_id(id)))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    for _ in 0..20 {
        match opener.try_wait().ok()? {
            Some(s) if s.success() => return Some(opener),
            Some(_) => return None,
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    Some(opener)
}

/// A launcher-owned shortcut in the signed-in Steam account that points at a version being moved.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct ShortcutMove {
    profile: std::path::PathBuf,
    library: std::path::PathBuf,
    title: String,
    id: u32,
    from: std::path::PathBuf,
    to: std::path::PathBuf,
    new_profile: std::path::PathBuf,
}

impl ShortcutMove {
    pub(crate) fn retarget(&self, home: &Path, forward: bool) -> Result<()> {
        let target = if forward { &self.to } else { &self.from };
        let exe = target.join(executable());
        let (old_profile, new_profile) = if forward {
            (&self.profile, &self.new_profile)
        } else {
            (&self.new_profile, &self.profile)
        };
        let present = || {
            library::Shortcuts::open(&self.library).is_some_and(|s| {
                s.owned_in(home, &exe, new_profile, &self.title)
                    .contains(&(self.title.clone(), self.id))
            })
        };
        if present() {
            return Ok(());
        }
        ensure!(
            library::library().as_deref() == Some(self.library.as_path()),
            "The signed-in Steam account changed."
        );
        let original = if forward { &self.from } else { &self.to };
        library::prepare_retarget(
            home,
            &self.library,
            &self.title,
            &original.join(executable()),
            old_profile,
            self.id,
        )?;
        let mut ctx = Context::load(home)?;
        ctx.profile = new_profile.clone();
        write_shortcut(
            &ctx,
            target,
            &self.title,
            false,
            &Cancel::default(),
            &mut |_, _| {},
        )?;
        ensure!(
            present(),
            "Steam did not preserve the shortcut for {}.",
            self.title
        );
        Ok(())
    }
}

pub(crate) fn shortcuts_to_move(home: &Path, from: &Path, to: &Path) -> Result<Vec<ShortcutMove>> {
    shortcuts_to_move_data(home, from, to, &home::data_dir(home)?.join("profiles"))
}

pub(crate) fn shortcuts_to_move_data(
    home: &Path,
    from: &Path,
    to: &Path,
    new_profiles: &Path,
) -> Result<Vec<ShortcutMove>> {
    if !access::may_look(home) {
        return Ok(Vec::new());
    }
    let Some(library) = library::library() else {
        return Ok(Vec::new());
    };
    if !library.is_file() || !home::data_dir(home)?.join("profiles").is_dir() {
        return Ok(Vec::new());
    }
    let snapshot =
        library::Shortcuts::open(&library).context("Could not read Steam's shortcuts.")?;
    let mut moves = Vec::new();
    for profile in crate::players::list_profiles(home)? {
        let dir = profile.dir;
        for (title, id) in snapshot.owned_in(
            home,
            &from.join(executable()),
            &dir,
            &name(&dir, &profile.file),
        ) {
            moves.push(ShortcutMove {
                profile: dir.clone(),
                library: library.clone(),
                title,
                id,
                from: from.into(),
                to: to.into(),
                new_profile: new_profiles.join(&profile.id),
            });
        }
    }
    Ok(moves)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::Cell;

    /// A home that never asked Steam for anything: no versions, no legacy settings.
    fn fresh() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_settled_home_never_looks_for_steam() {
        let home = fresh();
        initialise_steam_access(home.path());
        let looks = Cell::new(0);
        let discover = || {
            looks.set(looks.get() + 1);
            None
        };
        migrate_shortcuts_with(home.path(), &discover).unwrap();
        assert_eq!(looks.get(), 0, "a home that never asked must not probe");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_shortcuts_file_that_cannot_be_asked_about_leaves_the_look_owed() {
        // Where the account's config folder should be there is a file, so asking about the
        // shortcut file inside it fails. That is not the account having no shortcuts: the answer
        // is unknown, and a later start that can read the folder gets the look.
        let home = fresh();
        std::fs::write(home.path().join("settings.json"), br#"{"SteamTile":true}"#).unwrap();
        initialise_steam_access(home.path());
        let account = home.path().join("userdata/123");
        std::fs::create_dir_all(&account).unwrap();
        std::fs::write(account.join("config"), b"not a folder").unwrap();
        let discover = || Some(account.join("config/shortcuts.vdf"));
        migrate_shortcuts_with(home.path(), &discover).unwrap();
        assert!(
            access::load(home.path()).import.is_none(),
            "a folder we cannot read is not an empty library"
        );
        assert!(access::may_look(home.path()), "the look stays owed");
    }

    #[test]
    fn a_home_that_asked_looks_exactly_once_per_start() {
        let home = fresh();
        initialise_steam_access(home.path());
        access::mark_used(home.path()).unwrap();
        let looks = Cell::new(0);
        let discover = || {
            looks.set(looks.get() + 1);
            None
        };
        migrate_shortcuts_with(home.path(), &discover).unwrap();
        assert_eq!(looks.get(), 1);
        assert!(
            access::load(home.path()).used,
            "the click is the permission"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn an_account_without_a_shortcuts_file_spends_the_look() {
        let home = fresh();
        std::fs::write(home.path().join("settings.json"), br#"{"SteamTile":true}"#).unwrap();
        initialise_steam_access(home.path());
        assert!(access::may_look(home.path()), "the home may hold a tile");
        let missing = home.path().join("userdata/123/config/shortcuts.vdf");
        let discover = || Some(missing.clone());
        migrate_shortcuts_with(home.path(), &discover).unwrap();
        assert!(
            access::load(home.path()).import.is_some(),
            "an account with no shortcut file has an empty library"
        );
        assert!(!access::may_look(home.path()));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_look_that_finds_no_steam_is_not_spent() {
        let home = fresh();
        std::fs::write(home.path().join("settings.json"), br#"{"SteamTile":true}"#).unwrap();
        initialise_steam_access(home.path());
        assert!(access::may_look(home.path()), "the home may hold a tile");
        let looks = Cell::new(0);
        let discover = || {
            looks.set(looks.get() + 1);
            None
        };
        migrate_shortcuts_with(home.path(), &discover).unwrap();
        assert_eq!(looks.get(), 1);
        assert!(access::load(home.path()).import.is_none());
        assert!(access::may_look(home.path()), "a later start tries again");
    }

    #[test]
    fn the_label_answers_from_the_record_without_steam() {
        let home = fresh();
        initialise_steam_access(home.path());
        let profile = home.path().join("profiles/default");
        std::fs::create_dir_all(&profile).unwrap();
        let record = json!({"name": "Angela"});
        let version = home.path().join("versions/v1");
        let builder = version.join(executable());
        let absent = || None;
        assert!(!installed_with(
            home.path(),
            &profile,
            &record,
            &builder,
            &absent
        ));
        access::remember(
            home.path(),
            &[access::Tile {
                title: "Longshot".into(),
                app: 42,
                profile: "default".into(),
                version: version_key(&version),
            }],
        )
        .unwrap();
        // Steam cannot be read here at all: the last known answer stands.
        assert!(installed_with(
            home.path(),
            &profile,
            &record,
            &builder,
            &absent
        ));
    }

    #[test]
    fn a_missing_steam_keeps_the_launcher_tile_record() {
        let home = fresh();
        initialise_steam_access(home.path());
        let absent = || None;
        assert!(!launcher_tile_present_with(home.path(), &absent));
        access::remember(
            home.path(),
            &[access::Tile {
                title: LAUNCHER_TILE.into(),
                app: 7,
                profile: String::new(),
                version: String::new(),
            }],
        )
        .unwrap();
        assert!(
            launcher_tile_present_with(home.path(), &absent),
            "an unreadable Steam must not erase what was verified"
        );
    }
}
