mod modules;
mod options;
use crate::{home, players};
use anyhow::{Context, Result, bail, ensure};
pub(super) use modules::{
    accepted_streamline, record_streamline_receipt, set_modules, set_streamline,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Stdio},
};

use super::process::{Cancel, Context as Builder, executable};

pub(super) const INSTALLING: &str = ".launcher-installing";

#[derive(Clone, Debug)]
pub(super) struct Version {
    pub tag: String,
    pub folder: PathBuf,
    pub id: String,
    pub default: bool,
    modules: Option<Vec<&'static str>>,
    streamline: bool,
    /// The folder wrote its record: it holds a complete version.
    described: bool,
    previous_tags: Vec<String>,
}

impl Version {
    fn is_listed(&self) -> bool {
        self.described
    }

    fn owns_build(&self, path: &Path) -> bool {
        is_build_in(path, &self.folder.join("builds"))
    }

    fn undescribed(folder: PathBuf) -> Result<Self> {
        let tag = folder
            .file_name()
            .context("Invalid version folder")?
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            tag: tag.clone(),
            id: tag,
            folder,
            default: false,
            modules: None,
            streamline: false,
            described: false,
            previous_tags: vec![],
        })
    }

    fn from_record(entry: super::registry::Described, default: Option<&str>) -> Self {
        let record = &entry.record;
        Self {
            tag: entry.tag().to_owned(),
            id: entry.id().to_owned(),
            default: default == Some(entry.id()),
            modules: modules::recorded(record),
            streamline: modules::recorded_streamline(record),
            described: true,
            previous_tags: record["previousTags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tag| tag.as_str().map(str::to_owned))
                .collect(),
            folder: entry.folder,
        }
    }
}

pub(super) fn is_build_in(path: &Path, builds: &Path) -> bool {
    path.parent().is_some_and(|dir| {
        dir == builds
            || dir
                .canonicalize()
                .is_ok_and(|dir| builds.canonicalize().is_ok_and(|builds| dir == builds))
    })
}
pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

pub(super) fn linked(path: &Path) -> bool {
    crate::fsx::linked_location(path).unwrap_or(false)
}

pub fn managed_folder(folder: &Path) -> bool {
    let program = folder.join(executable());
    folder.file_name().is_some()
        && !linked(folder)
        && folder.is_dir()
        && !linked(&program)
        && program.is_file()
}

/// Every folder the launcher owns that holds a builder, complete or not.
pub(super) fn installed(home_dir: &Path) -> Result<Vec<Version>> {
    let described = listed(home_dir)?;
    let mut versions = Vec::new();
    for folder in super::managed_folders(home_dir)? {
        versions.push(match described.iter().find(|v| v.folder == folder) {
            Some(version) => version.clone(),
            None => Version::undescribed(folder)?,
        });
    }
    sort(&mut versions);
    Ok(versions)
}

fn sort(versions: &mut [Version]) {
    versions.sort_by(|a, b| {
        b.default
            .cmp(&a.default)
            .then_with(|| b.tag.cmp(&a.tag))
            .then_with(|| a.folder.cmp(&b.folder))
    });
}

/// A complete release in a folder an earlier launcher found without recording it.
pub(super) fn completed_disk_release(folder: &Path) -> Option<String> {
    let build = folder.join("builds/default");
    let release = folder.join("longshot_release.json");
    let record = build.join("longshot_build.json");
    if !managed_folder(folder)
        || folder.join(INSTALLING).exists()
        || !players::is_dir(&folder.join("builds"))
        || !players::is_dir(&build)
        || !players::is_file(&release)
        || !players::is_file(&record)
    {
        return None;
    }
    let release = home::read_json(&release).ok()?;
    let tag = release["version"].as_str().filter(|s| valid_name(s))?;
    let record = home::read_json(&record).ok()?;
    (release["v"] == 1
        && record["format"] == 1
        && record["builder"] == tag
        && has_game_program(&build))
    .then(|| tag.to_owned())
}

/// The versions: every folder that describes itself, the default first.
pub(super) fn listed(home_dir: &Path) -> Result<Vec<Version>> {
    let default = super::registry::default_id(home_dir);
    let mut found: Vec<_> = super::registry::described(home_dir)?
        .into_iter()
        .map(|entry| Version::from_record(entry, default.as_deref()))
        .collect();
    sort(&mut found);
    Ok(found)
}

pub(crate) struct StorageVersion {
    pub folder: PathBuf,
    pub tag: Option<String>,
    pub completed: bool,
    /// Storage offers Remove: a complete version, or an unfinished folder this launcher made.
    pub removable: bool,
}

/// The release whose tools a folder holds, by the receipt its download left.
fn receipt_tag(folder: &Path) -> Option<String> {
    home::read_json(&folder.join(super::releases::RELEASE_RECORD))
        .ok()
        .filter(|receipt| receipt["v"] == 1)
        .and_then(|receipt| {
            receipt["version"]
                .as_str()
                .filter(|tag| valid_name(tag))
                .map(str::to_owned)
        })
}

/// The version Remove on Storage names. An unfinished folder of the launcher's has no record:
/// it is named after the release whose tools it holds.
pub(super) fn removal_target(home: &Path, folder: &Path) -> Result<Version> {
    if let Some(version) = listed(home)?.into_iter().find(|v| v.folder == folder) {
        return Ok(version);
    }
    ensure!(
        storage_versions(home)?
            .iter()
            .any(|entry| entry.removable && entry.folder == folder),
        "The selected version is no longer in this library."
    );
    let mut version = Version::undescribed(folder.to_owned())?;
    if let Some(tag) = receipt_tag(folder) {
        version.tag = tag;
    }
    Ok(version)
}

/// Completed versions and additional version folders with staged or unfinished builds.
pub(crate) fn storage_versions(home: &Path) -> Result<Vec<StorageVersion>> {
    let completed = listed(home)?;
    let reserved = super::registry::stable_only(home)?;
    let mut seen = std::collections::BTreeSet::new();
    let actual = |folder: &Path| folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
    let mut rows: Vec<_> = completed
        .into_iter()
        .filter(|version| seen.insert(actual(&version.folder)))
        .map(|version| StorageVersion {
            folder: version.folder,
            tag: Some(version.tag),
            completed: true,
            removable: true,
        })
        .collect();
    for folder in super::registry::candidates(home)? {
        if !seen.insert(actual(&folder)) || super::registry::overlaps(&folder, &reserved) {
            continue;
        }
        rows.push(StorageVersion {
            tag: receipt_tag(&folder),
            completed: false,
            removable: super::owned_folder(home, &folder),
            folder,
        });
    }
    Ok(rows)
}

pub(super) fn current<'a>(versions: &'a [Version], profile: &Value) -> Option<&'a Version> {
    profile["version"]
        .as_str()
        .and_then(|key| {
            versions
                .iter()
                .find(|v| v.id == key)
                .or_else(|| versions.iter().find(|v| v.tag == key))
                .or_else(|| {
                    versions
                        .iter()
                        .find(|v| v.previous_tags.iter().any(|tag| tag == key))
                })
        })
        .or_else(|| versions.first())
}

