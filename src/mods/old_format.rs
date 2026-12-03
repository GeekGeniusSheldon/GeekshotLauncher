//! Mods this launcher labelled with a `mod.json`, the manifest before Longshot's mod API (nightly 1007), which reads
//! `mod.toml` alone. Without one the builder lists such a folder by its name and the profile's entry as missing: the mod
//! twice, its ExeFS patches left out. Give each a `mod.toml` beside its `mod.json` (older versions still read that one).
//! Nothing is deleted, and no code is accepted: the builder asks for that as for any mod.
use crate::{fsx, home, players};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

const PARTS: [&str; 3] = ["romfs", "exefs", "cheats"];

/// Every profile's, at the start. A profile that cannot be repaired now is left as it is.
pub(crate) fn upgrade_all(home: &Path) -> Result<()> {
    for profile in players::list_profiles(home)? {
        if let Err(error) = upgrade(&profile.dir) {
            eprintln!(
                "Could not update the old mods of profile {}: {error:#}",
                profile.id
            );
        }
    }
    Ok(())
}

/// A folder's own `mod.json`, as this launcher wrote it, with the parts a `mod.toml` takes.
struct Old {
    id: String,
    folder: String,
    toml: Option<String>,
    romfs: bool,
    /// Its part folders in another spelling (an in-place import took any case): the builder and the game read lower case.
    renames: Vec<(String, &'static str)>,
}

fn old(profile: &Path, pin: &Value) -> Option<Old> {
    let (id, path) = (pin["id"].as_str()?, pin["path"].as_str()?);
    let slug = id.strip_prefix("local/")?;
    let folder = path.strip_prefix("mods/")?;
    let dir = profile.join("mods").join(folder);
    let label = dir.join("mod.json");
    if folder.contains(['/', '\\'])
        || folder.starts_with('.')
        || super::stable::slug(slug) != slug
        || !players::is_dir(&dir)
        || !players::is_file(&label)
        || dir.join("mod.toml").try_exists().unwrap_or(true)
    {
        return None;
    }
    // Only a label this launcher wrote. Anyone else's mod needs its author's mod.toml.
    let manifest = home::read_json(&label).ok()?;
    let ours = manifest
        .as_object()?
        .keys()
        .all(|key| matches!(key.as_str(), "id" | "name" | "version" | "permissions"))
        && manifest["id"] == id
        && manifest["version"] == "1.0.0"
        && (manifest["permissions"].is_null() || manifest["permissions"] == json!(["exefs"]));
    if !ours {
        return None;
    }
    // A mod.toml makes more of a folder live than romfs and exefs: leave one that holds more.
    let mut parts = [false; 3];
    let mut renames = Vec::new();
    for entry in fs::read_dir(&dir).ok()? {
        let entry = entry.ok()?;
        let spelled = entry.file_name().to_str()?.to_owned();
        let name = spelled.to_ascii_lowercase();
        if fsx::is_link(&fs::symlink_metadata(entry.path()).ok()?) || name == "sites.toml" {
            return None;
        }
        if entry.path().is_dir() {
            let part = PARTS.iter().position(|p| *p == name)?;
            // (the same part in two spellings: which one is the mod's cannot be told)
            if std::mem::replace(&mut parts[part], true) {
                return None;
            }
            if spelled != PARTS[part] {
                renames.push((spelled, PARTS[part]));
            }
        }
    }
    let [romfs, exefs, cheats] = parts;
    // A manifest mod runs no cheats: one whose cheats the game runs today stays a mod by its folder's name. Code needs
    // the manifest.
    let toml = if exefs || romfs && !cheats {
        let mut name = String::new();
        for ch in manifest["name"].as_str().unwrap_or(slug).chars() {
            if !ch.is_control() && name.len() + ch.len_utf8() <= 128 {
                name.push(ch);
            }
        }
        if name.trim().is_empty() {
            name = slug.into();
        }
        // (a JSON string without control characters is a TOML one)
        let name = serde_json::to_string(&name).ok()?;
        let permissions = if exefs {
            "permissions = [\"exefs\"]\n"
        } else {
            ""
        };
        Some(format!(
            "id = \"{id}\"\nname = {name}\nversion = \"1.0.0\"\n{permissions}"
        ))
    } else if cheats && (slug != folder || !renames.is_empty()) {
        None
    } else {
        return None;
    };
    Some(Old {
        id: id.into(),
        folder: folder.into(),
        toml,
        romfs,
        renames,
    })
}

fn found(profile: &Path, doc: &Value) -> Vec<Old> {
    let pins = doc["mods"].as_array().into_iter().flatten();
    pins.filter_map(|pin| old(profile, pin)).collect()
}

/// Whether another folder in `dir` has the id in a `mod.toml` already: two would claim it, and neither would load. Walked
/// as deep as the game looks. A file that cannot be read counts, and so does one that is no TOML and names the id.
fn claimed(dir: &Path, id: &str, depth: u8) -> Result<bool> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if !players::is_dir(&path) {
            continue;
        }
        let file = path.join("mod.toml");
        if file.try_exists().unwrap_or(true) {
            let Ok(text) = fs::read_to_string(&file) else {
                return Ok(true);
            };
            let text = text.trim_start_matches('\u{feff}');
            let claims = match text.parse::<toml::Table>() {
                Ok(manifest) => manifest.get("id").and_then(toml::Value::as_str) == Some(id),
                Err(_) => text.contains(id),
            };
            if claims {
                return Ok(true);
            }
        } else if depth < 4 && claimed(&path, id, depth + 1)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The entries of a folder's mod as they are to be: one of them, off if either was switched off.
fn merge(pins: &mut Vec<Value>, old: &Old) {
    let path = format!("mods/{}", old.folder);
    let by_name = format!("local/{}", old.folder);
    let off = |pins: &[Value], id: &str| pins.iter().any(|p| p["id"] == id && p["on"] == false);
    let (keep, drop) = if old.toml.is_some() {
        (old.id.as_str(), by_name.as_str())
    } else {
        (by_name.as_str(), old.id.as_str())
    };
    // (listed by its folder's name already: only its parts are renamed)
    if keep == drop {
        return;
    }
    // (cheats alone were always listed off before, and the game runs them today: that is no choice of the player's)
    let listed_off = old.toml.is_some() || old.romfs;
    let doubled = |p: &Value| p["id"] == drop && p["path"] == path;
    if keep != drop && pins.iter().any(|p| p["id"] == keep) {
        let off = pins.iter().any(doubled) && off(pins, drop) && listed_off;
        pins.retain(|p| !doubled(p));
        if off && let Some(pin) = pins.iter_mut().find(|p| p["id"] == keep) {
            pin["on"] = json!(false);
        }
    } else if let Some(pin) = pins.iter_mut().find(|p| doubled(p)) {
        pin["id"] = json!(keep);
        if !listed_off {
            pin["on"] = json!(true);
        }
    }
}

/// The folder's parts in the spelling the builder and the game read.
fn rename_parts(dir: &Path, old: &Old) -> Result<()> {
    for (from, to) in &old.renames {
        fs::rename(dir.join(from), dir.join(to))
            .with_context(|| format!("Could not rename {from}."))?;
    }
    Ok(())
}

fn publish(dir: &Path, _: &Old, text: &str) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join("mod.toml"))?;
    Ok(())
}

