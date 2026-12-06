use super::{disk, saves};
use crate::home;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempfile::Builder;

pub const COLORS: [(&str, &str); 12] = [
    (crate::i18n::key("Sage"), "#7F9D53"),
    (crate::i18n::key("Russet"), "#A9573C"),
    (crate::i18n::key("Mustard"), "#D8A840"),
    (crate::i18n::key("Olive"), "#56643A"),
    (crate::i18n::key("Sand"), "#D8BC8C"),
    (crate::i18n::key("Teal"), "#68A699"),
    (crate::i18n::key("Sky"), "#80AEC9"),
    (crate::i18n::key("Lavender"), "#AC96C5"),
    (crate::i18n::key("Plum"), "#AB7D9E"),
    (crate::i18n::key("Rose"), "#CD8584"),
    (crate::i18n::key("Apricot"), "#DBA06C"),
    (crate::i18n::key("Slate"), "#8399A5"),
];

pub fn valid_id(id: &str) -> bool {
    id == "default"
        || id.strip_prefix("p-").is_some_and(|s| {
            s.len() == 8
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

pub(crate) use crate::home::system_data_folder as data_root;
pub fn backup_root(home: &Path) -> Result<PathBuf> {
    if home::is_portable(home) {
        return Ok(home.join("save-backups"));
    }
    Ok(data_root()?
        .join(if cfg!(windows) {
            "Longshot"
        } else {
            "longshot"
        })
        .join("save-backups"))
}

pub(crate) fn active_dir(home: &Path) -> Result<Option<PathBuf>> {
    let settings = home::settings(home)?;
    let root = home::data_folder(home, &settings).join("profiles");
    if !root.try_exists()? {
        return Ok(None);
    }
    if let Some(id) = settings["currentProfile"].as_str()
        && valid_id(id)
        && disk::is_dir(&root.join(id))
    {
        return Ok(Some(root.join(id)));
    }
    Ok(list(home)?.first().map(|row| root.join(&row.id)))
}

pub(super) fn apply_startup_profile(home: &Path) -> Result<bool> {
    let settings = home::settings(home)?;
    if let Some(id) = settings["startupProfile"].as_str()
        && valid_id(id)
        && read(&home::data_folder(home, &settings).join("profiles").join(id)).is_ok()
    {
        if settings["currentProfile"] != id {
            home::patch_settings(home, &json!({"currentProfile":id}))?;
        }
        return Ok(true);
    }
    Ok(false)
}

pub fn current_dir(home: &Path) -> Result<PathBuf> {
    active_dir(home)?.context("Create a profile first.")
}

pub fn read(dir: &Path) -> Result<Value> {
    disk::require_dir(dir)?;
    let path = dir.join("profile.json");
    disk::require_file(&path)?;
    let v = home::read_json(&path)?;
    ensure!(v.is_object(), "profile.json must contain an object.");
    ensure!(
        v.get("v").is_none_or(|v| v.as_u64() == Some(1)),
        "This profile needs a newer launcher or has an unsupported format."
    );
    Ok(v)
}

// This file is shared with the builder and the mod tools, which lock it the same way (Longshot's
// `launcher-profile` edit lock, since Longshot #3020): an operating-system lock on the file, which
// stays in place. The system lets go of it however its holder ends, so a file left behind never
// keeps an edit out. A live edit is a single JSON read/replace, never a build or save transfer.
//
// A builder before Longshot nightly-1179 holds it the old way instead: the file made with
// "<pid> <epoch seconds>" in it, free again when it is gone, unreadable or more than 30 seconds
// old. So while the launcher holds the lock the file carries that text too, and it is emptied
// before the lock is let go; and a fresh text of that form keeps the launcher waiting.
struct EditLock(crate::fsx::FileLease);

const EDIT_LOCK: &str = ".longshot-edit.lock";
const OLD_STYLE_HELD_SECS: i64 = 30;

impl EditLock {
    fn take(dir: &Path) -> Result<Self> {
        let path = dir.join(EDIT_LOCK);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(lock) = Self::try_take(&path)? {
                return Ok(lock);
            }
            ensure!(
                Instant::now() < deadline,
                "Another editor is changing this profile. Try again in a moment."
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn try_take(path: &Path) -> Result<Option<Self>> {
        use std::io::{Read, Seek, Write};
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .context("Could not lock profile.json for editing.")?;
        match file.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(e)) => {
                return Err(e).context("Could not lock profile.json for editing.");
            }
        }
        let lease = crate::fsx::FileLease(file);
        let mut held = String::new();
        // (a text that isn't UTF-8 is no old-style holder's)
        let _ = (&lease.0).read_to_string(&mut held);
        if old_style_held(&held, chrono::Utc::now().timestamp()) {
            return Ok(None);
        }
        let token = format!("{} {}", std::process::id(), chrono::Utc::now().timestamp());
        (&lease.0).rewind()?;
        lease.0.set_len(0)?;
        (&lease.0).write_all(token.as_bytes())?;
        // An old builder that read the file as free just before the text went in may have moved it
        // aside: the path must still name this file. (Windows: no other handle can read a locked
        // file, so an old builder there waits instead of moving it.)
        let lock = Self(lease);
        if !cfg!(windows) && fs::read_to_string(path).ok().as_deref() != Some(token.as_str()) {
            return Ok(None); // (dropped: its text emptied, its lock let go)
        }
        Ok(Some(lock))
    }
}

impl Drop for EditLock {
    fn drop(&mut self) {
        // (emptied before the lease lets the system lock go, so an old builder reads it as free)
        let _ = self.0.0.set_len(0);
    }
}

/// Whether `text` is a lock held the old way ("<pid> <epoch seconds>", taken at most 30 seconds
/// before `now`).
fn old_style_held(text: &str, now: i64) -> bool {
    let mut words = text.split_whitespace();
    let (Some(pid), Some(at), None) = (words.next(), words.next(), words.next()) else {
        return false;
    };
    pid.parse::<u32>().is_ok()
        && at
            .parse::<i64>()
            .is_ok_and(|at| (0..=OLD_STYLE_HELD_SECS).contains(&now.saturating_sub(at)))
}
pub fn patch_profile(dir: &Path, edit: impl FnOnce(&mut Map<String, Value>)) -> Result<()> {
    edit_profile(dir, |object| {
        edit(object);
        Ok(())
    })
}

pub(crate) fn edit_profile(
    dir: &Path,
    edit: impl FnOnce(&mut Map<String, Value>) -> Result<()>,
) -> Result<()> {
    with_edit_lock(dir, || {
        let mut value = read(dir)?;
        let object = value
            .as_object_mut()
            .context("profile.json must contain an object.")?;
        edit(object)?;
        home::write_json(&dir.join("profile.json"), &value)
    })
}

pub(crate) fn with_edit_lock<T>(dir: &Path, edit: impl FnOnce() -> Result<T>) -> Result<T> {
    disk::require_dir(dir)?;
    let _guard = EditLock::take(dir)?;
    edit()
}

pub(super) fn save_name<'a>(profile: &'a Value, slot: &str) -> Option<&'a str> {
    profile
        .get("save_names")?
        .get(slot)?
        .as_str()
        .filter(|name| !name.trim().is_empty())
}

pub(super) fn select_duplicate(dir: &Path, slot: &str, name: &str) -> Result<()> {
    edit_profile(dir, |profile| {
        let names = profile
            .entry("save_names")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("The save names in this profile cannot be read.")?;
        names.insert(slot.into(), json!(name));
        profile.insert("start_slot".into(), json!(slot));
        Ok(())
    })
}

pub(super) fn set_save_name(dir: &Path, slot: &str, name: &str) -> Result<()> {
    let name = name.trim();
    ensure!(saves::slot_name(slot), "Unknown save slot.");
    ensure!(
        name.chars().count() <= 64 && !name.chars().any(char::is_control),
        "Enter a save name of up to 64 characters."
    );
    edit_profile(dir, |profile| {
        if name.is_empty() && !profile.contains_key("save_names") {
            return Ok(());
        }
        let names = profile
            .entry("save_names")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("The save names in this profile cannot be read.")?;
        if name.is_empty() {
            names.remove(slot);
        } else {
            names.insert(slot.into(), json!(name));
        }
        Ok(())
    })
}

pub struct Profile {
    pub(crate) dir: PathBuf,
    pub id: String,
    pub file: Value,
    pub problem: Option<String>,
}

impl Profile {
    pub(crate) fn game_path(&self) -> Option<PathBuf> {
        let file = self.file["game"].as_str().filter(|s| !s.is_empty())?;
        Some(self.dir.join(file))
    }
    pub fn name(&self) -> &str {
        self.file["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.id)
    }
}

pub fn list(home: &Path) -> Result<Vec<Profile>> {
    let mut rows = Vec::new();
    for entry in fs::read_dir(home::data_dir(home)?.join("profiles"))? {
        let entry = entry?;
        let id = entry.file_name().to_string_lossy().into_owned();
        if !valid_id(&id) || !entry.file_type()?.is_dir() {
            continue;
        }
        let (value, problem) = match read(&entry.path()) {
            Ok(v) => (v, None),
            Err(e) => (json!({"name":id}), Some(e.to_string())),
        };
        rows.push(Profile {
            dir: entry.path(),
            id,
            file: value,
            problem,
        });
    }
    rows.sort_by(|a, b| (a.id != "default", &a.id).cmp(&(b.id != "default", &b.id)));
    Ok(rows)
}

pub(super) fn default_file(name: &str) -> Value {
    let (_, color) = COLORS[0];
    json!({"v":1,"name":name,"color":color})
}
/// Create the initial current-format profile. Existing profile directories belong to
/// the player, including any unreadable or newer metadata; the profile list can show them.
pub fn initialize(home: &Path) -> Result<()> {
    let root = home::data_dir(home)?.join("profiles");
    // An existing empty store is the onboarding state after the last profile was removed.
    if root.try_exists()? {
        return disk::require_dir(&root);
    }
    fs::create_dir_all(&root)?;
    disk::require_dir(&root)?;
    let default = root.join("default");
    match fs::symlink_metadata(&default) {
        Ok(_) => return disk::require_dir(&default),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let stage = Builder::new().prefix(".creating-").tempdir_in(&root)?;
    fs::create_dir(stage.path().join("saves"))?;
    home::write_json(&stage.path().join("profile.json"), &default_file("Default"))?;
    match fs::rename(stage.path(), &default) {
        Ok(()) => Ok(()),
        Err(_) if disk::is_dir(&default) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub fn new_or_rename(home: &Path, mode: &str, id: &str, name: &str) -> Result<()> {
    let name = name.trim();
    ensure!(
        !name.is_empty()
            && name.encode_utf16().count() <= 40
            && !name.chars().any(char::is_control),
        "Enter a profile name of 1–40 characters."
    );
    let rows = list(home)?;
    ensure!(
        !rows
            .iter()
            .any(|p| !(mode == "rename" && p.id == id)
                && p.name().to_lowercase() == name.to_lowercase()),
        "A profile already has that name."
    );
    if mode == "rename" {
        ensure!(valid_id(id), "Unknown profile.");
        return patch_profile(&home::data_dir(home)?.join("profiles").join(id), |o| {
            o.insert("name".into(), json!(name));
        });
    }
    ensure!(rows.len() < 16, "The launcher keeps up to 16 profiles.");
    let root = home::data_dir(home)?.join("profiles");
    let stage = Builder::new()
        .prefix(".creating-")
        .rand_bytes(12)
        .tempdir_in(&root)?;
    let mut file = default_file(name);
    if mode == "duplicate" {
        ensure!(valid_id(id), "Unknown profile.");
        let from = root.join(id);
        disk::require_dir(&from)?;
        super::running::saves_idle(&[&from])?;
        let saves = from.join("saves");
        let lock = saves::SaveLock::acquire(&saves)?;
        for target in [
            &saves,
            &saves.join("save"),
            &saves.join("save").join(saves::UID),
        ] {
            ensure!(
                !crate::fsx::linked_location(target)?,
                "A linked save directory cannot be duplicated."
            );
            lock.recover_target(target)?;
        }
        file = read(&from)?;
        disk::copy_tree_filtered(&from, stage.path(), &|path| {
            if path.parent() != Some(&from) && !path.starts_with(&saves) {
                return true;
            }
            path.file_name()
                .and_then(|name| name.to_str())
                .is_none_or(|name| {
                    !matches!(name, ".longshot-save-transfer.lock" | ".longshot-edit.lock")
                        && !name.ends_with(".longshot-old")
                        && ![".tmp", ".previous-", ".save-removal-"]
                            .iter()
                            .any(|prefix| name.starts_with(prefix))
                })
        })?;
        super::running::saves_idle(&[&from])?;
        file["name"] = json!(name);
        file["copy_of"] = json!(id);
        file.as_object_mut().unwrap().remove("last_played");
    } else if mode == "new" {
        // The builder's play::carry_saves treats an existing save directory
        // as an intentional profile choice, including when it has no slots.
        fs::create_dir_all(stage.path().join("saves/save"))?;
        if let Some(dir) = active_dir(home)?
            && let Some(game) = read(&dir)?.get("game")
        {
            file["game"] = game.clone();
        }
    } else {
        bail!("Unknown profile action.");
    }
    fs::create_dir_all(stage.path().join("saves"))?;
    home::write_json(&stage.path().join("profile.json"), &file)?;
    publish_new(&root, stage)?;
    Ok(())
}

/// A version's own profile (`source`: longshot-builder's default profile in the version folder of `tag`, filled by a
/// game started without the launcher) becomes a launcher profile named after the version, and leaves the version
/// folder. It is copied and compared before the original goes; its profile.json keeps every key, with a name added
/// when it has none or one another profile uses. Returns the name the new profile shows.
pub(crate) fn adopt_version_profile(home: &Path, source: &Path, tag: &str) -> Result<String> {
    disk::require_dir(source)?;
    super::running::saves_idle(&[source])?;
    let root = home::data_dir(home)?.join("profiles");
    if !root.try_exists()? {
        fs::create_dir_all(&root)?;
    }
    disk::require_dir(&root)?;
    disk::disjoint(source, &root)?;
    let all = list(home)?;
    // As the profile editor compares names (new_or_rename).
    let taken = |name: &str| {
        let name = name.to_lowercase();
        all.iter().any(|p| p.name().to_lowercase() == name)
    };
    ensure!(
        all.len() < 16,
        "The launcher keeps up to 16 profiles. Remove one in Profiles: this version’s own profile becomes a new one."
    );
    // In the launcher's language, at most 36 characters, so " (2)" still fits the 40 a profile name can have.
    let saves_from = crate::i18n::lookup(
        crate::i18n::language(&home::settings(home)?),
        "Saves from {0}",
    );
    let room = 36usize
        .saturating_sub(saves_from.chars().count() - 3)
        .max(8);
    let base = saves_from.replace("{0}", &tag.chars().take(room).collect::<String>());
    let name = (1..)
        .map(|n| {
            if n == 1 {
                base.clone()
            } else {
                format!("{base} ({n})")
            }
        })
        .find(|name| !taken(name))
        .context("No free profile name.")?;
    let stage = Builder::new().prefix(".creating-").tempdir_in(&root)?;
    disk::copy_tree(source, stage.path())?;
    ensure!(
        disk::same_tree(source, stage.path())?,
        "This version’s own profile changed while it was copied. Close Longshot and try again."
    );
    let dir = root.join(publish_new(&root, stage)?);
    if let Err(error) = disk::remove_after_copy(source, &dir) {
        // The original is still in the version, unchanged: drop the copy, so trying again makes one profile, not two.
        if disk::same_tree(source, &dir).unwrap_or(false) {
            let _ = fs::remove_dir_all(&dir);
        } else {
            name_adopted(&dir, &name, taken)?;
        }
        return Err(error);
    }
    name_adopted(&dir, &name, taken)
}

/// Name an adopted profile `name`: in a new profile.json, or in its own when that has no name or one `taken` by
/// another profile. A profile.json this launcher cannot read stays as it is (the profile list says why, by the
/// profile's id). Returns the name the profile shows.
fn name_adopted(dir: &Path, name: &str, taken: impl Fn(&str) -> bool) -> Result<String> {
    let file = dir.join("profile.json");
    if fs::symlink_metadata(&file).is_err() {
        home::write_json(&file, &default_file(name))?;
        return Ok(name.to_owned());
    }
    let Ok(current) = read(dir) else {
        return Ok(dir
            .file_name()
            .map(|id| id.to_string_lossy().into_owned())
            .unwrap_or_default());
    };
    if let Some(own) = current["name"]
        .as_str()
        .filter(|own| !own.is_empty() && !taken(own))
    {
        return Ok(own.to_owned());
    }
    patch_profile(dir, |profile| {
        profile.insert("name".into(), json!(name));
        if !profile.contains_key("color") {
            profile.insert("color".into(), json!(COLORS[0].1));
        }
    })?;
    Ok(name.to_owned())
}

pub(super) fn publish_new(root: &Path, stage: tempfile::TempDir) -> Result<String> {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(stage.path().as_os_str().as_encoded_bytes());
    let id = format!(
        "p-{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    );
    ensure!(!root.join(&id).exists(), "Try creating this profile again.");
    fs::rename(stage.path(), root.join(&id))?;
    Ok(id)
}

/// Remove only the reviewed profile after verifying its complete local backup.
pub(super) fn remove(home: &Path, id: &str) -> Result<(PathBuf, usize)> {
    ensure!(valid_id(id), "Unknown profile.");
    let dir = home::data_dir(home)?.join("profiles").join(id);
    super::running::saves_idle(&[&dir])?;
    let kept = saves::backup(&dir, home, &format!("profile-{id}"))?;
    super::running::saves_idle(&[&dir])?;
    disk::remove_after_copy(&dir, &kept)?;
    // (where its mods came from goes with it: a later profile of the same folder name would otherwise inherit it)
    if let Err(error) = crate::mods::forget_profile_origins(home, &dir) {
        eprintln!("could not forget the deleted profile's mod origins: {error:#}");
    }
    let remaining = list(home)?;
    let selection = match remaining.as_slice() {
        [only] => Some(only.id.as_str()),
        _ => None,
    };
    home::patch_settings(home, &json!({"currentProfile":selection}))?;
    Ok((kept, remaining.len()))
}