pub(super) fn selected(home_dir: &Path, requested: Option<&Path>) -> Result<Version> {
    match requested {
        Some(folder) => by_folder(home_dir, folder),
        None => for_profile(home_dir, &players::current_dir(home_dir)?),
    }
}

fn require_deck_card(folder: &Path) -> Result<()> {
    if cfg!(target_os = "linux")
        && let Ok(relative) = folder.strip_prefix("/run/media/deck")
        && let Some(card) = relative.components().next()
    {
        ensure!(
            Path::new("/run/media/deck").join(card).is_dir(),
            "Reinsert the SD card that contains this Longshot version, then try again."
        );
    }
    Ok(())
}

fn by_folder(home_dir: &Path, folder: &Path) -> Result<Version> {
    let folder = std::path::absolute(folder)?;
    require_deck_card(&folder)?;
    listed(home_dir)?
        .into_iter()
        .find(|v| folder == v.folder || v.owns_build(&folder))
        .context("This folder does not belong to an installed Longshot version.")
}

pub(super) fn for_profile(home_dir: &Path, profile: &Path) -> Result<Version> {
    let prefs = home::read_json(&profile.join("profile.json"))?;
    let versions = listed(home_dir)?;
    if let Some(id) = prefs["version"].as_str()
        && !versions.iter().any(|v| v.id == id || v.tag == id)
    {
        // A version on a removed SD card is missing from the scan.
        require_deck_card(&super::install_root(home_dir, &home::settings(home_dir)?))?;
    }
    current(&versions, &prefs)
        .cloned()
        .context("Pick your game files and build a version of Longshot first.")
}

pub fn select_folder(home_dir: &Path, folder: &Path) -> Result<()> {
    let version = selected(home_dir, Some(folder))?;
    remember(home_dir, &version, false)
}

pub(super) fn remember(home_dir: &Path, version: &Version, played: bool) -> Result<()> {
    remember_for(&players::current_dir(home_dir)?, version, played)
}

fn remember_for(profile: &Path, version: &Version, played: bool) -> Result<()> {
    players::patch_profile(profile, |object| {
        object.insert("version".into(), json!(version.id));
        if played {
            object.insert("last_played".into(), json!(chrono::Utc::now().to_rfc3339()));
        }
    })
}

fn prepare_profile(builder: &Builder) -> Result<()> {
    fs::create_dir_all(builder.profile.join("saves"))?;
    let data = home::read_json(&builder.profile.join("profile.json"))?;
    if data["game"].as_str().is_some_and(|game| !game.is_empty()) {
        return Ok(());
    }
    let default = super::registry::default_id(&builder.home);
    let mut records: Vec<_> = super::registry::described(&builder.home)?
        .into_iter()
        .map(|entry| entry.record)
        .collect();
    records.sort_by_key(|record| {
        std::cmp::Reverse((
            record["id"].as_str() == default.as_deref(),
            record["updated"].as_str().map(str::to_owned),
        ))
    });
    let known = super::source::read(&builder.settings)
        .or_else(|| records.iter().find_map(super::source::read));
    if let Some(game) = known {
        players::patch_profile(&builder.profile, |profile| {
            if profile
                .get("game")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                profile.insert("game".into(), json!(game));
            }
        })?;
    }
    Ok(())
}

pub(crate) struct Session {
    pub(super) child: Child,
    #[cfg(windows)]
    job: Option<super::process::ChildJob>,
    pub(super) output: Option<super::launch::LaunchOutput>,
    pub(super) steam_opener: bool,
    pub(super) folder: PathBuf,
    pub(super) profile: PathBuf,
}

impl Session {
    pub(super) fn cancel_rebuild(&mut self) -> std::io::Result<()> {
        #[cfg(windows)]
        self.job
            .as_ref()
            .ok_or_else(|| std::io::Error::other("The builder has no launch job."))?
            .terminate()?;
        #[cfg(not(windows))]
        super::process::kill_tree(&mut self.child);
        Ok(())
    }
}

pub(super) fn shortcut_version(home: &Path, key: Option<&Path>, profile: &Path) -> Result<Version> {
    match key {
        Some(key) if key.to_str().is_some_and(valid_name) => {
            if let Some(v) = listed(home)?
                .into_iter()
                .find(|v| v.id == key.to_string_lossy())
            {
                return Ok(v);
            }
            by_folder(home, key)
        }
        Some(folder) => by_folder(home, folder),
        None => for_profile(home, profile),
    }
}

pub fn play(
    home_dir: &Path,
    folder: Option<&Path>,
    profile: Option<&Path>,
    confirm: impl FnOnce(&[crate::mods::trust::Grant]) -> Result<bool>,
) -> Result<Option<Session>> {
    let launch = if profile.is_some() {
        LaunchMode::PinnedShortcut
    } else {
        LaunchMode::Shortcut
    };
    let profile = match profile {
        Some(path) => Builder::for_profile(home_dir, path)?.profile,
        None => players::current_dir(home_dir)?,
    };
    let version = shortcut_version(home_dir, folder, &profile)?;
    let exe = version.folder.join(executable());
    let grants = crate::mods::trust::pending(home_dir, &exe, &profile)?;
    if !grants.is_empty() {
        if !confirm(&grants)? {
            return Ok(None);
        }
        crate::mods::trust::approve_all(home_dir, &exe, &profile, &grants)?;
    }
    start_for(
        home_dir,
        &version.folder,
        &profile,
        launch,
        &Cancel::default(),
    )
    .map(Some)
}

/// Where a play was asked from. Every one runs the same `play --profile <dir>`. The window reads its `--output json`
/// events on its Launch page; a shortcut leaves the launcher out of sight and lets the builder show its own windows
/// (`--output user`: its progress window for a build or a shader preparation, its message boxes for a failure).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LaunchMode {
    /// The launcher's window: its Launch page shows the builder's events, and its Stop ends the builder.
    Window,
    /// A shortcut without a profile: Steam may open its own tile for it.
    Shortcut,
    /// A Steam tile for a specific profile: never routed through Steam again, which would reopen itself.
    PinnedShortcut,
}

