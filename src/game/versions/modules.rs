//! Each version folder's record owns its module choices. The builder reads the
//! selected installation's choices on Play and decides if its output is stale.
use super::{Builder, Version, by_folder};
use crate::game::registry;
use crate::game::{channel::Channel, licenses};
use crate::{home, players};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

const MODULES: [(&str, &str); 3] = [("dlss", "dlss"), ("fsr", "fsr4"), ("xess", "xess")];
/// The record's choice of Frame Generation through Streamline, beside the modules but not one of them (a module
/// key is also an upscaler's name, and Streamline is never one). The profile's key of the same name is the
/// builder's (`build --streamline on|off`), which Play writes from this one.
const STREAMLINE_KEY: &str = "streamline";

pub(super) fn recorded_streamline(row: &Value) -> bool {
    row[STREAMLINE_KEY] == true
}

pub(super) fn recorded(row: &Value) -> Option<Vec<&'static str>> {
    MODULES
        .iter()
        .any(|(key, _)| row[key].is_boolean())
        .then(|| {
            MODULES
                .into_iter()
                .filter_map(|(key, name)| (row[key] == true).then_some(name))
                .collect()
        })
}

pub(super) fn write(row: &mut Value, enabled: &[&str]) {
    for (key, name) in MODULES {
        row[key] = json!(enabled.contains(&name));
    }
    // Streamline lives inside the DLSS card: turning DLSS off turns it off too.
    if !enabled.contains(&"dlss") && row.get(STREAMLINE_KEY).is_some() {
        row[STREAMLINE_KEY] = json!(false);
    }
}

impl Version {
    pub(in crate::game) fn modules(&self) -> Result<Vec<&'static str>> {
        let mut modules = self.stored_modules()?;
        if !cfg!(windows) {
            modules.retain(|name| *name != "xess");
        }
        Ok(modules)
    }

    /// The player's choice of Frame Generation through Streamline for this version.
    pub(in crate::game) fn streamline(&self) -> bool {
        self.streamline
    }

    /// Whether this version's builds take Streamline: it is offered here, DLSS is on, the player checked it
    /// and accepted its licence.
    pub(super) fn takes_streamline(&self, settings: &Value, windows: bool) -> Result<bool> {
        Ok(streamline_taken(
            licenses::streamline_offered(windows, Channel::from_prefix(&self.tag)),
            self.modules()?.contains(&"dlss"),
            self.streamline,
            accepted_streamline(settings),
        ))
    }

    pub(super) fn stored_modules(&self) -> Result<Vec<&'static str>> {
        if let Some(modules) = &self.modules {
            return Ok(modules.clone());
        }
        let record = home::read_json(&self.folder.join("builds/default/longshot_build.json"))?;
        Ok(MODULES
            .into_iter()
            .map(|(_, name)| name)
            .filter(|name| {
                record["upscalers"]
                    .as_array()
                    .is_some_and(|list| list.iter().any(|item| item == name))
            })
            .collect())
    }
}

pub(in crate::game) fn set_modules(home_dir: &Path, folder: &Path, enabled: &[&str]) -> Result<()> {
    for &module in enabled {
        licenses::for_module(module, cfg!(windows))?;
    }
    let selected = by_folder(home_dir, folder)?;
    let mut record = registry::record(&selected.folder)
        .context("This version folder has no record. Choose it again.")?;
    let keep_xess = !cfg!(windows) && selected.stored_modules()?.contains(&"xess");
    write(&mut record, enabled);
    if keep_xess {
        record["xess"] = json!(true);
    }
    registry::write_record(&selected.folder, &record)?;
    Ok(())
}

/// The player's choice of Frame Generation through Streamline for one version, never a module or an upscaler:
/// its record keeps it, and Play writes it into the profile for the builder ([`prepare_streamline`]).
pub(in crate::game) fn set_streamline(home_dir: &Path, folder: &Path, on: bool) -> Result<()> {
    set_streamline_on(home_dir, folder, on, cfg!(windows))
}

pub(super) fn set_streamline_on(
    home_dir: &Path,
    folder: &Path,
    on: bool,
    windows: bool,
) -> Result<()> {
    let selected = by_folder(home_dir, folder)?;
    ensure!(
        !on || licenses::streamline_offered(windows, Channel::from_prefix(&selected.tag)),
        "Frame Generation through Streamline is unavailable for this installation."
    );
    ensure!(
        !on || selected.stored_modules()?.contains(&"dlss"),
        "Enable NVIDIA DLSS first."
    );
    let mut record = registry::record(&selected.folder)
        .context("This version folder has no record. Choose it again.")?;
    record[STREAMLINE_KEY] = json!(on);
    registry::write_record(&selected.folder, &record)
}

