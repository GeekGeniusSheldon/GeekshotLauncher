//! Reclaim redundant builder downloads and unused tools with profile and fetch protection.
use super::{
    process::{Context as BuildContext, executable},
    releases::{RELEASE_RECORD, download_folder},
    versions,
};
use crate::UiMutexExt as _;
use crate::{home, players};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

static FETCHED: LazyLock<Mutex<BTreeSet<PathBuf>>> = LazyLock::new(Mutex::default);
fn activity_file(home: &Path) -> Result<fs::File> {
    fs::create_dir_all(home)?;
    let path = home.join(".version-library.lock");
    ensure!(
        !versions::linked(&path),
        "The version library lock is a link."
    );
    Ok(fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}
pub(crate) fn move_lease(home: &Path) -> Result<home::FileLease> {
    home::FileLease::try_acquire(activity_file(home)?, crate::fsx::LockMode::Exclusive)
        .context("A builder download or cleanup is using these folders. Wait for it to finish.")
}
pub(super) fn fetch_lease(home: &Path, cancel: &super::process::Cancel) -> Result<home::FileLease> {
    let file = activity_file(home)?;
    loop {
        cancel.check()?;
        match file.try_lock_shared() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    Ok(home::FileLease(file))
}
pub(super) fn remember(folder: &Path) {
    FETCHED.guard().insert(folder.to_owned());
}

pub(super) fn after_install(
    ctx: &BuildContext,
    version: &versions::Version,
    updating: bool,
) -> Result<()> {
    let home = &ctx.home;
    let Ok(_exclusive) = move_lease(home) else {
        return Ok(());
    };
    players::ensure_idle()?;
    if updating {
        prune(home)?;
    }
    if home::work(home, &home::settings(home)?).join("longshot-builder") == ctx.cache {
        prune_installed_download(ctx, version)?;
    }
    Ok(())
}

/// Only the version whose builder just ran establishes that the installed copy works.
fn prune_installed_download(ctx: &BuildContext, version: &versions::Version) -> Result<()> {
    let Ok(installed) = home::read_json(&version.folder.join(RELEASE_RECORD)) else {
        return Ok(());
    };
    let download = download_folder(ctx, &version.tag)?;
    if installed["version"] != version.tag
        || super::owned_folder(&ctx.home, &download)
        || installed["full"]["sha256"].as_str().is_none()
        || !players::is_file(&version.folder.join(executable()))
        || !players::is_dir(&download)
        || !players::is_file(&download.join(RELEASE_RECORD))
        || !home::read_json(&download.join(RELEASE_RECORD)).is_ok_and(|record| record == installed)
        || crate::storage::overlaps_private(
            &download,
            &crate::storage::protected_paths(&ctx.home)?,
        )?
        || !only_tools(&download)?
    {
        return Ok(());
    }
    remove_tools(&ctx.home, &download)
}

/// Whole-directory pruning is only safe for a tools-only installation. Storage can
/// review individual generated files in an older build without touching player files.
fn only_tools(folder: &Path) -> Result<bool> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if !players::is_file(&path) || !super::library::tool_file(&entry.file_name()) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn prune(home: &Path) -> Result<()> {
    let profiles = players::list_profiles(home)?;
    if profiles.iter().any(|p| p.problem.is_some()) {
        return Ok(());
    }
    let folders = super::managed_folders(home)?;
    let fetched = FETCHED.guard().clone();
    let records = super::registry::view(home)?;
    let rows = records["builds"].as_array().expect("validated registry");
    let keep_ids: BTreeSet<&str> = profiles
        .iter()
        .filter_map(|p| p.file["version"].as_str())
        .collect();
    let mut keep = BTreeSet::<PathBuf>::new();
    for row in rows {
        for key in ["folder", "nup", "romfs", "exefs"] {
            if let Some(path) = row[key].as_str() {
                keep.insert(home.join(path));
            }
        }
    }
    let private = crate::storage::protected_paths(home)?;
    for folder in folders {
        // Only a tools-only folder is reclaimed: a version folder keeps its record and game.
        if folder
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| keep_ids.contains(name))
            || fetched.contains(&folder)
            || keep.iter().any(|path| path.starts_with(&folder))
            || super::library::removable(home, &folder).is_err()
            || folder.extension().is_some_and(|s| s == "part")
            || crate::storage::overlaps_private(&folder, &private)?
            || !only_tools(&folder)?
        {
            continue;
        }
        remove_tools(home, &folder)?;
    }
    Ok(())
}

/// Stage the verified directory before removing it. A folder that changed meanwhile is put back.
fn remove_tools(home: &Path, folder: &Path) -> Result<()> {
    let Some(base) = folder.parent() else {
        return Ok(());
    };
    let Ok(mut guards) = versions::safe_tree(folder) else {
        return Ok(());
    };
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(super::library::FETCH_LOCK))?;
    let Ok(lock) = home::FileLease::try_acquire(lock, crate::fsx::LockMode::Exclusive) else {
        return Ok(());
    };
    let quarantine = tempfile::Builder::new()
        .prefix(".obsolete-")
        .tempdir_in(base)?;
    let staged = quarantine.path().join("version");
    guards.push(lock);
    let Ok(guards) = versions::stage_for_removal(folder, &staged, guards) else {
        return Ok(());
    };
    if !only_tools(&staged)? {
        if fs::rename(&staged, folder).is_err() {
            let kept = quarantine.keep();
            anyhow::bail!(
                "The old installation was preserved in {}: it changed during cleanup.",
                home::display(&kept)
            );
        }
        return Ok(());
    }
    drop(guards);
    quarantine.close()?;
    super::library::forget_moved_version(home, folder);
    Ok(())
}