pub(super) fn start_for(
    home_dir: &Path,
    folder: &Path,
    profile: &Path,
    mode: LaunchMode,
    cancel: &Cancel,
) -> Result<Session> {
    let builder = Builder::for_profile(home_dir, profile)?;
    let version = by_folder(home_dir, folder)?;
    builder.prepare_mod_store()?;
    prepare_profile(&builder)?;
    let exe = version.folder.join(executable());
    // Refuses a builder of another protocol before Steam or the builder is asked anything.
    // Shortcuts have no window probe: resolve the current profile again, since enabling a code mod can change its build.
    let found =
        super::info::describe(&builder, &version.folder, super::info::PLAY_TIMEOUT, cancel)?;
    // A busy or unwritable profile must not turn a successful spawn into another Play request.
    let remember_play = || {
        if let Err(e) = remember_for(profile, &version, true) {
            eprintln!("Could not remember the last played version: {e}");
        }
    };
    // A play that must build or prepare shaders first shows its progress in the window, not behind Steam's tile.
    if mode != LaunchMode::PinnedShortcut
        && found.up_to_date
        && let Some(opener) = super::steam::route(&builder, &exe)
    {
        crate::diagnostics::event("Game launched through Steam");
        remember_play();
        return Ok(Session {
            child: opener,
            #[cfg(windows)]
            job: None,
            output: None,
            steam_opener: true,
            folder: version.folder,
            profile: builder.profile,
        });
    }
    super::sharing::before_play(&builder, &exe, &found.folder)?;
    let enabled =
        modules::prepare_play_on(&builder, &version, found.can("streamline"), cfg!(windows))?;
    let mut cmd = super::builder_cli::invoke_for(
        &builder,
        &exe,
        super::builder_cli::Invoke::Play {
            own_windows: mode != LaunchMode::Window,
        },
        mode == LaunchMode::Window,
    )?;
    if !cfg!(windows)
        && enabled.contains(&"fsr4")
        && let Some(library) = super::upscaler::library_for(&version.folder)
        && let Some(dir) = library.parent()
    {
        cmd.env("RX_VK_FSR_DIR", dir);
    }
    cmd.stdin(Stdio::null());
    let output = Some(
        super::launch::LaunchOutput::attach(&mut cmd, &builder.home.join("logs"))
            .context("Could not open game launch output")?,
    );
    #[cfg(windows)]
    let (job, child) = if mode == LaunchMode::Window {
        // Explicit cancellation can stop the tree. Closing the launcher releases only its handle.
        let (job, child) = super::process::ChildJob::spawn(&mut cmd, false)
            .context("Longshot could not start in its Windows job")?;
        (Some(job), child)
    } else {
        (
            None,
            super::process::spawn_builder(&mut cmd).context("Longshot could not start")?,
        )
    };
    #[cfg(not(windows))]
    let child = super::process::spawn_builder(&mut cmd).context("Longshot could not start")?;
    crate::diagnostics::event("Game builder started");
    remember_play();
    Ok(Session {
        child,
        #[cfg(windows)]
        job,
        output,
        steam_opener: false,
        folder: version.folder,
        profile: builder.profile,
    })
}

/// Describe a completed build: the folder's record is written last, keeping its id,
/// creation time and earlier tags when it is rebuilt or updated in place.
pub(super) fn register(
    home_dir: &Path,
    tag: &str,
    game: &Path,
    folder: &Path,
    upscalers: &[&str],
) -> Result<()> {
    ensure!(valid_name(tag), "Invalid builder version.");
    let version = folder
        .parent()
        .filter(|builds| builds.file_name().is_some_and(|n| n == "builds"))
        .and_then(Path::parent)
        .context("The game folder is not in a version folder.")?;
    if version.parent() == Some(home_dir.join("versions").as_path())
        && !version.join(".longshot-launcher-owner").exists()
    {
        super::library::record_moved_version(home_dir, version)?;
    }
    let now = chrono::Utc::now().to_rfc3339();
    let mut record = match super::registry::record(version) {
        Some(record) => record,
        None => {
            // A fresh folder's name is unique. A folder named after its release takes the tag.
            let name = version
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()));
            let preferred = name.unwrap_or(tag);
            let taken: Vec<_> = super::registry::described(home_dir)?
                .iter()
                .map(|d| d.id().to_owned())
                .collect();
            let mut id = preferred.to_owned();
            let mut suffix = 2;
            while taken.contains(&id) {
                id = format!("{preferred}-{suffix}");
                suffix += 1;
            }
            json!({"format": 1, "id": id, "created": now})
        }
    };
    let previous = record["version"].as_str().map(str::to_owned);
    describe_release(&mut record, tag, previous.as_deref());
    record["home"] = json!(home_dir);
    record["build"] = json!(folder.file_name().context("Invalid game folder")?);
    record["updated"] = json!(now);
    for (key, value) in super::source::fields(game)? {
        record[key] = value;
    }
    record["nupInPlace"] = json!(!game.is_dir());
    let keep_xess = !cfg!(windows)
        && modules::recorded(&record).is_some_and(|modules| modules.contains(&"xess"));
    modules::write(&mut record, upscalers);
    if keep_xess {
        record["xess"] = json!(true);
    }
    let first = super::registry::default_id(home_dir).is_none_or(|id| {
        !super::registry::described(home_dir).is_ok_and(|all| all.iter().any(|d| d.id() == id))
    });
    super::registry::write_record(version, &record)?;
    if first {
        super::registry::set_default(home_dir, record["id"].as_str())?;
    }
    Ok(())
}

fn describe_release(record: &mut Value, tag: &str, previous: Option<&str>) {
    record["name"] = json!(tag);
    record["version"] = json!(tag);
    record["channel"] = json!(super::channel::Channel::from_prefix(tag).registry_name());
    if let Some(old) = previous.filter(|old| *old != tag) {
        let mut tags = record["previousTags"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !tags.iter().any(|t| t == old) {
            tags.push(json!(old));
        }
        record["previousTags"] = json!(tags);
    }
}

/// New tools landed in a version folder for an update. The folder keeps its game until
/// the build replaces it, so its record now names the release its tools are.
pub(super) fn retag(folder: &Path, tag: &str) -> Result<()> {
    ensure!(valid_name(tag), "Invalid builder version.");
    let mut record = super::registry::record(folder)
        .context("This version folder has no record. Choose it again.")?;
    let previous = record["version"].as_str().map(str::to_owned);
    describe_release(&mut record, tag, previous.as_deref());
    record["updated"] = json!(chrono::Utc::now().to_rfc3339());
    super::registry::write_record(folder, &record)
}

pub(super) fn organized_build(build: &Path) -> bool {
    players::is_file(&build.join("data/image.bin"))
}

pub(super) fn safe_tree(folder: &Path) -> Result<Vec<home::FileLease>> {
    Ok(scan_version_tree(folder, false, false)?.locks)
}

pub(super) fn installed_tree(folder: &Path) -> Result<Vec<home::FileLease>> {
    Ok(scan_version_tree(folder, true, false)?.locks)
}

/// longshot-builder's default profile in a version folder: a game started without the launcher's `--profile` keeps
/// its saves, settings and mods there. Only this exact name is the builder's: another spelling (`Profile` on a
/// case-sensitive file system) is the player's own data, and stops a removal like any other.
const OWN_PROFILE: &str = "profile";

/// What removing a version does with its own profile ([`OWN_PROFILE`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnProfile {
    /// It becomes a launcher profile, then the version goes (Remove on a version, or Remove everything keeping saves).
    Keep,
    /// It goes with the version: Remove everything, the player having chosen to remove the saves too.
    Remove,
}

