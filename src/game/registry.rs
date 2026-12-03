//! A version is a folder in the library. Each one describes itself with `version.json`,
//! written last when its build completes: a folder holds a complete version or it is
//! not one. The list of versions is a scan of the version folders. Only what is not
//! about one version, the default choice, lives in `library.json`, which can be lost
//! and rebuilt. The stable launcher keeps its own builds.json, read here but never written.
//! Launchers before this one kept versions.json, read once by [`prepare`] and kept as a backup.
use super::versions::{INSTALLING, managed_folder, valid_name};
use crate::{home, players};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
};

/// A version folder's own description.
pub(crate) const RECORD: &str = "version.json";
/// The library's choices that belong to no one version.
pub(crate) const LIBRARY: &str = "library.json";
/// The list launchers before the version folders kept. Read once to migrate.
pub(crate) const LEGACY: &str = "versions.json";
/// Where the migration keeps that list.
pub(crate) const LEGACY_BACKUP: &str = "versions.json.backup";
pub(crate) const STABLE: &str = "builds.json";

/// Fields of a legacy row that said where it lived or how to roll it back.
/// A version folder's own record has no use for them.
const LEGACY_ONLY: &[&str] = &[
    "folder",
    "default",
    "previousFolder",
    "previousVersion",
    "bytes",
    "counted",
    "frees",
];

/// A version folder and the record it wrote when its build completed.
#[derive(Clone, Debug)]
pub(crate) struct Described {
    pub folder: PathBuf,
    pub record: Value,
}

impl Described {
    pub(crate) fn id(&self) -> &str {
        self.record["id"].as_str().unwrap_or_default()
    }

    pub(crate) fn tag(&self) -> &str {
        self.record["version"].as_str().unwrap_or_default()
    }

    /// The game folder the builder made in this version.
    pub(crate) fn build(&self) -> PathBuf {
        self.folder.join("builds").join(
            self.record["build"]
                .as_str()
                .filter(|name| valid_name(name))
                .unwrap_or("default"),
        )
    }
}

/// Read a folder's record. A missing, unreadable or foreign record means the folder
/// holds no complete version.
pub(crate) fn record(folder: &Path) -> Option<Value> {
    let path = folder.join(RECORD);
    if !players::is_file(&path) {
        return None;
    }
    let record = home::read_json(&path).ok()?;
    (record["format"] == 1
        && record["id"].as_str().is_some_and(valid_name)
        && record["version"].as_str().is_some_and(valid_name))
    .then_some(record)
}

/// Publish a folder's record. Callers write it after everything else in the folder.
pub(super) fn write_record(folder: &Path, record: &Value) -> Result<()> {
    ensure!(
        record["format"] == 1
            && record["id"].as_str().is_some_and(valid_name)
            && record["version"].as_str().is_some_and(valid_name),
        "Invalid version record."
    );
    ensure!(
        !super::versions::linked(&folder.join(RECORD)),
        "The version record is a link."
    );
    home::write_json(&folder.join(RECORD), record)
}

/// Folders that may hold a version: the launcher's own and every folder with the
/// builder in the configured library.
pub(super) fn candidates(root: &Path) -> Result<Vec<PathBuf>> {
    let mut folders = super::library::owned_candidates(root)?;
    let library = super::install_root(root, &home::settings(root)?);
    if players::is_dir(&library) {
        for entry in fs::read_dir(&library)? {
            let folder = entry?.path();
            if !folders.contains(&folder) && managed_folder(&folder) {
                folders.push(folder);
            }
        }
    }
    // Ownership records can use a different spelling of the same folder as the
    // library scan, especially verbatim and ordinary Windows paths. Keep the
    // owned path first so operations still find its ownership record.
    let mut seen = BTreeSet::new();
    folders.retain(|folder| seen.insert(folder.canonicalize().unwrap_or_else(|_| folder.clone())));
    Ok(folders)
}

