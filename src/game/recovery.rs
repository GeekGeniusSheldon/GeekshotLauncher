//! A version's record travels with its folder, so a renamed version keeps its id and
//! stays listed. Only its ownership record, kept by path for a custom library, needs reconnecting.
use super::{library, registry, versions};
use crate::players;
use anyhow::Result;
use std::path::Path;

fn reconnect_folder(root: &Path, folder: &Path) -> Result<bool> {
    if registry::record(folder).is_none()
        || !versions::managed_folder(folder)
        || folder.ancestors().any(versions::linked)
        || registry::overlaps(folder, &registry::stable_only(root)?)
    {
        return Ok(false);
    }
    let Some(old) = library::previous_location(root, folder) else {
        return Ok(false);
    };
    let _lease = super::move_lease(root)?;
    let Some(token) = library::recorded_owner(root, &old) else {
        return Ok(false);
    };
    library::record_move(root, folder, &token)?;
    library::forget_moved_version(root, &old);
    // A Steam shortcut made before the move still names the old folder.
    if let Some(mut record) = registry::record(folder) {
        let mut history = record["previousFolders"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if !history
            .iter()
            .any(|p| p.as_str().map(Path::new) == Some(old.as_path()))
        {
            history.push(serde_json::json!(old));
        }
        record["previousFolders"] = serde_json::json!(history);
        registry::write_record(folder, &record)?;
    }
    Ok(true)
}

pub(crate) fn reconnect(root: &Path) -> Result<()> {
    for entry in registry::described(root)? {
        let folder = &entry.folder;
        if folder.parent() == Some(root.join("versions").as_path())
            && versions::managed_folder(folder)
            && !players::is_file(&folder.join(".longshot-launcher-owner"))
        {
            let _ = library::record_moved_version(root, folder);
        } else if let Err(error) = reconnect_folder(root, folder) {
            eprintln!(
                "Could not reconnect {}: {error:#}",
                crate::home::display(folder)
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    #[test]
    fn a_renamed_version_keeps_its_id_and_ownership() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let library = root.join("library");
        let settings = json!({"buildsFolder":library});
        crate::home::patch_settings(root, &settings)?;
        let old = super::super::library::new_build(root, &settings, "nightly-1")?;
        super::super::fake_version(&old)?;
        registry::write_record(
            &old,
            &json!({"format":1,"id":"instance-a","version":"nightly-1"}),
        )?;
        // The launcher finds a renamed folder by scanning the library as Settings spell it, so it records that
        // spelling, not the verbatim one `canonicalize` gives on Windows.
        let renamed = library.join("My renamed game");
        fs::rename(&old, &renamed)?;
        assert!(!super::super::owned_folder(root, &renamed));
        reconnect(root)?;
        assert!(super::super::owned_folder(root, &renamed));
        let listed = versions::listed(root)?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "instance-a");
        assert_eq!(listed[0].folder, renamed);
        let external = root.join("another drive");
        fs::rename(&renamed, &external)?;
        reconnect(root)?;
        assert!(versions::listed(root)?.is_empty());
        Ok(())
    }
}