/// The version's own profile in `folder` ([`OWN_PROFILE`]), by its exact name.
fn own_profile(folder: &Path) -> Option<PathBuf> {
    fs::read_dir(folder)
        .ok()?
        .flatten()
        .find(|e| e.file_name() == OWN_PROFILE)
        .map(|e| e.path())
        .filter(|path| players::is_dir(path))
}

/// Whether the version in `folder` has its own profile ([`OWN_PROFILE`]), which removing it keeps.
pub(super) fn has_own_profile(folder: &Path) -> bool {
    own_profile(folder).is_some()
}

#[derive(Default)]
struct VersionTree {
    locks: Vec<home::FileLease>,
    settings: Vec<PathBuf>,
    /// The version's own profile ([`OWN_PROFILE`]), when the scan was asked to set it aside.
    own_profile: Option<PathBuf>,
}

fn scan_version_tree(
    folder: &Path,
    allow_runtime_settings: bool,
    set_aside_own_profile: bool,
) -> Result<VersionTree> {
    let mut tree = VersionTree::default();
    ensure!(
        !linked(folder) && folder.is_dir(),
        "This version folder is missing or is a link."
    );
    let mut dirs = vec![folder.to_owned()];
    while let Some(dir) = dirs.pop() {
        ensure!(
            !players::is_dir(&dir.join("romfs")) || !players::is_file(&dir.join("exefs/main")),
            "This folder contains an original game dump at {:?}. Its contents have been kept.",
            dir.strip_prefix(folder)?
        );
        for e in fs::read_dir(&dir)? {
            let e = e?;
            let path = e.path();
            // Not scanned: it moves to the launcher's profiles whole, or goes with the version when the player chose
            // to remove saves. Only the exact name: any other spelling is checked below like the rest.
            if set_aside_own_profile
                && dir == folder
                && e.file_name() == OWN_PROFILE
                && players::is_dir(&path)
            {
                tree.own_profile = Some(path);
                continue;
            }
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            let runtime_settings = allow_runtime_settings
                && is_build_settings(folder, &dir, &name)
                && players::is_file(&path);
            ensure!(
                runtime_settings
                    || (!matches!(
                        name.as_str(),
                        "save"
                            | "save-work"
                            | "saves"
                            | "user"
                            | "profile"
                            | "profiles"
                            | "profile.json"
                            | "settings.ini"
                            | "settings.toml"
                            | "longshot_options.ini"
                    ) && !name.ends_with(".nup")
                        && !name.ends_with(".nx")),
                "This folder contains protected data at {:?}. Its contents have been kept.",
                path.strip_prefix(folder)?
            );
            if runtime_settings {
                tree.settings.push(path);
            }
            let kind = e.file_type()?;
            ensure!(
                !linked(&e.path()) || !e.path().is_dir(),
                "A folder here is a symbolic link."
            );
            if kind.is_dir() {
                dirs.push(e.path());
            }
            if name == ".longshot-builder.lock" && kind.is_file() {
                tree.locks.push(
                    home::FileLease::try_acquire(
                        fs::File::open(e.path())?,
                        crate::fsx::LockMode::Exclusive,
                    )
                    .context("This version is being used by a builder.")?,
                );
            }
        }
    }
    Ok(tree)
}

/// A game's settings in a build: at its top, or in its settings folder (`config/`, or `settings/` for a game that keeps
/// them in a folder of their own: `settings.toml`, and the older files it moved in or carried there).
fn is_build_settings(version: &Path, dir: &Path, name: &str) -> bool {
    if !matches!(
        name,
        "settings.ini" | "settings.toml" | "longshot_options.ini"
    ) {
        return false;
    }
    let build = if dir
        .file_name()
        .is_some_and(|name| name == "config" || name == "settings")
    {
        dir.parent().unwrap_or(dir)
    } else {
        dir
    };
    build.parent() == Some(version.join("builds").as_path())
        && (organized_build(build) || has_game_program(build))
}

fn has_game_program(build: &Path) -> bool {
    [
        "longshot",
        "longshot.exe",
        "bin/longshot",
        "bin/longshot.exe",
    ]
    .iter()
    .any(|name| players::is_file(&build.join(name)))
}

/// Remove `version`. Its own profile, if it has one, becomes a launcher profile first ([`OwnProfile::Keep`]: its name
/// is returned) or goes with it ([`OwnProfile::Remove`]).
pub(super) fn delete(
    home_dir: &Path,
    version: &Version,
    own: OwnProfile,
) -> Result<Option<String>> {
    let _library = super::move_lease(home_dir)?;
    players::ensure_idle()?;
    delete_when_idle(home_dir, version, own)
}

pub(super) fn delete_when_idle(
    home_dir: &Path,
    version: &Version,
    own: OwnProfile,
) -> Result<Option<String>> {
    let folder = &version.folder;
    let owned = super::owned_folder(home_dir, folder);
    ensure!(
        managed_folder(folder),
        "This version folder is missing or no longer contains a Longshot builder."
    );
    if version.is_listed() || !owned {
        ensure!(
            listed(home_dir)?.iter().any(|current| {
                current.folder == *folder && current.id == version.id && current.tag == version.tag
            }),
            "The selected version is no longer in this library."
        );
    }
    if !owned {
        ensure!(
            crate::fsx::direct(folder),
            "This version folder or one of its parents is a link."
        );
    }
    if let Some(protection) = crate::storage::installation_protection(
        home_dir,
        folder,
        crate::storage::InstallationCheck::Remove,
    )? {
        let reason = match protection {
            crate::storage::InstallationProtection::StableRegistry(_) => {
                "The previous launcher's build list still references this folder"
            }
            crate::storage::InstallationProtection::Other(_) => {
                "This version overlaps a protected game source or external build"
            }
        };
        bail!(
            "Removal stopped. {reason}: {}",
            home::display(protection.path())
        );
    }
    if owned {
        super::library::removable(home_dir, folder)?;
    } else {
        super::library::removable_contents(folder)?;
    }
    let tree = scan_version_tree(folder, true, true)?;
    options::recover(home_dir, version, &tree.settings)
        .context("Could not preserve the build’s game settings before removal")?;
    // Every check has passed: the version's own profile goes to the launcher's profiles, then the version.
    let kept = tree
        .own_profile
        .as_deref()
        .filter(|_| own == OwnProfile::Keep)
        .map(|profile| players::adopt_version_profile(home_dir, profile, &version.tag))
        .transpose()
        .context("Could not keep this version’s own profile, so the version was not removed")?;
    if kept.is_some() {
        crate::diagnostics::event("Version removal kept the version's own profile");
    } else if tree.own_profile.is_some() {
        crate::diagnostics::event("Version removal deleted the version's own profile");
    }
    let removed = (|| -> Result<()> {
        let guards = tree.locks;
        let parent = version.folder.parent().unwrap();
        let quarantine = tempfile::Builder::new()
            .prefix(".removing-")
            .tempdir_in(parent)?;
        let staged = quarantine.path().join(&version.tag);
        let guards = stage_for_removal(&version.folder, &staged, guards)
            .context("Could not move the version folder before removal")?;
        // The record moved with the folder: the version is gone from the list.
        if super::registry::default_id(home_dir).as_deref() == Some(version.id.as_str())
            && let Err(error) = super::registry::set_default(home_dir, None)
        {
            eprintln!("Could not clear the default version: {error:#}");
        }
        drop(guards);
        quarantine.close().context(
            "The version was removed from the launcher, but its files could not all be deleted.",
        )?;
        Ok(())
    })();
    match (removed, &kept) {
        (Err(error), Some(name)) => {
            Err(error.context(format!("Its own profile is now “{name}” in Profiles")))
        }
        (removed, _) => removed.map(|()| kept),
    }
}

