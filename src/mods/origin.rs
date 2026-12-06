//! Where a mod installed from GameBanana came from: its mod there, the file and version installed, its words and its
//! picture. Kept by the launcher, never in the mod's own folder (a file there would change its content hash, and with it
//! what the player allowed it): `mod-origins.json` in the launcher home, by profile and mod id, and the picture in the
//! cache (`gamebanana/<id>.png`), so it shows offline.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub(super) const FILE: &str = "mod-origins.json";
const FORMAT: u64 = 1;
type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// A GameBanana mod as it was installed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Origin {
    /// Its id on GameBanana, and its page there.
    pub(super) gamebanana: u64,
    pub(super) url: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) author: String,
    #[serde(default)]
    pub(super) version: String,
    /// Its profile's text, as plain paragraphs.
    #[serde(default)]
    pub(super) description: String,
    /// The file installed: its name, and GameBanana's id of it.
    #[serde(default)]
    pub(super) file: String,
    #[serde(default)]
    pub(super) file_id: u64,
    /// Its first preview's address (the picture itself is kept in the cache).
    #[serde(default)]
    pub(super) preview: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    format: u64,
    /// By profile (its folder's name), then by mod id.
    #[serde(default)]
    profiles: BTreeMap<String, BTreeMap<String, Origin>>,
}

// (two jobs never write the file at once: each reads it again under this lock)
static WRITING: Mutex<()> = Mutex::new(());

fn profile_key(profile: &Path) -> Option<String> {
    profile.file_name()?.to_str().map(str::to_owned)
}

fn read_store(root: &Path) -> Result<Store> {
    let value = crate::home::read_json(&root.join(FILE))?;
    if value.as_object().is_some_and(serde_json::Map::is_empty) {
        return Ok(Store {
            format: FORMAT,
            ..Default::default()
        });
    }
    let store: Store =
        serde_json::from_value(value).context("The mods' origins cannot be read.")?;
    ensure!(
        store.format == FORMAT,
        "The mods' origins need a newer launcher."
    );
    Ok(store)
}

/// A profile's origins, by mod id (none when the file cannot be read: the mods show as from a file).
pub(super) fn read(root: &Path, profile: &Path) -> BTreeMap<String, Origin> {
    profile_key(profile)
        .and_then(|key| read_store(root).ok()?.profiles.remove(&key))
        .unwrap_or_default()
}

fn edit(
    root: &Path,
    profile: &Path,
    change: impl FnOnce(&mut BTreeMap<String, Origin>) -> bool,
) -> Result<()> {
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let key = profile_key(profile).context("This profile's folder has no name.")?;
    let mut store = read_store(root)?;
    if !change(store.profiles.entry(key).or_default()) {
        return Ok(());
    }
    store.profiles.retain(|_, mods| !mods.is_empty());
    let pictures: Vec<u64> = store
        .profiles
        .values()
        .flat_map(BTreeMap::values)
        .map(|origin| origin.gamebanana)
        .collect();
    crate::home::write_json(&root.join(FILE), &serde_json::to_value(&store)?)?;
    // (a picture no mod comes from any more leaves the cache)
    if let Ok(dir) = picture_dir(root)
        && let Ok(entries) = std::fs::read_dir(&dir)
    {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let id = name
                .to_str()
                .and_then(|n| n.strip_suffix(".png"))
                .and_then(|n| n.parse::<u64>().ok());
            if id.is_some_and(|id| !pictures.contains(&id)) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    Ok(())
}

/// The mods `ids` came from `origin` (an update keeps the newest).
pub(super) fn remember(root: &Path, profile: &Path, ids: &[String], origin: &Origin) -> Result<()> {
    edit(root, profile, |mods| {
        for id in ids {
            mods.insert(id.clone(), origin.clone());
        }
        !ids.is_empty()
    })
}

/// The mods `ids` come from nowhere the launcher knows any more (uninstalled, or replaced from a file).
pub(super) fn forget(root: &Path, profile: &Path, ids: &[String]) -> Result<()> {
    edit(root, profile, |mods| {
        let before = mods.len();
        mods.retain(|id, _| !ids.contains(id));
        mods.len() != before
    })
}

/// A profile deleted: none of its mods come from anywhere any more (and the pictures only they used leave the cache).
pub(crate) fn forget_profile(root: &Path, profile: &Path) -> Result<()> {
    if !root.join(FILE).exists() {
        return Ok(());
    }
    edit(root, profile, |mods| {
        let had = !mods.is_empty();
        mods.clear();
        had
    })
}

fn picture_dir(root: &Path) -> Result<PathBuf> {
    let settings = crate::home::settings(root)?;
    Ok(crate::home::work(root, &settings).join("gamebanana"))
}

/// A GameBanana mod's picture, kept in the cache as a PNG.
pub(super) fn save_picture(root: &Path, gamebanana: u64, pixels: &Pixels) -> Result<()> {
    use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};
    let path = picture_dir(root)?.join(format!("{gamebanana}.png"));
    crate::fsx::atomic_write(&path, None, false, |file| {
        PngEncoder::new(std::io::BufWriter::new(file)).write_image(
            pixels.as_bytes(),
            pixels.width(),
            pixels.height(),
            ExtendedColorType::Rgba8,
        )?;
        Ok(())
    })
}

