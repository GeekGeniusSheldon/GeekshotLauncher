//! Per-mod approvals scoped to the builder and profile the player reviewed.
use super::builder::{MissingTools, args, execute, field, name, word};
use super::local;
use crate::game;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Grant {
    executable: PathBuf,
    profile: PathBuf,
    request: Request,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Builder(BuilderGrant),
    Local(local::Approval),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BuilderGrant {
    id: String,
    name: String,
    warning: String,
    hash: String,
    permissions: Vec<String>,
}

impl BuilderGrant {
    pub(super) fn description(&self) -> String {
        let mut detail = format!("{} ({})\n\n{}", self.name, self.id, self.warning);
        if !self.permissions.is_empty() {
            detail.push_str(&format!(
                "\n\nRequired permissions\n{}",
                self.permissions.join(", ")
            ));
        }
        detail.push_str(&format!("\n\nContent SHA-256\n{}", self.hash));
        detail
    }

    pub(super) fn command(&self) -> Vec<OsString> {
        let mut command = args(&["allow", &self.id, "--yes", "--sha256", &self.hash]);
        if !self.permissions.is_empty() {
            command.extend(args(&["--permissions", &self.permissions.join(",")]));
        }
        command
    }

    pub(super) fn from_row(home: &Path, exe: &Path, profile: &Path, row: &Value) -> Result<Self> {
        ensure!(
            row["trust"]["asks"] == true,
            "The builder reports no pending permission request."
        );
        let id = word(field(row, "id"))?;
        let warning = row["warning"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .context("The builder did not supply a warning for this mod.")?;
        let permissions: Vec<String> =
            serde_json::from_value(row["trust"]["unsafe"]["required"].clone())
                .context("The builder did not list this mod’s required permissions.")?;
        // allow --sha256 binds the entire mod. installed.code_hash covers only its executable parts.
        let hash = if let Some(pin) = row["sha256"].as_str() {
            pin.to_owned()
        } else {
            let rel = row["path"]
                .as_str()
                .map(Path::new)
                .with_context(|| format!("Add {id} to the profile in Mods before approving it."))?;
            ensure!(
                rel.starts_with("mods")
                    && rel.components().all(|c| matches!(c, Component::Normal(_))),
                "Invalid mod path from the builder."
            );
            let command = [
                OsString::from("add"),
                profile.join(rel).into_os_string(),
                OsString::from("--plan"),
            ];
            let (plan, _) = execute(game::mod_command_for(home, exe, profile)?, &command)?;
            ensure!(
                plan["id"] == id && plan["same_content"] == true,
                "The installed mod changed. Review it again."
            );
            field(&plan, "sha256").to_owned()
        };
        ensure!(
            hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
            "The builder did not identify this mod’s content hash."
        );
        Ok(Self {
            id: id.into(),
            name: name(row).into(),
            warning: warning.into(),
            hash,
            permissions,
        })
    }
}

impl Grant {
    pub(crate) fn name(&self) -> &str {
        match &self.request {
            Request::Builder(grant) => &grant.name,
            Request::Local(a) => a.name(),
        }
    }
    /// Its id, the permissions it asks for and its content's hash, for the question's own layout.
    pub(crate) fn facts(&self) -> (&str, Vec<String>, &str) {
        match &self.request {
            Request::Builder(g) => (&g.id, g.permissions.clone(), &g.hash),
            Request::Local(a) => (a.id(), vec!["exefs".to_owned()], a.hash()),
        }
    }

    pub(crate) fn description(&self) -> String {
        match &self.request {
            Request::Builder(grant) => grant.description(),
            Request::Local(a) => a.description(),
        }
    }
    pub(crate) fn approve(&self, home: &Path, exe: &Path, profile: &Path) -> Result<()> {
        ensure!(
            self.executable == exe && self.profile == profile,
            "The builder or profile changed. Review the mod again."
        );
        ensure!(
            pending(home, exe, profile)?.contains(self),
            "This mod or its requested permissions changed. Review it again."
        );
        let grant = match &self.request {
            Request::Builder(grant) => grant,
            Request::Local(approval) => return approval.apply(profile),
        };
        let (answer, _) = execute(game::mod_command_for(home, exe, profile)?, &grant.command())?;
        ensure!(
            answer["accepted"] == true,
            "The builder did not accept the mod approval."
        );
        Ok(())
    }
}

/// A code mod an install's review showed with its warning and the permissions it asks for: that review's confirm
/// accepts it, so the install asks one question.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shown {
    pub(super) id: String,
    /// The content the review was for (the plan's, or the release's).
    pub(super) sha256: String,
    pub(super) permissions: Vec<String>,
    /// An emulator mod the review imports: its content is the folder the confirm read again and found unchanged, so
    /// there is no hash to hold it to before the import (`local/` ids only).
    pub(super) imported: bool,
}

impl Grant {
    /// Whether this is what `shown` was: the same mod with the same content, asking for no permission it did not list.
    /// (a local folder's approval is never: a launcher without mod tools asks it on its own)
    pub(super) fn shown_in(&self, shown: &Shown) -> bool {
        match &self.request {
            Request::Builder(grant) => {
                grant.id == shown.id
                    && if shown.imported {
                        shown.id.starts_with("local/")
                    } else {
                        !shown.sha256.is_empty() && grant.hash.eq_ignore_ascii_case(&shown.sha256)
                    }
                    && grant
                        .permissions
                        .iter()
                        .all(|p| shown.permissions.contains(p))
            }
            Request::Local(_) => false,
        }
    }
}

pub(crate) fn descriptions(grants: &[Grant]) -> String {
    grants
        .iter()
        .map(Grant::description)
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn approve_all(home: &Path, exe: &Path, profile: &Path, grants: &[Grant]) -> Result<()> {
    let current = pending(home, exe, profile)?;
    ensure!(
        current.len() == grants.len() && current.iter().all(|grant| grants.contains(grant)),
        "The mod permissions changed. Review them again."
    );
    for grant in grants {
        grant.approve(home, exe, profile)?;
    }
    ensure!(
        pending(home, exe, profile)?.is_empty(),
        "Some mod permissions still need review."
    );
    Ok(())
}

pub(crate) fn pending(home: &Path, exe: &Path, profile: &Path) -> Result<Vec<Grant>> {
    let scoped = |request| Grant {
        executable: exe.into(),
        profile: profile.into(),
        request,
    };
    let command = game::mod_command_for(home, exe, profile)?;
    let (installed, _) = match execute(command, &args(&["installed"])) {
        Err(e) if e.is::<MissingTools>() => {
            return Ok(super::local::pending(profile)?
                .into_iter()
                .map(|approval| scoped(Request::Local(approval)))
                .collect());
        }
        result => result?,
    };
    let rows = installed["mods"]
        .as_array()
        .context("The builder returned an unreadable mod list.")?;
    // Unregistered folders cannot receive a grant until the player adds them to the profile.
    rows.iter()
        .filter(|row| {
            row["in_profile"] != false && row["on"] == true && row["trust"]["asks"] == true
        })
        .map(|row| {
            Ok(scoped(Request::Builder(BuilderGrant::from_row(
                home, exe, profile, row,
            )?)))
        })
        .collect()
}

#[cfg(test)]
mod shown_tests {
    use super::*;

    const HASH: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";

    fn grant(id: &str, hash: &str, permissions: &[&str]) -> Grant {
        Grant {
            executable: PathBuf::from("longshot"),
            profile: PathBuf::from("profiles/default"),
            request: Request::Builder(BuilderGrant {
                id: id.into(),
                name: id.into(),
                warning: "Code.".into(),
                hash: hash.into(),
                permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
            }),
        }
    }

    fn shown(id: &str, sha256: &str, permissions: &[&str], imported: bool) -> Shown {
        Shown {
            id: id.into(),
            sha256: sha256.into(),
            permissions: permissions.iter().map(|p| (*p).to_owned()).collect(),
            imported,
        }
    }

    #[test]
    fn only_what_the_review_showed_is_accepted_with_it() {
        let code = grant("repo/mod", HASH, &["exefs"]);
        assert!(code.shown_in(&shown("repo/mod", HASH, &["exefs"], false)));
        // (the hash is compared as the builder may case it)
        assert!(code.shown_in(&shown(
            "repo/mod",
            &HASH.to_uppercase(),
            &["exefs", "net"],
            false
        )));
        // another mod, other content, no content at all, or a permission the review did not list
        assert!(!code.shown_in(&shown("repo/other", HASH, &["exefs"], false)));
        assert!(!code.shown_in(&shown("repo/mod", &"cd".repeat(32), &["exefs"], false)));
        assert!(!code.shown_in(&shown("repo/mod", "", &["exefs"], false)));
        assert!(!grant("repo/mod", "", &["exefs"]).shown_in(&shown(
            "repo/mod",
            "",
            &["exefs"],
            false
        )));
        assert!(!grant("repo/mod", HASH, &["exefs", "net"]).shown_in(&shown(
            "repo/mod",
            HASH,
            &["exefs"],
            false
        )));
        // an import is matched by its new `local/` id, never by any other
        let import = grant("local/sprint", HASH, &["exefs"]);
        assert!(import.shown_in(&shown("local/sprint", "", &["exefs"], true)));
        assert!(!import.shown_in(&shown("local/other", "", &["exefs"], true)));
        assert!(!code.shown_in(&shown("repo/mod", "", &["exefs"], true)));
        assert!(!import.shown_in(&shown("local/sprint", "", &[], true)));
    }
}