pub(super) fn stage_for_removal(
    folder: &Path,
    staged: &Path,
    mut guards: Vec<home::FileLease>,
) -> std::io::Result<Vec<home::FileLease>> {
    // Windows refuses to move a directory while files inside it are open.
    // Check the leases first, then let the rename reject any remaining opens.
    if cfg!(windows) {
        guards.clear();
    }
    fs::rename(folder, staged)?;
    Ok(guards)
}

#[cfg(test)]
mod removal {
    use super::*;

    #[test]
    fn removes_a_discovered_copy_but_keeps_other_folders_and_protected_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path().join("launcher");
        let data = temp.path().join("data");
        let folder = data.join("versions/copy");
        let neighbor = data.join("versions/other");
        for path in [&folder, &neighbor] {
            crate::game::fake_version(path)?;
        }
        super::super::registry::write_record(
            &folder,
            &json!({"format":1,"id":"copy","version":"nightly-1"}),
        )?;
        home::patch_settings(&home, &json!({"dataFolder": &data}))?;
        assert!(!super::super::owned_folder(&home, &folder));
        let version = selected(&home, Some(&folder))?;
        let build = folder.join("builds/default");

        let stable = home.join(super::super::registry::STABLE);
        home::write_json(&stable, &json!({"format":1,"builds":[{"folder":build}]}))?;
        assert!(
            delete_when_idle(&home, &version, OwnProfile::Keep)
                .unwrap_err()
                .to_string()
                .contains("previous launcher")
        );
        let stale = build.join("old-build");
        home::write_json(&stable, &json!({"format":1,"builds":[{"folder":stale}]}))?;
        let unreadable = data.join("profiles/default");
        fs::create_dir_all(&unreadable)?;
        fs::write(unreadable.join("profile.json"), b"{")?;

        let source = build.join("original.nup");
        fs::write(&source, b"fixture")?;
        assert!(
            delete_when_idle(&home, &version, OwnProfile::Keep)
                .unwrap_err()
                .to_string()
                .contains("protected data")
        );
        fs::remove_file(source)?;

        let dump = build.join("original");
        fs::create_dir_all(dump.join("romfs"))?;
        fs::create_dir_all(dump.join("exefs"))?;
        fs::write(dump.join("exefs/main"), b"fixture")?;
        assert!(
            delete_when_idle(&home, &version, OwnProfile::Keep)
                .unwrap_err()
                .to_string()
                .contains("original game dump")
        );
        assert!(dump.join("exefs/main").is_file());
        fs::remove_dir_all(dump)?;

        let runtime_config = build.join("config/settings.ini");
        fs::create_dir_all(runtime_config.parent().unwrap())?;
        fs::write(&runtime_config, b"fixture runtime settings")?;
        assert!(delete_when_idle(&home, &version, OwnProfile::Keep).is_err());
        assert!(runtime_config.is_file());

        let image = build.join("data/image.bin");
        fs::create_dir_all(image.parent().unwrap())?;
        fs::write(image, [])?;
        let misplaced_config = build.join("settings.ini");
        let legacy_config = build.join("longshot_options.ini");
        fs::write(misplaced_config, b"fixture misplaced settings")?;
        fs::write(legacy_config, b"fixture legacy settings")?;
        let outside_config = build.join("data/settings.ini");
        fs::write(&outside_config, b"fixture unrecognized settings")?;
        assert!(delete_when_idle(&home, &version, OwnProfile::Keep).is_err());
        assert!(outside_config.is_file());
        fs::remove_file(outside_config)?;
        // (a game that keeps its settings in a folder of their own, started without a profile)
        let folder_config = build.join("settings/settings.toml");
        fs::create_dir_all(folder_config.parent().unwrap())?;
        fs::write(&folder_config, b"fixture folder settings")?;

        let save = build.join("user/save");
        fs::create_dir_all(&save)?;
        fs::write(save.join("slot.sav"), b"fixture save")?;
        assert!(delete_when_idle(&home, &version, OwnProfile::Keep).is_err());
        assert!(save.join("slot.sav").is_file());
        fs::remove_dir_all(build.join("user"))?;