pub(super) fn upgrade(profile: &Path) -> Result<()> {
    upgrade_with(profile, publish)
}

fn upgrade_with(
    profile: &Path,
    mut publish: impl FnMut(&Path, &Old, &str) -> Result<()>,
) -> Result<()> {
    if found(profile, &players::read_profile(profile)?).is_empty() {
        return Ok(());
    }
    // (the game may have the folders open, and reads the profile at its start)
    players::ensure_paths_idle(&[profile])?;
    players::with_edit_lock(profile, || {
        let mut doc = players::read_profile(profile)?;
        let before = doc.clone();
        let mut todo = Vec::new();
        let mut result = Ok(());
        for old in found(profile, &doc) {
            if claimed(&profile.join("mods"), &old.id, 1)? {
                continue;
            }
            // (before its entry changes: a folder not renamed now is found again at the next start)
            if let Err(error) = rename_parts(&profile.join("mods").join(&old.folder), &old) {
                result = result.and(Err(error));
                continue;
            }
            let pins = doc["mods"]
                .as_array_mut()
                .context("Invalid profile mod list.")?;
            merge(pins, &old);
            todo.push(old);
        }
        // The list first: a folder is found again at the next start until it has its mod.toml, so whatever fails from
        // here on is done then, with the player's choices kept.
        if doc != before {
            home::write_json(&profile.join("profile.json"), &doc)?;
        }
        for old in &todo {
            if let Some(text) = &old.toml {
                let done = publish(&profile.join("mods").join(&old.folder), old, text);
                result = result.and(done);
            }
        }
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A profile with folders labelled as the launcher did before nightly 1007.
    fn profile(root: &Path, mods: Value) -> Result<PathBuf> {
        let profile = root.join("profiles/default");
        fs::create_dir_all(profile.join("mods"))?;
        home::write_json(
            &profile.join("profile.json"),
            &json!({"v":1,"name":"Ana","mods":mods,"game":"game.nup"}),
        )?;
        Ok(profile)
    }

    fn labelled(profile: &Path, folder: &str, id: &str, parts: &[&str]) -> Result<PathBuf> {
        let dir = profile.join("mods").join(folder);
        for part in parts {
            fs::create_dir_all(dir.join(part))?;
            fs::write(dir.join(part).join("demo.bin"), b"demo")?;
        }
        let mut manifest = json!({"id":id,"name":folder,"version":"1.0.0"});
        if parts.contains(&"exefs") {
            manifest["permissions"] = json!(["exefs"]);
        }
        home::write_json(&dir.join("mod.json"), &manifest)?;
        Ok(dir)
    }

    fn mods(profile: &Path) -> Result<Value> {
        Ok(home::read_json(&profile.join("profile.json"))?["mods"].clone())
    }

    #[test]
    fn a_labelled_folder_gets_a_mod_toml_of_its_entry_once() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pins = json!([
            {"id":"local/n64spinrestore","path":"mods/N64SpinRestore","on":true,"x":1},
            {"id":"local/jump","path":"mods/local~jump","on":false},
            {"id":"demo/store","version":"1.0.0","hash":"kept","on":true}]);
        let profile = profile(temp.path(), pins.clone())?;
        let spin = labelled(
            &profile,
            "N64SpinRestore",
            "local/n64spinrestore",
            &["romfs", "exefs", "cheats"],
        )?;
        let jump = labelled(&profile, "local~jump", "local/jump", &["romfs"])?;
        fs::write(jump.join("readme.txt"), b"notes")?;
        upgrade(&profile)?;
        assert_eq!(
            fs::read_to_string(spin.join("mod.toml"))?,
            "id = \"local/n64spinrestore\"\nname = \"N64SpinRestore\"\nversion = \"1.0.0\"\npermissions = [\"exefs\"]\n"
        );
        assert_eq!(
            fs::read_to_string(jump.join("mod.toml"))?,
            "id = \"local/jump\"\nname = \"local~jump\"\nversion = \"1.0.0\"\n"
        );
        // Every file is kept, the list stays, and no code is accepted.
        for file in [
            "romfs/demo.bin",
            "exefs/demo.bin",
            "cheats/demo.bin",
            "mod.json",
        ] {
            assert!(spin.join(file).is_file(), "{file}");
        }
        assert_eq!(mods(&profile)?, pins);
        assert!(!profile.join("trust.json").exists());
        let edited = "id = \"local/jump\"\nname = \"Mine\"\nversion = \"2.0.0\"\n";
        fs::write(jump.join("mod.toml"), edited)?;
        upgrade(&profile)?;
        assert_eq!(fs::read_to_string(jump.join("mod.toml"))?, edited);
        Ok(())
    }

    #[test]
    fn every_start_upgrades_each_profile_it_can() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        players::initialize(root)?;
        let broken = root.join("profiles/p-00000000");
        fs::create_dir_all(broken.join("mods"))?;
        fs::write(broken.join("profile.json"), b"not a profile")?;
        let profile = root.join("profiles/default");
        players::patch_profile(&profile, |p| {
            p.insert(
                "mods".into(),
                json!([{"id":"local/grass","path":"mods/Grass","on":true}]),
            );
        })?;
        let dir = labelled(&profile, "Grass", "local/grass", &["romfs"])?;
        players::migrate(root)?;
        assert!(dir.join("mod.toml").is_file());
        assert_eq!(fs::read(broken.join("profile.json"))?, b"not a profile");
        Ok(())
    }

    #[test]
    fn a_folder_listed_twice_keeps_one_entry_and_stays_off() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = profile(
            temp.path(),
            json!([
            {"id":"local/grass","path":"mods/Grass","on":true},
            {"id":"local/Grass","path":"mods/Grass","on":false}]),
        )?;
        labelled(&profile, "Grass", "local/grass", &["romfs"])?;
        upgrade(&profile)?;
        assert_eq!(
            mods(&profile)?,
            json!([{"id":"local/grass","path":"mods/Grass","on":false}])
        );
        Ok(())
    }

    #[test]
    fn cheats_keep_running_by_the_folders_name() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = profile(
            temp.path(),
            json!([
            {"id":"local/moon","path":"mods/local~moon","on":false},
            {"id":"local/both","path":"mods/local~both","on":false},
            {"id":"local/twice","path":"mods/Twice","on":false},
            {"id":"local/Twice","path":"mods/Twice","on":true},
            {"id":"local/named","path":"mods/named","on":false}]),
        )?;
        let moon = labelled(&profile, "local~moon", "local/moon", &["cheats"])?;
        let both = labelled(&profile, "local~both", "local/both", &["romfs", "cheats"])?;
        let twice = labelled(&profile, "Twice", "local/twice", &["romfs", "cheats"])?;
        let named = labelled(&profile, "named", "local/named", &["cheats"])?;
        let after = json!([
            {"id":"local/local~moon","path":"mods/local~moon","on":true},
            {"id":"local/local~both","path":"mods/local~both","on":false},
            {"id":"local/Twice","path":"mods/Twice","on":false},
            {"id":"local/named","path":"mods/named","on":false}]);
        for _ in 0..2 {
            upgrade(&profile)?;
            assert_eq!(mods(&profile)?, after);
        }
        for dir in [moon, both, twice, named] {
            assert!(!dir.join("mod.toml").exists(), "{}", dir.display());
        }
        Ok(())
    }

    #[test]
    fn what_this_launcher_did_not_label_is_left_alone() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pins: Vec<Value> = ["other", "hooks", "more", "moved", "unlabelled", "taken"]
            .iter()
            .map(|n| json!({"id":format!("local/{n}"),"path":format!("mods/{n}"),"on":true}))
            .collect();
        let profile = profile(temp.path(), json!(pins))?;
        let other = labelled(&profile, "other", "local/other", &["romfs"])?;
        home::write_json(
            &other.join("mod.json"),
            &json!({"id":"local/other","name":"O","version":"1.0.0","runtime":"js"}),
        )?;
        let hooks = labelled(&profile, "hooks", "local/hooks", &["romfs"])?;
        fs::write(hooks.join("sites.toml"), b"")?;
        let more = labelled(&profile, "more", "local/more", &["romfs", "src"])?;
        let moved = labelled(&profile, "moved", "local/elsewhere", &["romfs"])?;
        let unlabelled = labelled(&profile, "unlabelled", "local/unlabelled", &["romfs"])?;
        fs::remove_file(unlabelled.join("mod.json"))?;
        // (a mod of the id is there in the new format: two would stop each other)
        let taken = labelled(&profile, "taken", "local/taken", &["romfs"])?;
        fs::create_dir_all(profile.join("mods/again"))?;
        fs::write(
            profile.join("mods/again/mod.toml"),
            "id = \"local/taken\"\n",
        )?;
        // (a folder the profile does not list: a mod.toml would switch it off)
        let free = labelled(&profile, "free", "local/free", &["romfs"])?;
        upgrade(&profile)?;
        for dir in [other, hooks, more, moved, unlabelled, taken, free] {
            assert!(!dir.join("mod.toml").exists(), "{}", dir.display());
        }
        assert_eq!(mods(&profile)?, json!(pins));
        Ok(())
    }

    #[test]
    fn a_failed_write_is_done_at_the_next_start_with_the_choices_kept() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = profile(
            temp.path(),
            json!([
            {"id":"local/grass","path":"mods/Grass","on":true},
            {"id":"local/Grass","path":"mods/Grass","on":false},
            {"id":"local/trees","path":"mods/Trees","on":true}]),
        )?;
        let grass = labelled(&profile, "Grass", "local/grass", &["romfs"])?;
        let trees = labelled(&profile, "Trees", "local/trees", &["romfs"])?;
        let after = json!([
            {"id":"local/grass","path":"mods/Grass","on":false},
            {"id":"local/trees","path":"mods/Trees","on":true}]);
        let failed = upgrade_with(&profile, |dir, old, text| {
            anyhow::ensure!(old.folder != "Grass", "no space");
            publish(dir, old, text)
        });
        assert!(failed.is_err());
        assert_eq!(mods(&profile)?, after);
        assert!(!grass.join("mod.toml").exists() && trees.join("mod.toml").is_file());
        upgrade(&profile)?;
        assert!(grass.join("mod.toml").is_file() && trees.join("mod.toml").is_file());
        assert_eq!(mods(&profile)?, after);
        Ok(())
    }

    #[test]
    fn parts_in_any_case_are_named_as_the_builder_reads_them() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = profile(
            temp.path(),
            json!([
            {"id":"local/grass","path":"mods/Grass","on":true},
            {"id":"local/moon","path":"mods/Moon","on":true},
            {"id":"local/caps","path":"mods/caps","on":false},
            {"id":"local/only","path":"mods/only","on":false}]),
        )?;
        // (with cheats and no code, the folder stays a mod by its name: its parts are renamed all the same)
        for (folder, parts, after) in [
            (
                "Grass",
                ["RomFS", "ExeFS"],
                &["exefs", "mod.json", "mod.toml", "romfs"][..],
            ),
            (
                "Moon",
                ["ROMFS", "Cheats"],
                &["cheats", "mod.json", "romfs"],
            ),
            (
                "caps",
                ["RomFS", "Cheats"],
                &["cheats", "mod.json", "romfs"],
            ),
        ] {
            let id = format!("local/{}", folder.to_ascii_lowercase());
            let dir = labelled(&profile, folder, &id, &parts)?;
            upgrade(&profile)?;
            let mut names = fs::read_dir(&dir)?
                .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
                .collect::<Result<Vec<_>>>()?;
            names.sort();
            assert_eq!(names, after);
            assert_eq!(fs::read(dir.join("romfs/demo.bin"))?, b"demo");
        }
        let text = fs::read_to_string(profile.join("mods/Grass/mod.toml"))?;
        assert!(text.contains("permissions = [\"exefs\"]"), "{text}");
        assert_eq!(mods(&profile)?[1]["id"], "local/Moon");
        assert_eq!(
            mods(&profile)?[2],
            json!({"id":"local/caps","path":"mods/caps","on":false})
        );
        let only = labelled(&profile, "only", "local/only", &["Cheats"])?;
        upgrade(&profile)?;
        assert_eq!(
            mods(&profile)?[3],
            json!({"id":"local/only","path":"mods/only","on":false})
        );
        assert!(!only.join("mod.toml").exists());
        Ok(())
    }

    #[test]
    fn an_id_another_mod_toml_has_is_not_claimed_again() -> Result<()> {
        for (folder, text, taken) in [
            ("again", "id = 'local/grass'\n", true),
            ("owner/again", "name = \"A\"\nid=\"local/grass\"\n", true),
            (
                "again",
                "id = \"local/other\"\nname = \"local/grass\"\n",
                false,
            ),
            ("again", "id = local/grass\n", true),
            ("again", "id = local/other\n", false),
        ] {
            let temp = tempfile::tempdir()?;
            let profile = profile(
                temp.path(),
                json!([{"id":"local/grass","path":"mods/Grass","on":true}]),
            )?;
            let dir = labelled(&profile, "Grass", "local/grass", &["romfs"])?;
            let other = profile.join("mods").join(folder);
            fs::create_dir_all(&other)?;
            fs::write(other.join("mod.toml"), text)?;
            upgrade(&profile)?;
            assert_eq!(dir.join("mod.toml").exists(), !taken, "{folder}: {text}");
        }
        Ok(())
    }

    #[test]
    fn names_are_what_the_builder_takes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = profile(
            temp.path(),
            json!([{"id":"local/a","path":"mods/a","on":true}]),
        )?;
        let dir = labelled(&profile, "a", "local/a", &["romfs"])?;
        let name = format!("Pack/\"Q\" \\ \u{7f}\n{}", "é".repeat(90));
        home::write_json(
            &dir.join("mod.json"),
            &json!({"id":"local/a","name":name,"version":"1.0.0"}),
        )?;
        upgrade(&profile)?;
        let text = fs::read_to_string(dir.join("mod.toml"))?;
        let line = text.lines().nth(1).unwrap();
        assert!(line.starts_with("name = \"Pack/\\\"Q\\\" \\\\ é"), "{line}");
        assert_eq!(text.lines().count(), 3);
        let read: String = serde_json::from_str(line.strip_prefix("name = ").unwrap())?;
        assert!(read.len() <= 128 && !read.contains(char::is_control));
        Ok(())
    }
}