/// Folders an earlier launcher kept after updating a version by moving it: those with its
/// retirement receipt and those its version list named as retired. None is a version now.
fn legacy_retired_folders(home: &Path) -> Vec<PathBuf> {
    let mut listed = BTreeSet::new();
    for name in [super::registry::LEGACY, super::registry::LEGACY_BACKUP] {
        if let Ok(list) = home::read_json(&home.join(name)) {
            for path in list["retiredFolders"].as_array().into_iter().flatten() {
                if let Some(path) = path.as_str() {
                    listed.insert(home.join(path));
                }
            }
        }
    }
    super::managed_folders(home)
        .unwrap_or_default()
        .into_iter()
        .filter(|folder| super::registry::legacy_retired(folder) || listed.contains(folder))
        .collect()
}

/// Remove the retired and staging folders earlier launchers left. Only a folder the
/// launcher owns, that no version describes, no profile names or holds files in, and
/// nothing uses, is removed; one holding saves or settings is kept. Never fails: each
/// folder that cannot go is logged and kept.
pub(in crate::game) fn remove_legacy_retired(home: &Path) {
    let profiles = players::list_profiles(home).unwrap_or_default();
    let private = crate::storage::protected_paths(home).unwrap_or_default();
    for folder in legacy_retired_folders(home) {
        let result = (|| -> Result<bool> {
            let name = folder
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if super::registry::record(&folder).is_some()
                || !super::owned_folder(home, &folder)
                || profiles.iter().any(|p| {
                    p.file["version"].as_str() == Some(name)
                        || p.game_path().is_some_and(|game| game.starts_with(&folder))
                })
                || crate::storage::overlaps_private(&folder, &private)?
            {
                return Ok(false);
            }
            players::ensure_paths_idle(&[&folder])?;
            let guards = versions::safe_tree(&folder)?;
            let base = folder.parent().context("Version has no library")?;
            let quarantine = tempfile::Builder::new()
                .prefix(".retired-")
                .tempdir_in(base)?;
            let guards =
                versions::stage_for_removal(&folder, &quarantine.path().join("version"), guards)?;
            drop(guards);
            quarantine.close()?;
            super::library::forget_moved_version(home, &folder);
            Ok(true)
        })();
        match result {
            Ok(true) => eprintln!("Removed retired version folder {}", home::display(&folder)),
            Ok(false) => (),
            Err(error) => eprintln!(
                "Kept retired version folder {}: {error:#}",
                home::display(&folder)
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reclaims_only_unused_tools_and_keeps_versions_profiles_fetches_and_player_files()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let root = home.join("versions");
        let tags = ["v3.0.1", "v3.0.2", "v3.0.3", "v3.0.4", "v3.0.5", "v3.0.6"];
        for tag in tags {
            let dir = root.join(tag);
            fs::create_dir_all(&dir)?;
            fs::write(dir.join(super::super::process::executable()), [])?;
        }
        let profile = home.join("profiles/default");
        fs::create_dir_all(&profile)?;
        home::write_json(
            &profile.join("profile.json"),
            &serde_json::json!({"format":1,"name":"Test","version":tags[0]}),
        )?;
        let described = root.join(tags[1]);
        fs::create_dir_all(described.join("builds/default"))?;
        super::super::registry::write_record(
            &described,
            &serde_json::json!({"format":1,"id":"kept","version":tags[1]}),
        )?;
        remember(&root.join(tags[2]));
        fs::create_dir_all(root.join(tags[3]).join("builds/incoming.part"))?;
        fs::create_dir_all(root.join(tags[4]).join("saves"))?;
        let untouched = root.join(tags[5]);
        let broken = home.join("profiles/p-12345678");
        fs::create_dir_all(&broken)?;
        fs::write(broken.join("profile.json"), "{")?;
        prune(home)?;
        assert!(untouched.exists());
        fs::remove_dir_all(broken)?;
        prune(home)?;
        assert!(!untouched.exists());
        for keep in &tags[..5] {
            assert!(root.join(keep).is_dir(), "{keep}");
        }
        Ok(())
    }

    #[test]
    fn a_folder_an_earlier_launcher_retired_keeps_its_build() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        // A launcher home has its profiles: prune keeps every version a profile names.
        players::initialize(home)?;
        let old = home.join("versions/old");
        super::super::fake_version(&old)?;
        fs::write(old.join("builds/default/game.bin"), b"built locally")?;
        fs::write(
            old.join(".longshot-retired"),
            b"Longshot Launcher retired installation, format 1\n",
        )?;
        prune(home)?;
        assert_eq!(
            fs::read(old.join("builds/default/game.bin"))?,
            b"built locally"
        );
        Ok(())
    }
}