/// Every complete version on disk. A copied folder carries its record with it: the
/// first folder to describe an id keeps it, and every later copy gets its own.
pub(crate) fn described(root: &Path) -> Result<Vec<Described>> {
    let mut found: Vec<_> = candidates(root)?
        .into_iter()
        .filter_map(|folder| record(&folder).map(|record| Described { folder, record }))
        .collect();
    found.sort_by(|a, b| {
        let created = |d: &Described| d.record["created"].as_str().map(str::to_owned);
        created(a)
            .cmp(&created(b))
            .then_with(|| a.folder.cmp(&b.folder))
    });
    let mut seen = BTreeSet::new();
    for entry in &mut found {
        if !seen.insert(entry.id().to_owned()) {
            let id = copy_id(entry.id(), &entry.folder);
            seen.insert(id.clone());
            entry.record["id"] = json!(id);
        }
    }
    Ok(found)
}

/// The id of a copied folder, stable for as long as the copy stays where it is.
fn copy_id(id: &str, folder: &Path) -> String {
    use sha2::{Digest, Sha256};
    let hash = format!(
        "{:x}",
        Sha256::digest(folder.as_os_str().as_encoded_bytes())
    );
    format!("{}-{}", &id[..id.len().min(100)], &hash[..16])
}

pub(crate) fn default_id(root: &Path) -> Option<String> {
    let library = home::read_json(&root.join(LIBRARY)).ok()?;
    library["default"]
        .as_str()
        .filter(|id| valid_name(id))
        .map(str::to_owned)
}

pub(super) fn set_default(root: &Path, id: Option<&str>) -> Result<()> {
    let mut library = home::read_json(&root.join(LIBRARY))?;
    if !library.is_object() {
        library = json!({});
    }
    library["format"] = json!(1);
    library["default"] = json!(id);
    home::write_json(&root.join(LIBRARY), &library)
}

/// The versions as rows of one list, each with its game folder as `folder`, for the
/// code that reads every version's game source and output the same way.
pub(crate) fn view(root: &Path) -> Result<Value> {
    let default = default_id(root);
    let rows: Vec<_> = described(root)?
        .into_iter()
        .map(|entry| {
            let mut row = entry.record.clone();
            row["folder"] = json!(entry.build());
            row["default"] = json!(default.as_deref() == Some(entry.id()));
            row
        })
        .collect();
    Ok(json!({"format":1,"builds":rows}))
}

/// Read the stable launcher's list, or a legacy list during the migration.
pub(crate) fn read(root: &Path, name: &str) -> Result<Value> {
    let path = root.join(name);
    if !path.try_exists()? {
        return Ok(json!({"format":1,"builds":[]}));
    }
    let data = home::read_json(&path)?;
    ensure!(
        data["format"] == 1 && data["builds"].is_array(),
        "Unsupported or invalid {name}."
    );
    Ok(data)
}

/// Stable still owns this file on a relocated portable drive. Project its paths
/// into the current location for protection without saving that projection.
pub(crate) fn stable_view(root: &Path) -> Result<Value> {
    let mut data = read(root, STABLE)?;
    if home::is_portable(root) {
        home::relocate(root, &mut data)?;
    }
    Ok(data)
}

/// Folders exclusively registered with stable. A folder that describes itself is this launcher's.
pub(crate) fn stable_only(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.join(STABLE).try_exists()? {
        return Ok(vec![]);
    }
    let stable = stable_view(root)?;
    let modern: Vec<_> = candidates(root)?
        .into_iter()
        .filter(|folder| record(folder).is_some())
        .collect();
    Ok(stable["builds"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["folder"].as_str())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .filter(|path| !modern.iter().any(|folder| path.starts_with(folder)))
        .collect())
}

pub(super) fn overlaps(folder: &Path, reserved: &[PathBuf]) -> bool {
    let actual = folder.canonicalize().unwrap_or_else(|_| folder.to_owned());
    reserved.iter().any(|p| {
        let path = p.canonicalize().unwrap_or_else(|_| p.clone());
        path.starts_with(&actual) || actual.starts_with(&path)
    })
}

fn in_library(path: &Path, root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root.join("versions")) else {
        return false;
    };
    let parts: Vec<_> = relative.components().collect();
    matches!(parts.as_slice(), [Component::Normal(tag), Component::Normal(builds), Component::Normal(_)]
        if *builds == "builds" && tag.to_str().is_some_and(valid_name))
}