        delete_when_idle(&home, &version, OwnProfile::Keep)?;
        let saved = fs::read_dir(data.join("recovered-settings"))?
            .map(|entry| fs::read(entry?.path()))
            .collect::<std::io::Result<std::collections::BTreeSet<_>>>()?;
        assert_eq!(
            saved,
            [
                b"fixture runtime settings".to_vec(),
                b"fixture misplaced settings".to_vec(),
                b"fixture legacy settings".to_vec(),
                b"fixture folder settings".to_vec(),
            ]
            .into()
        );
        assert!(unreadable.join("profile.json").is_file());
        assert!(!folder.exists());
        assert!(neighbor.join(executable()).is_file());
        assert!(listed(&home)?.is_empty());
        Ok(())
    }

    #[test]
    fn removal_identifies_and_preserves_a_registered_source() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let folder = home.join("versions/nightly-1");
        crate::game::fake_version(&folder)?;
        let source = folder.join("original.nup");
        fs::write(&source, b"fixture")?;
        register(
            home,
            "nightly-1",
            &source,
            &folder.join("builds/default"),
            &[],
        )?;
        let version = installed(home)?.pop().unwrap();
        let error = delete_when_idle(home, &version, OwnProfile::Keep).unwrap_err();
        assert!(error.to_string().contains(&home::display(&source)));
        assert_eq!(fs::read(source)?, b"fixture");
        assert_eq!(listed(home)?.len(), 1);
        Ok(())
    }

    #[test]
    fn removes_an_idle_version_with_a_builder_lock_file() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let folder = home.join("versions/nightly-1");
        crate::game::fake_version(&folder)?;
        let build = folder.join("builds/default");
        let lock = build.join(".longshot-builder.lock");
        let guard = home::FileLease::try_acquire(
            fs::File::create(&lock)?,
            crate::fsx::LockMode::Exclusive,
        )?;
        register(home, "nightly-1", home, &build, &[])?;
        let version = installed(home)?.pop().unwrap();
        assert!(version.default);
        let profile = home.join("profiles/default");
        fs::create_dir_all(&profile)?;
        home::write_json(
            &profile.join("profile.json"),
            &json!({"v": 1, "name": "Player", "version": version.id}),
        )?;
        fs::create_dir_all(build.join("data"))?;
        fs::write(build.join("data/image.bin"), [])?;
        fs::create_dir_all(build.join("config"))?;
        let runtime_config = build.join("config/settings.ini");
        fs::write(&runtime_config, b"fps=60")?;
        let error = delete_when_idle(home, &version, OwnProfile::Keep).unwrap_err();
        assert_eq!(
            error.to_string(),
            "This version is being used by a builder."
        );
        assert!(build.is_dir());
        assert_eq!(listed(home)?.len(), 1);

        drop(guard);
        delete_when_idle(home, &version, OwnProfile::Keep)?;
        assert_eq!(fs::read(profile.join("settings.ini"))?, b"fps=60");
        assert!(!folder.exists());
        assert!(listed(home)?.is_empty());
        assert_eq!(super::super::registry::default_id(home), None);
        Ok(())
    }

    /// Runs `test` again in its own process, where no game counts as running: a version's own profile moves only
    /// while no game is, and games other sessions run on this PC must not decide the test (as players::tests does).
    /// True in the first process, which then has nothing left to do.
    fn rerun_without_games(test: &str) -> Result<bool> {
        if std::env::var_os("LONGSHOT_TEST_PLAYER_PROCESSES").is_some() {
            return Ok(false);
        }
        let status = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", test, "--nocapture"])
            .env("LONGSHOT_TEST_PLAYER_PROCESSES", "LongshotLauncher")
            .status()?;
        ensure!(status.success(), "{test} failed in its own process.");
        Ok(true)
    }

    #[test]
    fn an_unfinished_install_in_a_chosen_library_can_be_removed() -> Result<()> {
        if rerun_without_games(
            "game::versions::removal::an_unfinished_install_in_a_chosen_library_can_be_removed",
        )? {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let home = &temp.path().join("launcher");
        players::initialize(home)?;
        let settings = json!({"buildsFolder": temp.path().join("library")});
        home::patch_settings(home, &settings)?;
        let tag = "nightly-9-aaaaaaaa";
        let finished = super::super::library::new_build(home, &settings, tag)?;
        crate::game::fake_version(&finished)?;
        register(home, tag, home, &finished.join("builds/default"), &[])?;
        // A second attempt at the same release, stopped before its record was written.
        let unfinished = super::super::library::new_build(home, &settings, tag)?;
        crate::game::fake_version(&unfinished)?;
        fs::write(unfinished.join(INSTALLING), [])?;
        home::write_json(
            &unfinished.join(super::super::releases::RELEASE_RECORD),
            &json!({"v": 1, "version": tag}),
        )?;

        let target = removal_target(home, &unfinished)?;
        assert_eq!(target.tag, tag);
        delete(home, &target, OwnProfile::Keep)?;
        assert!(!unfinished.exists());
        assert!(finished.exists());
        assert_eq!(listed(home)?.len(), 1);
        assert!(removal_target(home, &unfinished).is_err());
        Ok(())
    }

    /// A version with its own profile: longshot-builder's default profile (`<version>/profile`), which a game
    /// started without the launcher's `--profile` fills with saves and settings (issue #386).
    fn version_with_its_own_profile(home: &Path, tag: &str) -> Result<(Version, PathBuf)> {
        let folder = home.join("versions").join(tag);
        crate::game::fake_version(&folder)?;
        register(home, tag, home, &folder.join("builds/default"), &[])?;
        players::initialize(home)?;
        home::patch_settings(home, &json!({"uiLanguage": "en-US"}))?;
        let own = folder.join("profile");
        fs::create_dir_all(own.join("saves/save/slot_00"))?;
        fs::write(own.join("saves/save/slot_00/progress.sav"), b"fixture save")?;
        fs::write(own.join("settings.ini"), b"fixture settings")?;
        home::write_json(
            &own.join("profile.json"),
            &json!({"v": 1, "game": {"language": "fixture"}}),
        )?;
        let version = installed(home)?.pop().context("no version")?;
        Ok((version, own))
    }

    #[test]
    fn removal_keeps_the_versions_own_profile_as_a_launcher_profile() -> Result<()> {
        if rerun_without_games(
            "game::versions::removal::removal_keeps_the_versions_own_profile_as_a_launcher_profile",
        )? {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let tag = "nightly-830-e58a7f7b";
        let (version, own) = version_with_its_own_profile(home, tag)?;

        delete_when_idle(home, &version, OwnProfile::Keep)?;

        assert!(!version.folder.exists());
        assert!(listed(home)?.is_empty());
        let profiles = players::list_profiles(home)?;
        let kept = profiles
            .iter()
            .find(|p| p.id != "default")
            .context("the version's own profile is not among the launcher's profiles")?;
        assert_eq!(kept.problem, None);
        assert_eq!(kept.name(), format!("Saves from {tag}"));
        assert_eq!(
            fs::read(kept.dir.join("saves/save/slot_00/progress.sav"))?,
            b"fixture save"
        );
        assert_eq!(
            fs::read(kept.dir.join("settings.ini"))?,
            b"fixture settings"
        );
        assert_eq!(kept.file["game"], json!({"language": "fixture"}));
        assert!(!own.exists());
        Ok(())
    }

    #[test]
    fn a_kept_profile_keeps_its_own_name_unless_another_profile_has_it() -> Result<()> {
        if rerun_without_games(
            "game::versions::removal::a_kept_profile_keeps_its_own_name_unless_another_profile_has_it",
        )? {
            return Ok(());
        }
        // Names compare as the profile editor compares them: Unicode lowercase, not ASCII only.
        for (existing, own, shown) in [
            ("Default", "Link", "Link"),
            ("Default", "default", "Saves from nightly-2"),
            ("Émilie", "émilie", "Saves from nightly-2"),
        ] {
            let temp = tempfile::tempdir()?;
            let home = temp.path();
            let (version, own_profile) = version_with_its_own_profile(home, "nightly-2")?;
            players::patch_profile(&home.join("profiles/default"), |file| {
                file.insert("name".into(), json!(existing));
            })?;
            players::patch_profile(&own_profile, |file| {
                file.insert("name".into(), json!(own));
            })?;

            assert_eq!(
                delete_when_idle(home, &version, OwnProfile::Keep)?.as_deref(),
                Some(shown)
            );

            let names = players::list_profiles(home)?
                .iter()
                .map(|p| p.name().to_owned())
                .collect::<Vec<_>>();
            assert_eq!(names, [existing, shown]);
        }
        Ok(())
    }

    #[test]
    fn only_the_builders_exact_profile_name_is_kept_another_spelling_stops_removal() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let (version, own) = version_with_its_own_profile(home, "nightly-4")?;
        // `Profile` beside nothing else here; on a case-sensitive file system it could sit beside `profile`.
        let other = version.folder.join("Profile");
        fs::rename(&own, &other)?;

        let error = delete_when_idle(home, &version, OwnProfile::Keep).unwrap_err();

        assert!(error.to_string().contains("protected data"), "{error:#}");
        assert!(other.join("saves/save/slot_00/progress.sav").is_file());
        assert!(!has_own_profile(&version.folder));
        assert_eq!(players::list_profiles(home)?.len(), 1);
        assert_eq!(listed(home)?.len(), 1);
        Ok(())
    }

    #[test]
    fn removing_everything_with_the_saves_takes_the_versions_own_profile_too() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let (version, _) = version_with_its_own_profile(home, "nightly-5")?;

        assert_eq!(delete_when_idle(home, &version, OwnProfile::Remove)?, None);

        assert!(!version.folder.exists());
        assert_eq!(players::list_profiles(home)?.len(), 1);
        Ok(())
    }

    #[test]
    fn a_kept_profile_is_named_in_the_launchers_language() -> Result<()> {
        if rerun_without_games(
            "game::versions::removal::a_kept_profile_is_named_in_the_launchers_language",
        )? {
            return Ok(());
        }
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let (version, _) = version_with_its_own_profile(home, "nightly-3")?;
        home::patch_settings(home, &json!({"uiLanguage": "pt-BR"}))?;

        assert_eq!(
            delete_when_idle(home, &version, OwnProfile::Keep)?.as_deref(),
            Some("Saves de nightly-3")
        );
        Ok(())
    }

    #[test]
    fn other_protected_data_still_stops_removal_before_the_own_profile_moves() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let (version, own) = version_with_its_own_profile(home, "nightly-1")?;
        let save = version.folder.join("builds/default/user/save");
        fs::create_dir_all(&save)?;
        fs::write(save.join("slot.sav"), b"fixture")?;

        let error = delete_when_idle(home, &version, OwnProfile::Keep).unwrap_err();

        assert!(error.to_string().contains("protected data"), "{error:#}");
        assert!(own.join("saves/save/slot_00/progress.sav").is_file());
        assert_eq!(players::list_profiles(home)?.len(), 1);
        assert_eq!(listed(home)?.len(), 1);
        Ok(())
    }

    #[test]
    fn preserves_saves_held_inside_a_version() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let save = temp.path().join("builds/default/user/save");
        fs::create_dir_all(&save)?;
        fs::write(save.join("slot.sav"), [])?;
        assert!(safe_tree(temp.path()).is_err());
        assert!(save.join("slot.sav").is_file());
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamline_is_a_version_choice_inside_dlss() -> Result<()> {
        use modules::set_streamline_on;
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let nightly = home.join("versions/nightly-42-aaaaaaaa");
        let stable = home.join("versions/v3.2.0");
        for (folder, tag) in [(&nightly, "nightly-42-aaaaaaaa"), (&stable, "v3.2.0")] {
            crate::game::fake_version(folder)?;
            register(home, tag, home, &folder.join("builds/default"), &["dlss"])?;
        }
        let accepted = json!({"streamlineLicense": true});
        // What Play writes into the profile: the choice, the licence, Windows and the channel all count.
        let takes = |folder: &Path, settings: &Value, windows: bool| -> Result<bool> {
            by_folder(home, folder)?.takes_streamline(settings, windows)
        };
        assert!(!by_folder(home, &nightly)?.streamline());
        assert!(
            set_streamline_on(home, &nightly, true, false).is_err(),
            "Linux"
        );
        assert_eq!(set_streamline(home, &nightly, true).is_ok(), cfg!(windows));
        set_streamline_on(home, &nightly, false, true)?;
        // Off by default; the stable channel does not offer it yet.
        assert!(set_streamline_on(home, &stable, true, true).is_err());
        assert!(!takes(&nightly, &accepted, true)?);
        set_streamline_on(home, &nightly, true, true)?;
        assert!(by_folder(home, &nightly)?.streamline());
        assert!(takes(&nightly, &accepted, true)?);
        assert!(!takes(&nightly, &json!({}), true)?, "licence");
        assert!(!takes(&nightly, &accepted, false)?, "Linux");
        assert!(!by_folder(home, &stable)?.streamline());
        // The module list is unchanged: Streamline is not an upscaler.
        assert_eq!(by_folder(home, &nightly)?.modules()?, ["dlss"]);
        set_modules(home, &nightly, &["dlss", "fsr4"])?;
        assert!(by_folder(home, &nightly)?.streamline());
        // Turning DLSS off turns Streamline off with it, in the record as in a new build's.
        set_modules(home, &nightly, &["fsr4"])?;
        assert!(!by_folder(home, &nightly)?.streamline());
        assert!(!takes(&nightly, &accepted, true)?);
        assert!(set_streamline_on(home, &nightly, true, true).is_err());
        set_modules(home, &nightly, &["dlss"])?;
        assert!(!by_folder(home, &nightly)?.streamline());
        set_streamline_on(home, &nightly, true, true)?;
        register(
            home,
            "nightly-42-aaaaaaaa",
            home,
            &nightly.join("builds/default"),
            &["dlss"],
        )?;
        assert!(
            by_folder(home, &nightly)?.streamline(),
            "an update keeps it"
        );
        register(
            home,
            "nightly-42-aaaaaaaa",
            home,
            &nightly.join("builds/default"),
            &[],
        )?;
        assert!(
            !by_folder(home, &nightly)?.streamline(),
            "built without DLSS"
        );
        Ok(())
    }

    /// Play hands the version's choice to a builder that can take it, through the profile, and leaves the profile's
    /// key alone for one that can't.
    #[test]
    fn play_writes_streamline_into_the_profile_only_for_a_builder_that_can() -> Result<()> {
        use modules::{prepare_play_on, set_streamline_on};
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let nightly = home.join("versions/nightly-42-aaaaaaaa");
        crate::game::fake_version(&nightly)?;
        register(
            home,
            "nightly-42-aaaaaaaa",
            home,
            &nightly.join("builds/default"),
            &["dlss"],
        )?;
        let profile = home.join("profiles/default");
        std::fs::create_dir_all(&profile)?;
        let file = profile.join("profile.json");
        let ctx = Builder {
            home: home.into(),
            cache: home.join("cache"),
            profile: profile.clone(),
            settings: json!({"dlssLicense": true, "streamlineLicense": true}),
        };
        let pin = "625db07d4bca5abc67d781c42af7e7fb0761f1b6";
        // Another version of this profile chose Streamline.
        home::write_json(
            &file,
            &json!({"v": 1, "name": "Player", "streamline": true}),
        )?;
        let version = || by_folder(home, &nightly);

        assert_eq!(prepare_play_on(&ctx, &version()?, false, true)?, ["dlss"]);
        let unable = home::read_json(&file)?;
        assert_eq!(
            unable["streamline"], true,
            "a builder that can't: the key as it was"
        );
        assert!(unable["licenses"].get("streamline").is_none());
        assert_eq!(unable["upscalers"], json!(["dlss"]));

        prepare_play_on(&ctx, &version()?, true, true)?;
        let off = home::read_json(&file)?;
        assert!(
            off.get("streamline").is_none(),
            "not chosen for this version: taken out"
        );
        assert!(off["licenses"].get("streamline").is_none());

        set_streamline_on(home, &nightly, true, true)?;
        prepare_play_on(&ctx, &version()?, true, true)?;
        let on = home::read_json(&file)?;
        assert_eq!(on["streamline"], true);
        assert_eq!(on["licenses"]["streamline"], pin);

        set_streamline_on(home, &nightly, false, true)?;
        prepare_play_on(&ctx, &version()?, true, true)?;
        let again = home::read_json(&file)?;
        assert!(again.get("streamline").is_none());
        assert_eq!(again["licenses"]["streamline"], pin, "the consent is kept");

        // Linux never takes it, even from a builder that can.
        set_streamline_on(home, &nightly, true, true)?;
        prepare_play_on(&ctx, &version()?, true, false)?;
        assert!(home::read_json(&file)?.get("streamline").is_none());
        Ok(())
    }

    #[test]
    fn a_folder_is_a_version_once_its_record_is_written() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let version = home.join("versions/v3.2.0");
        fs::create_dir_all(&version)?;
        fs::write(version.join(executable()), [])?;
        assert!(managed_folder(&version));
        assert_eq!(installed(home)?.len(), 1);
        assert!(listed(home)?.is_empty());
        fs::create_dir_all(version.join("builds/default"))?;
        assert!(
            listed(home)?.is_empty(),
            "a build without a record is unfinished"
        );
        register(home, "v3.2.0", home, &version.join("builds/default"), &[])?;
        assert_eq!(listed(home)?.len(), 1);
        let rows = storage_versions(home)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].folder, version);
        assert!(rows[0].completed);
        Ok(())
    }

    #[test]
    fn several_instances_of_one_tag_are_kept_with_their_own_ids() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let mut folders = Vec::new();
        for name in ["0123456789abcdef", "fedcba9876543210", "nightly-5-aaaaaaaa"] {
            let folder = home.join("versions").join(name);
            crate::game::fake_version(&folder)?;
            register(
                home,
                "nightly-5-aaaaaaaa",
                home,
                &folder.join("builds/default"),
                &[],
            )?;
            folders.push(folder);
        }
        let versions = listed(home)?;
        assert_eq!(versions.len(), 3);
        let mut ids: Vec<_> = versions.iter().map(|v| v.id.as_str()).collect();
        ids.sort();
        assert_eq!(
            ids,
            ["0123456789abcdef", "fedcba9876543210", "nightly-5-aaaaaaaa"]
        );
        assert_eq!(versions.iter().filter(|v| v.default).count(), 1);
        Ok(())
    }

    #[test]
    fn an_update_in_place_keeps_the_id_and_remembers_the_earlier_tag() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let folder = home.join("versions/0123456789abcdef");
        crate::game::fake_version(&folder)?;
        let build = folder.join("builds/default");
        register(home, "nightly-1-aaaaaaaa", home, &build, &["dlss"])?;
        let before = super::super::registry::record(&folder).unwrap();
        retag(&folder, "nightly-2-bbbbbbbb")?;
        let version = selected(home, Some(&folder))?;
        assert_eq!(version.tag, "nightly-2-bbbbbbbb");
        assert_eq!(version.id, "0123456789abcdef");
        assert_eq!(version.stored_modules()?, ["dlss"]);
        register(home, "nightly-2-bbbbbbbb", home, &build, &["fsr4"])?;
        let after = super::super::registry::record(&folder).unwrap();
        assert_eq!(after["id"], before["id"]);
        assert_eq!(after["created"], before["created"]);
        assert_eq!(after["previousTags"], json!(["nightly-1-aaaaaaaa"]));
        assert_eq!(
            current(&listed(home)?, &json!({"version":"nightly-1-aaaaaaaa"}))
                .unwrap()
                .folder,
            folder
        );
        Ok(())
    }

    #[test]
    fn changing_modules_is_scoped_to_the_selected_installation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let tag = "nightly-42-aa";
        let a = home.join("versions").join(tag);
        let b = home.join("versions/nightly-42-aa.instance-2");
        for folder in [&a, &b] {
            crate::game::fake_version(folder)?;
            home::write_json(
                &folder.join("builds/default/longshot_build.json"),
                &json!({"upscalers":["dlss"]}),
            )?;
        }
        register(
            home,
            tag,
            &home.join("input.nup"),
            &a.join("builds/default"),
            &[],
        )?;
        super::super::registry::write_record(&b, &json!({"format":1,"id":"b","version":tag}))?;
        assert!(by_folder(home, &a)?.modules()?.is_empty());
        assert_eq!(by_folder(home, &b)?.modules()?, ["dlss"]);
        set_modules(home, &b, &["fsr4"])?;
        assert!(by_folder(home, &a)?.modules()?.is_empty());
        assert_eq!(by_folder(home, &b)?.modules()?, ["fsr4"]);
        assert!(set_modules(home, &b, &["unsupported"]).is_err());
        assert_eq!(by_folder(home, &b)?.modules()?, ["fsr4"]);
        Ok(())
    }

    #[test]
    fn a_record_keeps_unknown_fields_through_a_rebuild() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let version = home.join("versions/v3.2.0");
        crate::game::fake_version(&version)?;
        super::super::registry::write_record(
            &version,
            &json!({"format":1,"id":"existing","version":"v3.2.0","future":[1,2]}),
        )?;
        register(
            home,
            "v3.2.0",
            &home.join("owned.nup"),
            &version.join("builds/default"),
            &["dlss"],
        )?;
        let record = super::super::registry::record(&version).unwrap();
        assert_eq!(record["id"], "existing");
        assert_eq!(record["future"], json!([1, 2]));
        assert_eq!(
            current(&listed(home)?, &json!({"version":"existing"}))
                .unwrap()
                .tag,
            "v3.2.0"
        );
        assert!(selected(home, Some(&home.join("earlier"))).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn linked_versions_root_never_owns_external_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let external = tempfile::tempdir()?;
        let version = external.path().join("v3.4.0");
        crate::game::fake_version(&version)?;
        std::os::unix::fs::symlink(external.path(), temp.path().join("versions"))?;
        assert!(installed(temp.path()).is_err());
        assert!(
            crate::game::remove_managed(
                temp.path(),
                &temp.path().join("versions/v3.4.0"),
                crate::game::OwnProfile::Keep
            )
            .is_err()
        );
        assert!(version.join(executable()).is_file());
        Ok(())
    }

    #[test]
    fn extraction_registered_inside_version_keeps_the_original_copy() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let dir = home.join("versions/v3.3.0");
        let game = dir.join("input");
        fs::create_dir_all(game.join("romfs"))?;
        fs::create_dir_all(game.join("exefs"))?;
        crate::game::fake_version(&dir)?;
        fs::write(game.join("exefs/main"), b"synthetic fixture")?;
        register(home, "v3.3.0", &game, &dir.join("builds/default"), &[])?;
        assert!(crate::game::remove_managed(home, &dir, crate::game::OwnProfile::Keep).is_err());
        assert_eq!(fs::read(game.join("exefs/main"))?, b"synthetic fixture");
        Ok(())
    }
}