/// Whether the builder places Streamline: the version offers it, DLSS is on, the player checked it and
/// accepted its licence. Otherwise the builder takes away the files it placed.
fn streamline_taken(offered: bool, dlss: bool, checked: bool, accepted: bool) -> bool {
    offered && dlss && checked && accepted
}

pub(in crate::game) fn accepted_streamline(settings: &Value) -> bool {
    settings[licenses::STREAMLINE.setting] == true
}

/// `play --profile` has no `--streamline`: the builder reads the profile's `"streamline"`, which `build
/// --profile --streamline on|off` writes. Play writes this version's choice there first, in the builder's own
/// form (`true`, or the key taken out), as [`prepare_upscalers`] does for the upscalers.
pub(super) fn prepare_streamline(ctx: &Builder, takes: bool) -> Result<()> {
    let profile = home::read_json(&ctx.profile.join("profile.json"))?;
    let saved = profile.get(STREAMLINE_KEY);
    if (takes && saved == Some(&json!(true))) || (!takes && saved.is_none()) {
        return Ok(());
    }
    players::patch_profile(&ctx.profile, |object| {
        if takes {
            object.insert(STREAMLINE_KEY.into(), json!(true));
        } else {
            object.remove(STREAMLINE_KEY);
        }
    })
}

/// Streamline's receipt in the profile at `dir`, before a build that takes it: the builder places its runtime
/// only with `licenses.streamline` at its pin, which it never writes itself (`--accept-licenses` refuses it).
pub(in crate::game) fn record_streamline_receipt(dir: &Path) -> Result<()> {
    record_receipts(dir, licenses::STREAMLINE.receipt.into_iter().collect())
}

/// `play --profile` takes its upscalers from the profile (protocol 2 has no `--upscaler` on play): the version's
/// choice written there first, so each version plays with the upscalers it was set up with.
pub(super) fn prepare_upscalers(ctx: &Builder, enabled: &[&str]) -> Result<()> {
    let profile = home::read_json(&ctx.profile.join("profile.json"))?;
    if same_set(&profile["upscalers"], enabled) {
        return Ok(());
    }
    players::patch_profile(&ctx.profile, |object| {
        object.insert("upscalers".into(), json!(enabled));
    })
}

fn same_set(value: &serde_json::Value, wanted: &[&str]) -> bool {
    value.as_array().is_some_and(|list| {
        list.len() == wanted.len() && wanted.iter().all(|key| list.iter().any(|item| item == key))
    }) || (value.is_null() && wanted.is_empty())
}

/// `streamline`: this version takes Streamline ([`Version::takes_streamline`]), whose receipt is written too.
/// A receipt is consent: none is ever withdrawn here.
/// What a Play writes into the profile before `play --profile` (which takes no `--upscaler` or `--streamline`): the
/// version's licences, upscalers and, for a builder that `can_streamline`, its choice of Streamline. A builder
/// without the capability is never told of it: the profile's key stays as another version left it. The version's
/// modules are returned.
pub(super) fn prepare_play_on(
    ctx: &Builder,
    version: &Version,
    can_streamline: bool,
    windows: bool,
) -> Result<Vec<&'static str>> {
    let enabled = version.modules()?;
    let streamline = can_streamline
        .then(|| version.takes_streamline(&ctx.settings, windows))
        .transpose()?;
    prepare_licenses(ctx, &enabled, streamline == Some(true))?;
    prepare_upscalers(ctx, &enabled)?;
    if let Some(takes) = streamline {
        prepare_streamline(ctx, takes)?;
    }
    Ok(enabled)
}

pub(super) fn prepare_licenses(ctx: &Builder, enabled: &[&str], streamline: bool) -> Result<()> {
    // Play reads the licences from the profile, as `build --accept-licenses` writes them:
    // the receipt for the exact SDK revision whose terms the user accepted.
    let mut receipts = Vec::new();
    for name in enabled {
        let license = licenses::for_module(name, cfg!(windows))?;
        if ctx.settings[license.setting] == true
            && let Some(receipt) = license.receipt
        {
            receipts.push(receipt);
        }
    }
    if streamline && let Some(receipt) = licenses::STREAMLINE.receipt {
        receipts.push(receipt);
    }
    record_receipts(&ctx.profile, receipts)
}