/// A stable launcher row that a builder of this generation made.
fn modern(row: &Value, root: &Path) -> bool {
    let Some(folder) = row["folder"].as_str().map(Path::new) else {
        return false;
    };
    row["nupInPlace"] == true
        || in_library(folder, root)
        || folder.parent().and_then(Path::parent).is_some_and(|v| {
            folder.parent() == Some(v.join("builds").as_path()) && super::owned_folder(root, v)
        })
        || [
            "longshot_build.json",
            "longshot_builder.json",
            "longshot.json",
        ]
        .iter()
        .any(|name| players::is_file(&folder.join(name)))
}

/// The id launchers before the version records gave a playable folder they had not
/// recorded. Profiles and Steam shortcuts may still name it.
fn legacy_copy_id(folder: &Path) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "copy-{:x}",
        Sha256::digest(folder.as_os_str().as_encoded_bytes())
    )
}

/// A folder an earlier launcher retired after an update. It holds no version.
pub(crate) fn legacy_retired(folder: &Path) -> bool {
    const RECEIPT: &[u8] = b"Longshot Launcher retired installation, format 1\n";
    let receipt = folder.join(".longshot-retired");
    players::is_file(&receipt) && fs::read(receipt).is_ok_and(|data| data == RECEIPT)
}

/// The version folder a legacy row's game folder belongs to.
fn legacy_folder(row: &Value) -> Option<PathBuf> {
    let build = Path::new(row["folder"].as_str()?);
    let builds = build.parent()?;
    if builds.file_name()? != "builds" {
        return None;
    }
    builds.parent().map(Path::to_owned)
}

/// One legacy row as the record its folder keeps from now on. Its id stays the same.
fn legacy_record(root: &Path, row: &Value, id: &str) -> Value {
    let mut record = row.clone();
    let object = record.as_object_mut().expect("legacy rows are objects");
    for key in LEGACY_ONLY {
        object.remove(*key);
    }
    let mut history: Vec<PathBuf> = row["previousFolders"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&row["previousFolder"]))
        .filter_map(Value::as_str)
        .map(|path| root.join(path))
        .collect();
    history.sort();
    history.dedup();
    let mut tags: Vec<Value> = row["previousTags"].as_array().cloned().unwrap_or_default();
    if let Some(tag) = row["previousVersion"].as_str()
        && !tags.iter().any(|t| t == tag)
    {
        tags.push(json!(tag));
    }
    record["format"] = json!(1);
    record["id"] = json!(id);
    record["home"] = json!(root);
    if let Some(build) = Path::new(row["folder"].as_str().unwrap_or_default()).file_name() {
        record["build"] = json!(build);
    }
    if !history.is_empty() {
        record["previousFolders"] = json!(history);
    }
    if !tags.is_empty() {
        record["previousTags"] = json!(tags);
    }
    record
}

/// The list to migrate: this launcher's earlier versions.json or, before that, the
/// rows of stable's builds.json made by a builder of this generation.
fn legacy_list(root: &Path, portable: bool) -> Result<Value> {
    if root.join(LEGACY).try_exists()? {
        let mut data = read(root, LEGACY)?;
        if portable {
            home::relocate(root, &mut data)?;
        }
        return Ok(data);
    }
    if root.join(STABLE).try_exists()?
        && let Ok(mut data) = read(root, STABLE)
    {
        if portable {
            home::relocate(root, &mut data)?;
        }
        data["builds"]
            .as_array_mut()
            .expect("validated registry")
            .retain(|row| modern(row, root));
        return Ok(data);
    }
    Ok(json!({"format":1,"builds":[]}))
}

