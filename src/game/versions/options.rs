use super::Version;
use crate::{fsx, home, players};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, ErrorKind},
    path::Path,
};

/// A game started without a profile can leave its options in the build.
pub(super) fn recover(
    home_dir: &Path,
    version: &Version,
    settings: &[std::path::PathBuf],
) -> Result<()> {
    if settings.is_empty() {
        return Ok(());
    }
    let data = home::data_dir(home_dir)?.canonicalize()?;
    ensure!(
        !data.starts_with(version.folder.canonicalize()?),
        "Choose a data folder outside the version before removing it."
    );
    if let [source] = settings
        && players::is_dir(&data.join("profiles"))
    {
        let profiles = players::list_profiles(home_dir)?;
        let mut owners = profiles.iter().filter(|profile| {
            profile.problem.is_none()
                && profile.file["version"].as_str() == Some(version.id.as_str())
        });
        if let Some(owner) = owners.next()
            && owners.next().is_none()
            && players::with_edit_lock(&owner.dir, || {
                let profile = players::read_profile(&owner.dir)?;
                Ok(profile["version"].as_str() == Some(version.id.as_str())
                    && preserve(source, &profile_file(&owner.dir, source))?)
            })?
        {
            return Ok(());
        }
    }

    // Ambiguous ownership or different settings already in the profile: keep a local copy for recovery.
    let archive = data.join("recovered-settings");
    match fs::create_dir(&archive) {
        Ok(()) => (),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => players::require_dir(&archive)?,
        Err(error) => return Err(error.into()),
    }
    for source in settings {
        let mut hash = Sha256::new();
        io::copy(&mut fs::File::open(source)?, &mut hash)?;
        let saved = archive.join(format!(
            "{}-{:x}.{}",
            version.id,
            hash.finalize(),
            if is_toml(source) { "toml" } else { "ini" }
        ));
        ensure!(
            preserve(source, &saved)?,
            "The recovery file already exists with different settings at {}.",
            home::display(&saved)
        );
    }
    Ok(())
}

fn is_toml(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "toml")
}

/// Where a profile keeps the settings a build's game kept without one: a `settings.toml` in the profile's settings
/// folder, where that game reads it; the older `key=value` lines as the profile's `settings.ini`, which every game reads
/// (one that keeps its settings in a folder copies it in once).
fn profile_file(profile: &Path, source: &Path) -> std::path::PathBuf {
    if is_toml(source) {
        profile.join("settings/settings.toml")
    } else {
        profile.join("settings.ini")
    }
}

fn preserve(source: &Path, dest: &Path) -> Result<bool> {
    let same = || Ok(players::is_file(dest) && fsx::same_file_contents(source, dest, || Ok(()))?);
    match fs::symlink_metadata(dest) {
        Ok(_) => return same(),
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    let dir = dest.parent().context("Missing settings folder")?;
    fs::create_dir_all(dir)?;
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    io::copy(&mut fs::File::open(source)?, staged.as_file_mut())?;
    staged.as_file().sync_all()?;
    match staged.persist_noclobber(dest) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == ErrorKind::AlreadyExists => same(),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_never_overwrites_existing_profile_settings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let source = temp.path().join("fallback.ini");
        let dest = temp.path().join("settings.ini");
        fs::write(&source, b"fps=30")?;
        fs::write(&dest, b"fps=60")?;
        assert!(!preserve(&source, &dest)?);
        assert_eq!(fs::read(dest)?, b"fps=60");
        // (a settings-folder game's file goes where that game reads it, its folder made)
        let toml = temp.path().join("game/settings/settings.toml");
        let profile = temp.path().join("profile");
        fs::create_dir_all(toml.parent().unwrap())?;
        fs::write(&toml, b"[lines]\na = 1\n")?;
        let dest = profile_file(&profile, &toml);
        assert_eq!(dest, profile.join("settings/settings.toml"));
        assert!(preserve(&toml, &dest)?);
        assert_eq!(fs::read(&dest)?, b"[lines]\na = 1\n");
        assert_eq!(
            profile_file(&profile, &source),
            profile.join("settings.ini")
        );
        Ok(())
    }
}