/// The picture kept for a GameBanana mod, if the cache has it.
pub(super) fn picture(root: &Path, gamebanana: u64) -> Option<Pixels> {
    let path = picture_dir(root).ok()?.join(format!("{gamebanana}.png"));
    super::online::read_picture(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(gamebanana: u64, version: &str) -> Origin {
        Origin {
            gamebanana,
            url: format!("https://gamebanana.com/mods/{gamebanana}"),
            name: "L3 Sprint Toggle".into(),
            author: "Someone".into(),
            version: version.into(),
            description: "Sprint with L3.".into(),
            file: "sprint.zip".into(),
            file_id: 9,
            preview: String::new(),
        }
    }

    #[test]
    fn origins_are_remembered_by_profile_and_forgotten_with_their_mod() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let (one, two) = (
            root.join("profiles/default"),
            root.join("profiles/p-aabbccdd"),
        );
        assert!(read(root, &one).is_empty());
        let ids = ["local/l3-sprint-toggle".to_owned()];
        remember(root, &one, &ids, &origin(7, "1.0"))?;
        remember(root, &two, &ids, &origin(7, "1.0"))?;
        assert_eq!(read(root, &one)["local/l3-sprint-toggle"], origin(7, "1.0"));
        // (an update keeps the newest)
        remember(root, &one, &ids, &origin(7, "1.1"))?;
        assert_eq!(read(root, &one)[&ids[0]].version, "1.1");
        assert_eq!(read(root, &two)[&ids[0]].version, "1.0");

        let pixels = Pixels::clone_from_slice(&[255, 0, 0, 255], 1, 1);
        save_picture(root, 7, &pixels)?;
        assert_eq!(picture(root, 7).map(|p| p.width()), Some(1));
        forget(root, &one, &ids)?;
        assert!(read(root, &one).is_empty());
        // (another profile still comes from it: its picture stays)
        assert!(picture(root, 7).is_some());
        forget(root, &two, &ids)?;
        assert!(read(root, &two).is_empty() && picture(root, 7).is_none());
        let saved = crate::home::read_json(&root.join(FILE))?;
        assert_eq!(saved, serde_json::json!({"format": 1, "profiles": {}}));
        Ok(())
    }

    #[test]
    fn a_deleted_profiles_origins_and_its_own_pictures_go() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let (one, two) = (root.join("profiles/p-1"), root.join("profiles/p-2"));
        // (nothing kept yet: nothing written)
        forget_profile(root, &one)?;
        assert!(!root.join(FILE).exists());
        let ids = ["local/a".to_owned()];
        remember(root, &one, &ids, &origin(7, "1"))?;
        remember(root, &one, &["local/b".to_owned()], &origin(8, "1"))?;
        remember(root, &two, &ids, &origin(7, "1"))?;
        let pixels = Pixels::clone_from_slice(&[255, 0, 0, 255], 1, 1);
        save_picture(root, 7, &pixels)?;
        save_picture(root, 8, &pixels)?;
        forget_profile(root, &one)?;
        assert!(read(root, &one).is_empty());
        assert_eq!(read(root, &two).len(), 1);
        // (8 was only the deleted profile's; 7 is still another's)
        assert!(picture(root, 8).is_none() && picture(root, 7).is_some());
        Ok(())
    }

    #[test]
    fn an_unreadable_or_newer_file_is_never_written_over() -> Result<()> {
        let home = tempfile::tempdir()?;
        let root = home.path();
        let profile = root.join("profiles/default");
        std::fs::write(root.join(FILE), r#"{"format": 2, "profiles": {}}"#)?;
        assert!(read(root, &profile).is_empty());
        assert!(remember(root, &profile, &["a/b".into()], &origin(1, "1")).is_err());
        assert!(std::fs::read_to_string(root.join(FILE))?.contains("\"format\": 2"));
        Ok(())
    }
}