/// Give every version the legacy list knew, and every playable folder it found on disk,
/// its own record. Nothing is deleted: the list is kept as a backup and stable's
/// builds.json stays as it is. `library.json`, written last, marks the migration done.
fn migrate(root: &Path, portable: bool) -> Result<()> {
    let legacy = legacy_list(root, portable)?;
    let now = chrono::Utc::now().to_rfc3339();
    let mut ids: BTreeSet<String> = BTreeSet::new();
    let mut default = None;
    let mut done = BTreeSet::new();
    for folder in candidates(root)? {
        if let Some(record) = record(&folder) {
            ids.insert(record["id"].as_str().unwrap().to_owned());
            done.insert(folder);
        }
    }
    let mut unique = |preferred: &str| {
        let mut id = preferred.to_owned();
        let mut suffix = 2;
        while ids.contains(&id) {
            id = format!("{preferred}-{suffix}");
            suffix += 1;
        }
        ids.insert(id.clone());
        id
    };
    for row in legacy["builds"].as_array().expect("validated registry") {
        let Some(folder) = legacy_folder(row) else {
            continue;
        };
        if done.contains(&folder)
            || !managed_folder(&folder)
            || !players::is_dir(&folder.join("builds"))
            || !row["version"].as_str().is_some_and(valid_name)
        {
            continue;
        }
        let preferred = row["id"]
            .as_str()
            .filter(|id| valid_name(id))
            .or(row["version"].as_str())
            .unwrap();
        let id = unique(preferred);
        if row["default"] == true && default.is_none() {
            default = Some(id.clone());
        }
        write_record(&folder, &legacy_record(root, row, &id))?;
        done.insert(folder);
    }
    let stable = stable_only(root)?;
    for folder in candidates(root)? {
        if done.contains(&folder)
            || legacy_retired(&folder)
            || folder.join(INSTALLING).exists()
            || overlaps(&folder, &stable)
        {
            continue;
        }
        let (id, tag) = if let Some(tag) = super::versions::completed_disk_release(&folder) {
            (legacy_copy_id(&folder), tag)
        } else if super::owned_folder(root, &folder)
            && players::is_dir(&folder.join("builds/default"))
            && let Some(name) = folder.file_name().and_then(|n| n.to_str())
            && valid_name(name)
        {
            (name.to_owned(), name.to_owned())
        } else {
            continue;
        };
        let id = unique(&id);
        let record = json!({
            "format": 1,
            "id": id,
            "name": tag,
            "version": tag,
            "channel": super::channel::Channel::from_prefix(&tag).registry_name(),
            "home": root,
            "build": "default",
            "created": now,
            "updated": now,
        });
        write_record(&folder, &record)?;
        done.insert(folder);
    }
    set_default(root, default.as_deref())?;
    let list = root.join(LEGACY);
    let backup = root.join(LEGACY_BACKUP);
    if list.try_exists()? && !backup.try_exists()? {
        fs::rename(&list, &backup).context("Could not keep the earlier version list")?;
    }
    super::prune::remove_legacy_retired(root);
    Ok(())
}

/// A portable drive can come back under another path. Repair each record's game
/// source the way the list used to be repaired.
fn relocate_records(root: &Path) -> Result<()> {
    for entry in described(root)? {
        let Some(on_disk) = record(&entry.folder) else {
            continue;
        };
        if on_disk["home"].as_str().map(Path::new) == Some(root) {
            continue;
        }
        let mut row = on_disk.clone();
        row["folder"] = json!(entry.build());
        let mut list = json!({"format":1,"home":on_disk["home"],"builds":[row]});
        home::relocate(root, &mut list)?;
        let mut moved = list["builds"][0].take();
        moved.as_object_mut().unwrap().remove("folder");
        moved["home"] = json!(root);
        write_record(&entry.folder, &moved)?;
    }
    Ok(())
}