fn record_receipts(dir: &Path, receipts: Vec<(&'static str, &'static str)>) -> Result<()> {
    if receipts.is_empty() {
        return Ok(());
    }
    let profile = home::read_json(&dir.join("profile.json"))?;
    if receipts
        .iter()
        .all(|&(vendor, pin)| profile["licenses"][vendor] == pin)
    {
        return Ok(());
    }
    players::edit_profile(dir, |profile| {
        let saved = profile
            .entry("licenses")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context("Invalid licence receipts in profile.json.")?;
        for (vendor, pin) in receipts {
            saved.insert(vendor.into(), json!(pin));
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIN: &str = "625db07d4bca5abc67d781c42af7e7fb0761f1b6";

    #[test]
    fn streamline_is_taken_only_when_every_condition_holds() {
        let mut taken = Vec::new();
        for offered in [false, true] {
            for dlss in [false, true] {
                for checked in [false, true] {
                    for accepted in [false, true] {
                        if streamline_taken(offered, dlss, checked, accepted) {
                            taken.push((offered, dlss, checked, accepted));
                        }
                    }
                }
            }
        }
        assert_eq!(taken, [(true, true, true, true)]);
    }

    fn context(root: &Path, settings: Value) -> Result<Builder> {
        let profile = root.join("profiles/default");
        std::fs::create_dir_all(&profile)?;
        Ok(Builder {
            home: root.into(),
            cache: root.join("cache"),
            profile,
            settings,
        })
    }

    #[test]
    fn play_records_streamline_consent_without_withdrawing_it() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let ctx = context(
            temp.path(),
            json!({"dlssLicense": true, "streamlineLicense": true}),
        )?;
        let file = ctx.profile.join("profile.json");
        // Nothing to record: profile.json is not even read.
        prepare_licenses(&ctx, &[], false)?;
        assert!(!file.exists());
        home::write_json(&file, &json!({"v": 1, "name": "Player"}))?;
        prepare_licenses(&ctx, &["dlss"], true)?;
        let saved = home::read_json(&file)?;
        assert_eq!(saved["licenses"]["streamline"], PIN);
        assert_eq!(
            saved["licenses"]["nvidia"],
            "9981c6350dc58c0ce21f024fd65e31e851c31689"
        );
        assert_eq!(saved["name"], "Player");
        // Consent is the profile's; a version without Streamline leaves it.
        prepare_licenses(&ctx, &["dlss"], false)?;
        assert_eq!(home::read_json(&file)?, saved);
        // An old pin is replaced by the current one, and other receipts stay.
        home::write_json(
            &file,
            &json!({"v": 1, "licenses": {"streamline": "old", "amd": "x"}}),
        )?;
        prepare_licenses(&ctx, &[], true)?;
        assert_eq!(
            home::read_json(&file)?["licenses"],
            json!({"streamline": PIN, "amd": "x"})
        );
        // Before a build that takes it: the receipt alone, the rest of the file kept.
        let other = temp.path().join("profiles/other");
        std::fs::create_dir_all(&other)?;
        home::write_json(&other.join("profile.json"), &json!({"v": 1, "game": "g"}))?;
        record_streamline_receipt(&other)?;
        assert_eq!(
            home::read_json(&other.join("profile.json"))?,
            json!({"v": 1, "game": "g", "licenses": {"streamline": PIN}})
        );
        Ok(())
    }

    /// The builder reads `"streamline"` as `true`, `false` or absent, and refuses any other value: Play writes
    /// `true` or takes the key out, and leaves an unchanged file alone.
    #[test]
    fn play_writes_the_versions_choice_into_the_profile_as_the_builder_reads_it() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let ctx = context(temp.path(), json!({}))?;
        let file = ctx.profile.join("profile.json");
        let before = json!({"v": 1, "name": "Player", "upscalers": ["dlss"]});
        home::write_json(&file, &before)?;
        prepare_streamline(&ctx, false)?;
        assert_eq!(
            home::read_json(&file)?,
            before,
            "not chosen: nothing written"
        );
        prepare_streamline(&ctx, true)?;
        let on = home::read_json(&file)?;
        assert_eq!(on["streamline"], json!(true));
        assert_eq!(on["name"], "Player");
        prepare_streamline(&ctx, true)?;
        assert_eq!(home::read_json(&file)?, on);
        // Another version of the same profile without it: the key taken out, as the builder's `off` does.
        prepare_streamline(&ctx, false)?;
        assert_eq!(home::read_json(&file)?, before);
        Ok(())
    }

    #[test]
    fn turning_dlss_off_in_a_record_turns_streamline_off() {
        let mut record = json!({"dlss": true, "streamline": true});
        write(&mut record, &["dlss", "fsr4"]);
        assert!(recorded_streamline(&record));
        write(&mut record, &["fsr4"]);
        assert!(!recorded_streamline(&record));
        // A record that never had the choice gains no key.
        let mut plain = json!({"dlss": true});
        write(&mut plain, &[]);
        assert!(plain.get("streamline").is_none());
    }
}