/// Called under the home lock at start-up.
pub(crate) fn prepare(root: &Path, portable: bool) -> Result<()> {
    if !root.join(LIBRARY).try_exists()? {
        migrate(root, portable)?;
    }
    if portable {
        relocate_records(root)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn playable(folder: &Path, tag: &str) -> Result<()> {
        crate::game::fake_version(folder)?;
        home::write_json(
            &folder.join("longshot_release.json"),
            &json!({"v":1,"version":tag}),
        )?;
        home::write_json(
            &folder.join("builds/default/longshot_build.json"),
            &json!({"format":1,"builder":tag}),
        )?;
        fs::write(folder.join("builds/default/longshot"), b"synthetic")?;
        Ok(())
    }

    #[test]
    fn migration_keeps_ids_and_the_list_and_writes_each_folder_its_record() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let a = root.join("versions/nightly-1-aaaaaaaa");
        let b = root.join("versions/0123456789abcdef");
        let retired = root.join("versions/nightly-0-00000000");
        // The id hashes the path as the library scan spells it, with native separators.
        let copy = root.join("versions").join("my-copy");
        for folder in [&a, &b, &retired] {
            crate::game::fake_version(folder)?;
        }
        playable(&copy, "nightly-2-bbbbbbbb")?;
        fs::write(
            retired.join(".longshot-retired"),
            b"Longshot Launcher retired installation, format 1\n",
        )?;
        let list = json!({"format":1,"builds":[
            {"id":"first","version":"nightly-1-aaaaaaaa","folder":a.join("builds/default"),"dlss":true,
             "previousFolder":"versions/nightly-0-00000000","previousVersion":"nightly-0-00000000","future":7},
            {"id":"second","version":"nightly-1-aaaaaaaa","folder":b.join("builds/default"),"default":true},
        ],"retiredFolders":["versions/nightly-0-00000000"]});
        home::write_json(&root.join(LEGACY), &list)?;
        prepare(root, false)?;
        let first = record(&a).unwrap();
        assert_eq!(first["id"], "first");
        assert_eq!(first["dlss"], true);
        assert_eq!(first["future"], 7);
        assert_eq!(first["previousTags"], json!(["nightly-0-00000000"]));
        assert_eq!(first["previousFolders"], json!([retired]));
        assert!(first.get("folder").is_none() && first.get("previousFolder").is_none());
        assert_eq!(record(&b).unwrap()["id"], "second");
        assert!(record(&retired).is_none());
        assert_eq!(record(&copy).unwrap()["id"], json!(legacy_copy_id(&copy)));
        assert_eq!(default_id(root).as_deref(), Some("second"));
        assert!(!root.join(LEGACY).exists());
        assert_eq!(home::read_json(&root.join(LEGACY_BACKUP))?, list);
        // The folder an earlier launcher retired holds no saves or settings: the migration removes it, and the
        // record keeps its path only so Steam tiles that named it can follow.
        assert!(!retired.exists());
        // A second start finds the migration done and changes nothing.
        home::write_json(&root.join(LEGACY), &json!({"format":1,"builds":[]}))?;
        prepare(root, false)?;
        assert_eq!(record(&a).unwrap(), first);
        Ok(())
    }

    #[test]
    fn ownership_record_and_library_scan_list_one_folder_once() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("launcher");
        let data = temp.path().join("data");
        let settings = json!({"dataFolder": data});
        let folder = super::super::library::new_build(&root, &settings, "v3.0.0")?;
        crate::game::fake_version(&folder)?;
        write_record(
            &folder,
            &json!({"format":1,"id":"original","version":"v3.0.0"}),
        )?;

        // On Windows the reservation uses a verbatim path while Settings and
        // the directory scan use the plain spelling. Exercise an alias on Unix too.
        let library_path = if cfg!(windows) {
            crate::fsx::plain(&data).into_owned()
        } else {
            data.join("../data")
        };
        home::patch_settings(&root, &json!({"dataFolder": library_path}))?;
        assert_ne!(
            library_path
                .join("versions")
                .join(folder.file_name().unwrap()),
            folder
        );

        let entries = described(&root)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].folder, folder);
        assert_eq!(entries[0].id(), "original");
        Ok(())
    }

    #[test]
    fn copies_of_one_version_are_all_listed_with_their_own_ids() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let a = root.join("versions/a");
        let b = root.join("versions/b");
        for folder in [&a, &b] {
            crate::game::fake_version(folder)?;
            write_record(
                folder,
                &json!({"format":1,"id":"same","version":"nightly-3-cccccccc","created":"2026-01-01T00:00:00Z"}),
            )?;
        }
        let found = described(root)?;
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].id(), "same");
        assert_ne!(found[1].id(), "same");
        assert!(found.iter().all(|d| d.tag() == "nightly-3-cccccccc"));
        assert_eq!(described(root)?[1].id(), found[1].id());
        Ok(())
    }

    #[test]
    fn a_lost_library_file_only_loses_the_default_choice() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        // Native separators: the folder is compared as JSON text with the one the library scan finds.
        let a = root.join("versions").join("a");
        crate::game::fake_version(&a)?;
        write_record(&a, &json!({"format":1,"id":"a","version":"v3.0.0"}))?;
        set_default(root, Some("a"))?;
        assert_eq!(view(root)?["builds"][0]["default"], true);
        fs::remove_file(root.join(LIBRARY))?;
        prepare(root, false)?;
        assert_eq!(record(&a).unwrap()["id"], "a");
        assert_eq!(view(root)?["builds"][0]["default"], false);
        assert_eq!(
            view(root)?["builds"][0]["folder"],
            json!(a.join("builds").join("default"))
        );
        Ok(())
    }

    #[test]
    fn stable_rows_import_once_and_builds_json_is_kept_byte_for_byte() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("launcher");
        let version = root.join("versions/nightly-22-abcdef01");
        crate::game::fake_version(&version)?;
        let old = json!({"id":"stable-id","folder":temp.path().join("stable"),"default":true,"version":"v3.0.0"});
        let builder = json!({"id":"rust-preview","folder":version.join("builds/default"),"version":"nightly-22-abcdef01","default":true});
        home::write_json(
            &root.join(STABLE),
            &json!({"format":1,"builds":[old,builder]}),
        )?;
        let raw = fs::read(root.join(STABLE))?;
        prepare(&root, false)?;
        assert_eq!(record(&version).unwrap()["id"], "rust-preview");
        assert_eq!(default_id(&root).as_deref(), Some("rust-preview"));
        assert_eq!(fs::read(root.join(STABLE))?, raw);
        assert_eq!(stable_only(&root)?, vec![temp.path().join("stable")]);
        Ok(())
    }

    #[test]
    fn an_unreadable_list_is_kept_and_migration_tried_again() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join(LEGACY), br#"{"format":99,"builds":[]}"#)?;
        assert!(prepare(root, false).is_err());
        assert!(!root.join(LIBRARY).exists());
        assert_eq!(
            fs::read(root.join(LEGACY))?,
            br#"{"format":99,"builds":[]}"#
        );
        Ok(())
    }

    #[test]
    fn moved_portable_drive_repairs_each_records_game_source() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let old = temp.path().join("before/LongshotLauncher");
        let root = temp.path().join("after/LongshotLauncher");
        let version = root.join("versions/nightly-30-0123abcd");
        crate::game::fake_version(&version)?;
        let source = temp.path().join("after").join("my-game.nup");
        fs::write(&source, b"local fixture")?;
        write_record(
            &version,
            &json!({"format":1,"id":"keep-id","version":"nightly-30-0123abcd","home":old,
                    "nup":temp.path().join("before/my-game.nup")}),
        )?;
        set_default(&root, Some("keep-id"))?;
        prepare(&root, true)?;
        let moved = record(&version).unwrap();
        assert_eq!(moved["nup"], json!(source));
        assert_eq!(moved["home"], json!(root));
        assert_eq!(moved["id"], "keep-id");
        Ok(())
    }

    #[test]
    fn stable_folder_cannot_be_adopted_rebuilt_or_pruned() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let version = root.join("versions/v3.1.0");
        crate::game::fake_version(&version)?;
        let stable = json!({"format":1,"builds":[{"folder":version,"default":true}]});
        home::write_json(&root.join(STABLE), &stable)?;
        prepare(root, false)?;
        assert!(record(&version).is_none());
        assert!(super::super::versions::listed(root)?.is_empty());
        assert!(super::super::library::destination(root, &json!({}), "v3.1.0").is_err());
        assert!(crate::storage::protected_paths(root)?.contains(&version));
        assert_eq!(read(root, STABLE)?, stable);
        Ok(())
    }
}
