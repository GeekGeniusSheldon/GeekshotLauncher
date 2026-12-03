//! The page's actions: each asks the builder, and each change is shown first when it needs the player's yes (an add, an
//! install, an update, a removal, a code warning).
use super::{
    Dependency, Part, Review, Screen, Section,
    builder::{args, field, name, names, sourced, word},
    pick,
    view::{has_code, on, shown_name},
};
use crate::{game, players};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// install's, add's, enable's or each import's `code`: the next start builds the mod's code into the game.
fn changes_code(result: &Value) -> bool {
    match result {
        Value::Array(items) => items.iter().any(|i| i["code"] == true),
        other => other["code"] == true,
    }
}

impl Screen {
    fn confirm(&mut self, root: &Path) -> Result<()> {
        let grants = std::mem::take(&mut self.pending_permissions);
        if !grants.is_empty() {
            let approved = (|| {
                let (profile, exe) = self
                    .identity
                    .as_ref()
                    .context("Choose a profile and game first.")?;
                players::ensure_paths_idle(&[profile])?;
                super::trust::approve_all(root, exe, profile, &grants)
            })();
            if let Err(error) = approved {
                // (a refusal leaves the question on the screen: the player can answer it again)
                self.pending_permissions = grants;
                return Err(error);
            }
            return self.load(root, Section::Installed);
        }
        let review = self
            .review
            .take()
            .context("Choose an action to review first.")?;
        if !review.local.is_empty() {
            let profile = players::current_dir(root)?;
            // (the zip's unpacked copy, when there is one, is removed with the review once the folders are in)
            return self.add_local_folders(root, &profile, review.local);
        }
        if let Some((path, picked)) = &review.picked {
            // (an import has no plan of the builder's: what the path holds is read again, and must be what was shown)
            let profile = players::current_dir(root)?;
            let again = pick::read(path, &profile).map_err(|p| anyhow!(p.say(&self.words)))?;
            ensure!(
                again == *picked,
                "{}",
                pick::Problem::Changed.say(&self.words)
            );
            if let pick::Found::Import { mods, .. } = &picked.found {
                self.refuse_existing(&profile, mods, None)?;
            }
        }
        if let Some((query, approved)) = review.preview {
            ensure!(
                self.run(root, &query)?.0 == approved,
                "The mod or its dependencies changed. Review it again before continuing."
            );
        }
        self.change(root, &review.args)?;
        if matches!(
            review.args.first().and_then(|arg| arg.to_str()),
            Some("add" | "install" | "update" | "import")
        ) {
            self.review_pending_permissions(root)?;
        }
        Ok(())
    }

    /// A switch the command is about to change: the mod's switch as the page last read it (Installed's rows, or the
    /// profile's mods when the page is Discover) differs from the one asked for.
    pub(super) fn note_switch(&mut self, id: &str, enabling: bool) {
        let was = self
            .rows
            .iter()
            .chain(&self.profile_mods)
            .find(|row| row["id"] == id && row["on"].is_boolean())
            .and_then(|row| row["on"].as_bool());
        if was.is_some_and(|on| on != enabling) && !self.changed_switch.iter().any(|k| k == id) {
            self.changed_switch.push(id.to_owned());
        }
    }

    /// Whether `command` may run while the game plays: what changes the profile's list and the mod store, where an
    /// installed version's files are kept, and no file the game may have open. A mod's own folder in the profile
    /// replaced or deleted waits for the game to close, as does a launcher without the builder's mod tools.
    pub(super) fn while_playing(&self, command: &[OsString]) -> bool {
        let word = |at: usize| command.get(at).and_then(|arg| arg.to_str());
        !self.basic
            && match word(0) {
                Some("install" | "update" | "order") => true,
                Some("add") => !command.iter().any(|arg| arg == "--replace"),
                // (an import from outside the profile writes only new folders: its review refused a name the profile
                // has, and the confirm checks it again)
                Some("import") => word(1).is_some_and(|path| {
                    let path = Path::new(path);
                    path.is_absolute()
                        && self
                            .identity
                            .as_ref()
                            .is_none_or(|(profile, _)| !path.starts_with(profile))
                }),
                Some("remove") => self.rows.iter().chain(&self.profile_mods).any(|row| {
                    Some(field(row, "id")) == word(1) && !field(row, "source").is_empty()
                }),
                _ => false,
            }
    }

    fn change(&mut self, root: &Path, command: &[OsString]) -> Result<()> {
        let code_pending = std::mem::take(&mut self.code_pending);
        let action = command.first().and_then(|arg| arg.to_str());
        if self.while_playing(command) {
            // (the builder writes the list under the profile's edit lock, the running game takes it in and loads it at
            // its next start)
        } else if matches!(
            action,
            Some("add" | "import" | "install" | "update" | "remove")
        ) {
            // (only what uses this profile stands in the way: not a builder at work somewhere else)
            let (profile, _) = self
                .identity
                .as_ref()
                .context("Choose a profile and game first.")?;
            players::ensure_paths_idle(&[profile])?;
        } else if !matches!(action, Some("enable" | "disable" | "source")) {
            // (switches change while the game runs, #318; the sources' list is the builder's cache, not the game's)
            players::ensure_idle()?;
        }
        if matches!(action, Some("install" | "update" | "source")) {
            let settings = crate::home::settings(root)?;
            crate::mod_store::ensure(
                &crate::home::work(root, &settings).join("longshot-builder"),
                &crate::home::data_folder(root, &settings),
            )?;
        }
        let (result, mut notes) = self.run(root, command)?;
        // (a repository's result is shown as its card, built from the builder's fields, not from its text)
        self.added_source.clear();
        if action == Some("source") {
            notes.clear();
            if command.get(1).and_then(|w| w.to_str()) == Some("add") {
                let url = command.get(2).and_then(|w| w.to_str()).unwrap_or("");
                let url = if field(&result, "url").is_empty() {
                    url
                } else {
                    field(&result, "url")
                };
                if !field(&result, "key").is_empty() {
                    self.source_keys
                        .insert(url.to_owned(), field(&result, "key").to_owned());
                }
                if result["added"] == true {
                    self.added_source = url.to_owned();
                }
            }
        }
        if matches!(action, Some("enable" | "disable"))
            && let Some(id) = command.get(1).and_then(|id| id.to_str())
        {
            self.note_switch(id, action == Some("enable"));
        }
        // (only after the builder said yes: a refused command changes no code)
        if code_pending || changes_code(&result) {
            self.code_changed = true;
        }
        for item in result.as_array().into_iter().flatten() {
            let left = names(&item["left_out"]);
            if !left.is_empty() {
                notes.push('\n');
                notes.push_str(
                    &self
                        .words
                        .f("{0}: {1} left out", &[field(item, "id"), &left.join(", ")]),
                );
            }
        }
        if result["grants_dropped"] == true {
            notes.push('\n');
            notes.push_str(&self.words.t("What you allowed the installed one is not kept: the game asks again when you turn it on."));
        }
        let selected = self
            .rows
            .get(self.selection)
            .and_then(|r| r["id"].as_str())
            .map(str::to_owned);
        let section = match self.section {
            Section::Sources | Section::Discover => self.section,
            _ => Section::Installed,
        };
        self.load(root, section)?;
        if let Some(index) = self
            .rows
            .iter()
            .position(|r| selected.as_deref().is_some_and(|id| r["id"] == id))
        {
            self.select(index);
        }
        if !self.added_source.is_empty()
            && let Some(index) = self
                .rows
                .iter()
                .position(|r| field(r, "url") == self.added_source)
        {
            self.select(index);
        }
        if !notes.trim().is_empty() {
            // (a failure the reload found stays a failure, and the notes follow it; else the notes are all there is)
            if self.failed && !self.message.is_empty() {
                self.message.push('\n');
                self.message.push_str(notes.trim());
            } else {
                self.message = notes.trim().to_owned();
                self.failed = false;
            }
        }
        Ok(())
    }

    fn review_pending_permissions(&mut self, root: &Path) -> Result<()> {
        let (profile, exe) = self
            .identity
            .as_ref()
            .context("Choose a profile and game first.")?;
        self.pending_permissions = super::trust::pending(root, exe, profile)?;
        Ok(())
    }

    fn add_local_folders(
        &mut self,
        root: &Path,
        profile: &Path,
        imports: Vec<super::local::Import>,
    ) -> Result<()> {
        players::ensure_paths_idle(&[profile])?;
        let code = imports.iter().any(super::local::Import::has_code);
        for import in &imports {
            import.apply(profile)?;
        }
        self.load(root, Section::Installed)?;
        if code {
            self.review_pending_permissions(root)?;
        }
        Ok(())
    }

    /// An import's mods whose id or folder the profile already has, refused: `import` would write over that mod.
    fn refuse_existing(
        &self,
        profile: &Path,
        mods: &[pick::Emu],
        installed: Option<&Value>,
    ) -> Result<()> {
        let listed = installed
            .and_then(|doc| doc["mods"].as_array())
            .into_iter()
            .flatten();
        let known: Vec<&Value> = self
            .rows
            .iter()
            .chain(&self.profile_mods)
            .chain(listed)
            .collect();
        for emu in mods {
            let id = format!("local/{}", emu.slug);
            let folder = profile.join("mods").join(format!("local~{}", emu.slug));
            let taken = std::fs::symlink_metadata(&folder).is_ok()
                || known.iter().any(|r| r["id"] == id.as_str());
            ensure!(
                !taken,
                "{}",
                pick::Problem::Exists(emu.name.clone()).say(&self.words)
            );
        }
        Ok(())
    }

    /// The review's sections: what it is, the mods it holds and their parts, what happens, what it asks for.
    fn add_parts(
        &self,
        what: String,
        holds: Vec<String>,
        happens: &[String],
        asks: Vec<String>,
    ) -> Vec<Part> {
        let w = &self.words;
        let mut parts = vec![Part::new(w.t("WHAT IT IS"), "text", vec![what])];
        if !holds.is_empty() {
            parts.push(Part::new(w.t("IT HOLDS"), "list", holds));
        }
        parts.push(Part::new(w.t("WHAT HAPPENS"), "list", happens.to_vec()));
        if !asks.is_empty() {
            parts.push(Part::new(w.t("IT ASKS FOR"), "list", asks));
        }
        parts
    }

    /// A mod chosen with Add: what it holds read first (a Longshot mod is `add`ed, emulator mods `import`ed, or a
    /// launcher without mod tools copies them in), then the same review before anything is written.
    fn add(&mut self, root: &Path, path: PathBuf) -> Result<()> {
        ensure!(path.is_absolute(), "Choose a local mod file or folder.");
        self.review = None;
        let w = self.words.clone();
        let profile = players::current_dir(root)?;
        let picked = pick::read(&path, &profile).map_err(|p| anyhow!(p.say(&w)))?;
        match picked.found.clone() {
            pick::Found::Add { path, kind } => self.review_add(root, path, kind, &picked.shown),
            pick::Found::Import { .. } => {
                if !self.basic {
                    match self.run(root, &args(&["installed"])) {
                        Ok((installed, _)) => {
                            return self.review_import(&profile, picked, &installed);
                        }
                        Err(error) if error.is::<super::builder::MissingTools>() => {
                            self.basic = true;
                        }
                        Err(error) => return Err(error),
                    }
                }
                self.review_basic_import(root, &profile, &picked)
            }
        }
    }

    fn review_add(
        &mut self,
        root: &Path,
        path: PathBuf,
        kind: pick::Kind,
        shown: &str,
    ) -> Result<()> {
        let w = self.words.clone();
        let no_tools = || anyhow!(pick::Problem::NoTools(shown.to_owned()).say(&w));
        if self.basic {
            return Err(no_tools());
        }
        let mut command = args(&["add"]);
        command.push(path.into_os_string());
        let mut preview = command.clone();
        preview.push("--plan".into());
        let plan = match self.run(root, &preview) {
            Ok((plan, _)) => plan,
            Err(error) if error.is::<super::builder::MissingTools>() => {
                self.basic = true;
                return Err(no_tools());
            }
            Err(error) => return Err(error),
        };
        let id = word(field(&plan, "id"))?;
        let mut review = Review {
            subject: id.to_owned(),
            ..Default::default()
        };
        let mut text = Vec::new();
        if plan["replaces"] == true {
            command.push("--replace".into());
            review.title = w.f("Replace {0}?", &[id]);
            text.push(if plan["same_content"] == true {
                w.f("{0} is installed with the same files.", &[id])
            } else {
                w.f(
                    "{0} is installed. Replace it with {1} from this file?",
                    &[id, field(&plan, "version")],
                )
            });
            text.push(w.t("It is not from the mod portal. It would read what the installed one saved (its settings and its data): replace it only if you trust where it came from."));
            text.push(w.t("What you allowed the installed one is not kept: the game asks again when you turn it on."));
            text.push(w.t(
                "It waits for the game to close: the game may have the installed one's files open.",
            ));
            review.keep = w.t("Keep the installed one");
            review.go = w.t("Replace it");
        } else {
            review.title = w.f("Add {0}?", &[id]);
            if !field(&plan, "version").is_empty() {
                review.subtitle = super::words::clean(&format!("v{}", field(&plan, "version")));
            }
            text.push(w.t("Nothing is installed until you confirm."));
            review.go = w.t("Add");
        }
        if plan["code"] == true {
            text.push(w.t("It changes the game's code: the next start builds it."));
        }
        let perms = names(&plan["permissions"]);
        let asks: Vec<String> = perms
            .iter()
            .map(|p| w.permission(p, &self.permissions))
            .collect();
        let mut happens = text.clone();
        if !perms.is_empty() {
            text.push(w.f(
                "Asks for: {0}.",
                &[&w.permissions(perms, &self.permissions)],
            ));
        } else if plan["replaces"] != true {
            text.push(w.t("Asks for no permission."));
            happens.push(w.t("Asks for no permission."));
        }
        let what = match kind {
            pick::Kind::Package => w.t("A Longshot mod file (.lsmod)."),
            pick::Kind::Folder => w.t("A Longshot mod folder (with mod.toml)."),
            pick::Kind::Zip => w.t("A Longshot mod in a zip (with mod.toml)."),
        };
        review.parts = self.add_parts(what.clone(), Vec::new(), &happens, asks);
        text.insert(0, what);
        review.text = text.join("\n\n");
        review.preview = Some((preview, plan));
        review.args = command;
        self.review = Some(review);
        Ok(())
    }

    /// The review of emulator-layout mods: one, or several imported together.
    fn import_review(&self, mods: &[(String, Vec<&str>, bool)], shown: &str) -> Review {
        let w = &self.words;
        let count = mods.len().to_string();
        // (only the folders that are there: most mods have romfs alone)
        let folders = ["romfs", "exefs"]
            .into_iter()
            .filter(|f| mods.iter().any(|(_, parts, _)| parts.contains(f)))
            .collect::<Vec<_>>()
            .join(", ");
        let (title, subject, what) = match mods {
            [(name, _, _)] => (
                w.f("Import {0}?", &[name]),
                name.clone(),
                w.f(
                    "An emulator mod ({0}). It becomes a Longshot mod in this profile.",
                    &[&folders],
                ),
            ),
            _ => (
                w.f("Import {0} mods?", &[&count]),
                shown.to_owned(),
                w.f(
                    "{0} emulator mods ({1}). Each becomes a Longshot mod in this profile.",
                    &[&count, &folders],
                ),
            ),
        };
        let holds: Vec<String> = mods
            .iter()
            .map(|(name, parts, _)| {
                super::words::clean(&format!("{name}  ·  {}", parts.join(", ")))
            })
            .collect();
        let code = mods.iter().any(|(_, parts, _)| parts.contains(&"exefs"));
        let mut happens = vec![w.t("Nothing is installed until you confirm.")];
        if code {
            happens.push(w.t("It changes the game's code: the next start builds it."));
        }
        if mods.iter().any(|(_, _, cheats)| *cheats) {
            happens.push(w.t("Its cheats are left out: Longshot does not run cheats."));
        }
        let asks = if code {
            vec![w.permission("exefs", &self.permissions)]
        } else {
            happens.push(w.t("Asks for no permission."));
            Vec::new()
        };
        let mut text = vec![what.clone()];
        text.extend(holds.iter().cloned());
        text.extend(happens.iter().cloned());
        if code {
            text.push(w.f("Asks for: {0}.", &[&asks.join(", ")]));
        }
        Review {
            title,
            subject,
            parts: self.add_parts(what, holds, &happens, asks),
            text: text.join("\n\n"),
            go: w.t("Import"),
            ..Default::default()
        }
    }

    /// `import <path>` reviewed: the builder's import has no plan, so the launcher's reading of the path is the plan,
    /// read again at confirm.
    fn review_import(
        &mut self,
        profile: &Path,
        picked: pick::Picked,
        installed: &Value,
    ) -> Result<()> {
        let pick::Found::Import { path, mods, .. } = &picked.found else {
            bail!("Choose a mod to add.");
        };
        self.refuse_existing(profile, mods, Some(installed))?;
        let mut command = args(&["import"]);
        command.push(path.clone().into_os_string());
        if let [one] = mods.as_slice() {
            // (the name the player sees: a zip's or the chosen folder's, not a title id's; `=` keeps it one word)
            command.push(format!("--name={}", one.name).into());
        }
        let listed: Vec<_> = mods
            .iter()
            .map(|m| (m.name.clone(), emu_parts(m), m.cheats))
            .collect();
        let mut review = self.import_review(&listed, &picked.shown);
        review.args = command;
        review.picked = Some((path.clone(), picked.clone()));
        self.review = Some(review);
        Ok(())
    }

    /// Without the builder's mod tools: the folders copied in by the launcher (a zip unpacked into the cache first).
    fn review_basic_import(
        &mut self,
        root: &Path,
        profile: &Path,
        picked: &pick::Picked,
    ) -> Result<()> {
        let w = self.words.clone();
        let pick::Found::Import { path, zip, mods } = &picked.found else {
            bail!("Choose a mod to add.");
        };
        let scratch = if *zip {
            let settings = crate::home::settings(root)?;
            let base = crate::home::work(root, &settings).join("mod-import");
            std::fs::create_dir_all(&base)?;
            let dir = tempfile::tempdir_in(&base)?;
            pick::unpack(path, dir.path()).map_err(|p| anyhow!(p.say(&w)))?;
            Some(dir)
        } else {
            None
        };
        let base = scratch.as_ref().map_or(path.as_path(), |d| d.path());
        let mut local = Vec::new();
        let mut folders = std::collections::BTreeSet::new();
        for emu in mods {
            let slug = super::stable::slug(&emu.name);
            let dest = profile.join("mods").join(format!("local~{slug}"));
            ensure!(
                std::fs::symlink_metadata(&dest).is_err(),
                "{}",
                pick::Problem::Exists(emu.name.clone()).say(&w)
            );
            ensure!(
                folders.insert(slug),
                "{}",
                pick::Problem::SameName(picked.shown.clone(), emu.name.clone()).say(&w)
            );
            let source = if emu.rel.is_empty() {
                base.to_owned()
            } else {
                base.join(&emu.rel)
            };
            local.push(super::local::review(profile, &source, Some(&emu.name))?);
        }
        let listed: Vec<_> = mods
            .iter()
            .map(|m| (m.name.clone(), emu_parts(m), m.cheats))
            .collect();
        let mut review = self.import_review(&listed, &picked.shown);
        review.local = local;
        review.scratch = scratch;
        self.review = Some(review);
        Ok(())
    }

    /// A loose folder of the profile's own `mods`, imported in place by a launcher without the builder's mod tools.
    fn review_loose(&mut self, root: &Path, folder: &Path) -> Result<()> {
        let profile = players::current_dir(root)?;
        let import = super::local::review(&profile, folder, None)?;
        let listed = [(import.name().to_owned(), import.parts(), false)];
        let mut review = self.import_review(&listed, import.name());
        review.local = vec![import];
        self.review = Some(review);
        Ok(())
    }
    fn install(&mut self, root: &Path, row: &Value, updating: bool) -> Result<()> {
        let w = self.words.clone();
        let version = if updating {
            &row["update"]["version"]
        } else {
            &row["latest"]["version"]
        };
        let version = word(
            version
                .as_str()
                .context("This mod has no release to install.")?,
        )?;
        let (detail, _) = self.run(root, &sourced("details", row)?)?;
        let release = detail["versions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["version"] == version)
            .context("The selected release has disappeared.")?;
        ensure!(
            release["withdrawn"] != true,
            "{}",
            w.t("Withdrawn: never installed, updated to or taken as a dependency.")
        );
        // (#284's review: an update is pinned to the reviewed release and its plan, like an install)
        let mut command = sourced(if updating { "update" } else { "install" }, row)?;
        command.extend(args(&["--version", version]));
        let hash = word(field(release, "sha256"))?;
        command.extend(args(&["--sha256", hash]));
        let mut preview = command.clone();
        preview.push("--plan".into());
        let (plan, _) = self.run(root, &preview)?;
        let missing = plan["missing"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| {
                let what = format!("{} {}", field(d, "id"), field(d, "range"));
                match d["why"].as_str() {
                    Some(why) => format!("{}: {why}", what.trim()),
                    None => what.trim().to_owned(),
                }
            })
            .collect::<Vec<_>>();
        ensure!(
            missing.is_empty(),
            "{}",
            w.f("No source has what it needs: {0}.", &[&missing.join(", ")])
        );
        ensure!(
            plan["plan"].is_array(),
            "The builder did not return an installation plan."
        );
        let mut parts = self.release_parts(release);
        let installs: Vec<String> = plan["plan"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|step| {
                let mut line = super::words::clean(&format!(
                    "{}  v{}",
                    field(step, "id"),
                    field(step, "version")
                ));
                if let Some(by) = step["needed_by"].as_str() {
                    line.push_str(&format!("  ·  {}", w.f("needed by {0}", &[by])));
                }
                line
            })
            .collect();
        let mut text = if updating {
            format!(
                "{} → {version}\n\n{}",
                field(row, "version"),
                self.release_details(release)
            )
        } else {
            self.release_details(release)
        };
        if !installs.is_empty() {
            text.push_str(&format!("\n\n{}", installs.join("\n")));
            parts.insert(
                1.min(parts.len()),
                Part::new(w.t("IT INSTALLS"), "list", installs),
            );
        }
        self.review = Some(Review {
            title: if updating {
                w.f("Update {0}?", &[name(row)])
            } else {
                w.f("Install {0}?", &[name(row)])
            },
            subject: name(row).to_owned(),
            subtitle: super::words::clean(&if updating {
                format!("v{} → v{version}", field(row, "version"))
            } else {
                format!("v{version}")
            }),
            text,
            parts,
            preview: Some((preview, plan)),
            args: command,
            go: if updating {
                w.t("Update")
            } else {
                w.t("Install")
            },
            ..Default::default()
        });
        Ok(())
    }

    fn add_source(&mut self, root: &Path, entry: &str) -> Result<()> {
        let w = self.words.clone();
        let url = word(entry.trim())?;
        ensure!(
            url.starts_with("https://"),
            "Enter an HTTPS repository address."
        );
        let mut command = args(&["source", "add", url]);
        let (found, _) = self.run(root, &command)?;
        let key = field(&found, "key");
        if !key.is_empty() {
            self.source_keys.insert(url.to_owned(), key.to_owned());
        }
        command.push("--yes".into());
        if !key.is_empty() {
            command.extend(args(&["--accept-key", word(key)?]));
        }
        let mods = names(&found["mods"]);
        let host = url
            .strip_prefix("https://")
            .and_then(|rest| rest.split('/').next())
            .unwrap_or(url);
        self.review = Some(Review {
            title: w.f("Add {0}?", &[name(&found)]),
            subject: name(&found).to_owned(),
            text: url.to_owned(),
            args: command,
            go: w.t("Add this source"),
            source: Some(super::SourceFound {
                host: host.to_owned(),
                mods: mods.iter().map(|m| (*m).to_owned()).collect(),
                key: key.to_owned(),
            }),
            ..Default::default()
        });
        Ok(())
    }

    /// The repositories in a new order, the one at `from` moved to place `to` (the dialog's drag, its keys, or ↑ ↓):
    /// `source order` with every address. The order decides a clash: the first repository that offers a mod is used.
    pub(super) fn move_source(&mut self, root: &Path, from: usize, to: usize) -> Result<()> {
        ensure!(
            self.section == Section::Sources,
            "Open the repositories to change their order."
        );
        let mut urls = self
            .rows
            .iter()
            .map(|r| word(field(r, "url")).map(OsString::from))
            .collect::<Result<Vec<_>>>()?;
        if !super::reorder::moved(&mut urls, from, to) {
            return Ok(());
        }
        let mut command = args(&["source", "order"]);
        command.extend(urls);
        self.change(root, &command)?;
        self.select(to.min(self.rows.len().saturating_sub(1)));
        Ok(())
    }

    fn source_action(&mut self, root: &Path, action: &str, row: &Value) -> Result<()> {
        let url = word(field(row, "url"))?;
        match action {
            "up" | "down" => {
                let index = self.selection;
                let target = if action == "up" {
                    index.checked_sub(1)
                } else {
                    index.checked_add(1)
                }
                .filter(|i| *i < self.rows.len())
                .context("The repository is already at the end of the list.")?;
                self.move_source(root, index, target)?;
            }
            "refresh-source" => return self.change(root, &args(&["source", "refresh", url])),
            "remove-source" => self.review = Some(self.review_remove_source(row, url)),
            _ => bail!("Choose a repository action."),
        }
        Ok(())
    }

    /// Removing a repository, said as the builder does it (`source remove`): the list is forgotten and its mods leave
    /// Discover; mods installed from it stay and keep working, with no updates; and since a build fetches a missing mod
    /// again only from its own repository, one whose files leave the cache stops the build until it is back.
    pub(super) fn review_remove_source(&self, row: &Value, url: &str) -> Review {
        let w = &self.words;
        let host = url
            .strip_prefix("https://")
            .and_then(|rest| rest.split('/').next())
            .unwrap_or(url);
        Review {
            title: w.f("Remove {0}?", &[name(row)]),
            subject: name(row).to_owned(),
            subtitle: super::words::clean(host),
            text: url.to_owned(),
            args: args(&["source", "remove", url]),
            go: w.t("Remove repository"),
            parts: vec![
                Part::new(
                    w.t("WHAT HAPPENS"),
                    "list",
                    vec![
                        w.t("Its mods leave Discover, and the launcher stops reading its list."),
                        w.t("Mods you installed from it stay installed and keep working, but get no more updates."),
                        w.t("If their files are ever cleared from the cache, a build stops until you add this repository again or uninstall them."),
                    ],
                ),
                Part::new(w.t("ADDRESS"), "mono", vec![url.to_owned()]),
                Part::new(
                    String::new(),
                    "note",
                    vec![w.t("You can add it again later with this address.")],
                ),
            ],
            ..Default::default()
        }
    }

    /// The game's warning for a mod whose code waits for the player's Accept (`installed`'s `warning`), then
    /// `allow <id> --yes --sha256 <the hash the warning was shown for>`.
    fn review_code(&mut self, root: &Path, row: &Value) -> Result<()> {
        let w = self.words.clone();
        let (profile, exe) = self
            .identity
            .as_ref()
            .context("Choose a profile and game first.")?;
        // (#284's grant: allow --sha256 binds the whole mod's content, which the builder checks again)
        let grant = super::trust::BuilderGrant::from_row(root, exe, profile, row)?;
        let command = grant.command();
        let hash = command
            .get(4)
            .and_then(|h| h.to_str())
            .unwrap_or_default()
            .to_owned();
        let mut text = format!(
            "{}\n\nContent SHA-256\n{hash}",
            super::words::clean(field(row, "warning"))
        );
        let unsafe_required = names(&row["trust"]["unsafe"]["required"]);
        if !unsafe_required.is_empty() {
            text.push_str(&format!(
                "\n\n{}",
                w.f(
                    "Asks for: {0}.",
                    &[&w.permissions(unsafe_required.iter().copied(), &self.permissions)]
                )
            ));
        }
        let shown = shown_name(row);
        self.review = Some(Review {
            subject: shown.to_owned(),
            title: if row["native"] == true {
                w.f("{0} brings native code", &[shown])
            } else if row["manifest"]["sites"].is_object()
                || row["manifest"]["sites"] == true
                || row["manifest"]["sites"].is_string()
                || row["manifest"]["sites"].is_array()
            {
                w.f("{0} hooks the game's code", &[shown])
            } else {
                w.f("{0} changes the game's code", &[shown])
            },
            parts: {
                let mut parts = vec![Part::new(
                    w.t("THE GAME'S WARNING"),
                    "text",
                    vec![field(row, "warning").to_owned()],
                )];
                if !unsafe_required.is_empty() {
                    parts.push(Part::new(
                        w.t("IT ASKS FOR"),
                        "list",
                        unsafe_required
                            .iter()
                            .map(|p| w.permission(p, &self.permissions))
                            .collect(),
                    ));
                }
                parts.push(Part::new(
                    w.t("CONTENT SHA-256"),
                    "mono",
                    vec![hash.clone()],
                ));
                parts
            },
            text,
            args: command,
            keep: w.t("Keep it off"),
            go: w.t("Accept"),
            ..Default::default()
        });
        Ok(())
    }

    /// What removing a mod would do, said first: this profile's list, and the mods of it whose manifest lists it among
    /// their dependencies. Its settings and saved data are kept. A built-in mod is never removed.
    fn review_remove(&mut self, row: &Value) -> Result<()> {
        let others = self.rows.clone();
        self.review_remove_among(row, &others)
    }

    /// Discover's Uninstall: the profile's own reading of the mod (`installed`), then Remove's review.
    fn uninstall(&mut self, root: &Path, id: &str) -> Result<()> {
        let (installed, _) = self.run(root, &args(&["installed"]))?;
        let mods = installed["mods"].as_array().cloned().unwrap_or_default();
        let row = mods
            .iter()
            .find(|m| m["id"] == id)
            .cloned()
            .context("This mod is no longer in the profile: refresh the page.")?;
        self.review_remove_among(&row, &mods)
    }

    fn review_remove_among(&mut self, row: &Value, rows: &[Value]) -> Result<()> {
        let w = self.words.clone();
        let id = field(row, "id");
        ensure!(
            row["system"] != true,
            "{}",
            w.f("{0} ships with Longshot: it cannot be removed.", &[id])
        );
        let mut said = Vec::new();
        if row["kind"] == "manual" || row["in_profile"] == false {
            said.push(w.t("Its folder is deleted from the mods folder."));
        }
        let profile = w.t("this list");
        if row["in_profile"] == true && row["on"] == true {
            said.push(w.f(
                "It is on in these profiles, which lose it: {0}.",
                &[&profile],
            ));
        } else if row["in_profile"] == true {
            said.push(w.f("These profiles list it, off: {0}.", &[&profile]));
        }
        let (mut needs, mut optional) = (Vec::new(), Vec::new());
        for other in rows {
            if other["id"] == id {
                continue;
            }
            if let Some(dep) = other["manifest"]["dependencies"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|d| d["id"] == id && d["kind"] != "incompatible")
            {
                let list = if matches!(field(dep, "kind"), "required" | "unordered") {
                    &mut needs
                } else {
                    &mut optional
                };
                list.push(field(other, "id"));
            }
        }
        if !needs.is_empty() {
            said.push(w.f(
                "These mods need it and will not load without it: {0}.",
                &[&needs.join(", ")],
            ));
        }
        if !optional.is_empty() {
            said.push(w.f(
                "These mods use it when it is there and run without it: {0}.",
                &[&optional.join(", ")],
            ));
        }
        said.push(w.t("Its settings and saved data are kept: installing it again finds them."));
        // (a mod of the profile's list by its id; a folder of mods/ the list has no entry of, by its path)
        let target = if row["in_profile"] == false {
            word(
                row["path"]
                    .as_str()
                    .or(row["folder"].as_str())
                    .filter(|p| !p.is_empty())
                    .context("This folder has no path to remove.")?,
            )?
        } else {
            word(id)?
        };
        self.review = Some(Review {
            subject: shown_name(row).to_owned(),
            title: w.f(
                "Remove {0}?",
                &[if id.is_empty() { shown_name(row) } else { id }],
            ),
            parts: vec![Part::new(w.t("WHAT HAPPENS"), "list", said.clone())],
            text: said.join(" "),
            args: args(&["remove", target]),
            keep: w.t("Keep it"),
            go: w.t("Remove"),
            ..Default::default()
        });
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn act_remove(&mut self, index: usize) -> Result<()> {
        let row = self.rows[index].clone();
        self.review_remove(&row)
    }

    fn details(&mut self, root: &Path, row: &Value) -> Result<()> {
        self.showing_details = true;
        self.details = self.description(row, self.section);
        if self.section == Section::Discover || !field(row, "source").is_empty() {
            let (doc, _) = self.run(root, &sourced("details", row)?)?;
            let w = &self.words;
            let mut parts = vec![];
            if !field(&doc, "summary").is_empty() && field(&doc, "summary") != field(row, "summary")
            {
                parts.push(field(&doc, "summary").to_owned());
            }
            let licences = names(&doc["licences"]);
            if !licences.is_empty() {
                parts.push(w.f("Licence: {0}.", &[&licences.join(", ")]));
            }
            let vendored: Vec<String> = doc["vendored"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| {
                    format!("{} {}", field(p, "name"), field(p, "version"))
                        .trim()
                        .to_owned()
                })
                .filter(|p| !p.is_empty())
                .collect();
            if !vendored.is_empty() {
                parts.push(w.f("Brings: {0}.", &[&vendored.join(", ")]));
            }
            if let Some(versions) = doc["versions"].as_array() {
                parts.extend(versions.iter().rev().map(|v| self.release_details(v)));
            }
            if let Some(readme) = doc["readme"].as_str() {
                parts.push(readme.to_owned());
            }
            self.details
                .push_str(&format!("\n\n{}", parts.join("\n\n")));
            self.detail_parts = self.detail_sections(row, &doc);
        }
        Ok(())
    }

    /// The Details page's sections from `details`: about, the newest release's asks and needs, where it comes from, its
    /// versions, what it brings and the files it installs, its readme.
    fn detail_sections(&self, row: &Value, doc: &Value) -> Vec<Part> {
        let w = &self.words;
        let mut out = Vec::new();
        if let Some(about) = super::view::about(&[doc, &doc["manifest"], row]) {
            out.push(Part::new(w.t("ABOUT"), "text", vec![about]));
        }
        let versions: Vec<&Value> = doc["versions"].as_array().into_iter().flatten().collect();
        let newest = versions
            .iter()
            .rev()
            .find(|v| v["withdrawn"] != true)
            .copied();
        if let Some(release) = newest {
            out.extend(self.release_parts(release));
        }
        let mut from = self.discover_parts(row);
        from.retain(|p| p.label == w.t("FROM"));
        out.extend(from);
        if !versions.is_empty() {
            out.push(Part::new(
                w.t("VERSIONS"),
                "chips",
                versions
                    .iter()
                    .rev()
                    .map(|v| {
                        let mut t = format!("v{}", field(v, "version"));
                        if v["prerelease"] == true {
                            t.push_str(&format!(" · {}", w.t("Pre-release")));
                        }
                        t
                    })
                    .collect(),
            ));
        }
        let vendored: Vec<String> = doc["vendored"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                format!("{} {}", field(p, "name"), field(p, "version"))
                    .trim()
                    .to_owned()
            })
            .filter(|p| !p.is_empty())
            .collect();
        if !vendored.is_empty() {
            out.push(Part::new(w.t("IT BRINGS"), "list", vendored));
        }
        if let Some(files) = newest.and_then(|r| r["files"].as_array()) {
            let mut shown: Vec<String> = files
                .iter()
                .filter_map(|f| f.as_str().or(f["path"].as_str()).or(f["name"].as_str()))
                .take(12)
                .map(str::to_owned)
                .collect();
            if files.len() > shown.len() {
                shown.push(w.f("and {0} more", &[&(files.len() - shown.len()).to_string()]));
            }
            if !shown.is_empty() {
                out.push(Part::new(w.t("FILES IT INSTALLS"), "list", shown));
            }
        }
        // (above the licence, as on the side card)
        let code = super::view::source_code(doc).or_else(|| super::view::source_code(row));
        if let Some(link) = self.source_link(code) {
            let at = out
                .iter()
                .position(|p| p.label == w.t("LICENCE"))
                .unwrap_or(out.len());
            out.insert(at, link);
        }
        let licences = names(&doc["licences"]);
        if !licences.is_empty() && !out.iter().any(|p| p.label == w.t("LICENCE")) {
            out.push(Part::new(
                w.t("LICENCE"),
                "chips",
                licences.iter().map(|l| (*l).to_owned()).collect(),
            ));
        }
        if let Some(readme) = doc["readme"].as_str().filter(|r| !r.trim().is_empty()) {
            out.push(Part::document(w.t("README"), readme));
        }
        out
    }

    /// Mods switched on by the builder (`enable`), one after another, then the page again.
    /// (only `enable`: switches change while the game runs, as #318 allows)
    fn switch_on(&mut self, root: &Path, ids: &[String]) -> Result<()> {
        let mut failure = None;
        for id in ids {
            let enabled = word(id).and_then(|id| self.run(root, &args(&["enable", id])));
            match enabled {
                Ok((result, _)) => {
                    self.note_switch(id, true);
                    if changes_code(&result) {
                        self.code_changed = true;
                    }
                }
                Err(error) => {
                    failure = Some(error);
                    break;
                }
            }
        }
        // (the mods already switched on show, whether or not a later one was refused)
        let selected = field(self.selected(), "id").to_owned();
        self.load(root, Section::Installed)?;
        if let Some(i) = self.rows.iter().position(|r| r["id"] == selected.as_str()) {
            self.select(i);
        }
        failure.map_or(Ok(()), Err)
    }

    pub(super) fn act(
        &mut self,
        root: &Path,
        action: &str,
        entry: &str,
        path: Option<PathBuf>,
    ) -> Result<()> {
        if action != "disk-refresh" {
            // (a change on disk does not take what the player is reading from the screen)
            self.message.clear();
            self.failed = false;
        }
        let profile = players::current_dir(root)?;
        if action == "folder" {
            let dir = profile.join("mods");
            std::fs::create_dir_all(&dir)?;
            open::that_detached(dir)?;
            return Ok(());
        }
        let identity = (
            profile,
            game::mod_command(root)
                .ok()
                .map(|cmd| PathBuf::from(cmd.get_program()))
                .unwrap_or_default(),
        );
        if self.identity.as_ref() != Some(&identity) {
            *self = Self {
                identity: Some(identity),
                words: std::mem::take(&mut self.words),
                ..Default::default()
            };
            if !matches!(
                action,
                "installed" | "disk-refresh" | "discover" | "add" | "sources"
            ) {
                self.load(root, Section::Installed)?;
                bail!("The active profile or game version changed. Select the mod again.")
            }
        }
        if action == "disk-refresh"
            && (self.review.is_some()
                || !self.pending_permissions.is_empty()
                || self.section != Section::Installed
                || self.showing_details
                || self.showing_settings)
        {
            // (a change on disk must not take a review, a page or a permission question from the player)
            return Ok(());
        }
        if action != "confirm" && action != "disk-refresh" {
            self.pending_permissions.clear();
            self.review = None;
        }
        match action {
            "disk-refresh" => {
                let selected = self
                    .rows
                    .get(self.selection)
                    .map(|r| (r["id"].clone(), r["path"].clone()));
                self.load(root, Section::Installed)?;
                if let Some((id, path)) = selected
                    && let Some(i) = self
                        .rows
                        .iter()
                        .position(|r| r["id"] == id && r["path"] == path)
                {
                    self.select(i);
                }
                return Ok(());
            }
            "installed" => return self.load(root, Section::Installed),
            "discover" if self.basic => return self.load(root, Section::Installed),
            "close-sheet" => return self.load(root, Section::Discover),
            "discover" | "search" => {
                self.query = if action == "search" {
                    entry.to_owned()
                } else {
                    String::new()
                };
                return self.load(root, Section::Discover);
            }
            "sources" => return self.load(root, Section::Sources),
            "more" => return self.load_more(root),
            "confirm" => return self.confirm(root),
            "cancel" => return Ok(()),
            "back-to-list" => {
                self.showing_details = false;
                self.showing_settings = false;
                return Ok(());
            }
            "add" => return self.add(root, path.context("Choose a mod to add.")?),
            "add-source" => return self.add_source(root, entry),
            _ => (),
        }
        let row = self
            .rows
            .get(self.selection)
            .context("Choose a mod first.")?
            .clone();
        if self.basic && self.section == Section::Installed {
            match action {
                "toggle" | "import" if row["loose"] == true => {
                    return self.review_loose(root, Path::new(field(&row, "folder")));
                }
                "toggle" => {
                    let folder = row["folder"]
                        .as_str()
                        .context("This mod has no profile folder.")?;
                    super::local::set_switch(
                        &players::current_dir(root)?,
                        Path::new(folder),
                        row["on"] == false,
                    )?;
                    self.changed_switch.push(field(&row, "id").to_owned());
                    let index = self.selection;
                    self.load(root, Section::Installed)?;
                    if index < self.rows.len() {
                        self.select(index);
                    }
                    return Ok(());
                }
                "details" => return self.details(root, &row),
                _ => bail!("This action needs the builder's full mod tools."),
            }
        }
        if self.section == Section::Sources {
            return self.source_action(root, action, &row);
        }
        // (on Discover, an installed mod's switch, settings and order are the profile's own reading of it)
        let row = match self.installed_row(&row) {
            Some(own)
                if self.section == Section::Discover && matches!(action, "toggle" | "settings") =>
            {
                own.clone()
            }
            _ => row,
        };
        let id = word(field(&row, "id"))?;
        match action {
            "toggle" => {
                if super::view::always_on(&row) {
                    bail!(self.words.t("This built-in mod is required: it stays on."));
                }
                if !on(&row) && row["trust"]["asks"] == true {
                    return self.review_code(root, &row);
                }
                self.code_pending = has_code(&row);
                return self.change(
                    root,
                    &args(&[
                        if row["on"] == true {
                            "disable"
                        } else {
                            "enable"
                        },
                        id,
                    ]),
                );
            }
            "up" | "down" => {
                ensure!(
                    row["system"] != true,
                    "{}",
                    self.words
                        .t("Built-in mods load first and keep their place.")
                );
                self.code_pending = has_code(&row);
                return self.change(
                    root,
                    &args(&["order", id, if action == "up" { "--up" } else { "--down" }]),
                );
            }
            "remove" if self.section == Section::Discover => return self.uninstall(root, id),
            "remove" => self.review_remove(&row)?,
            "install" | "update" => return self.install(root, &row, action == "update"),
            "unpin" => return self.change(root, &args(&["unpin", id])),
            "settings" => {
                if self.showing_settings {
                    self.showing_settings = false;
                    return Ok(());
                }
                return self.load_settings(root);
            }
            "fix-dependency" => {
                match self
                    .dependency
                    .take()
                    .context("Select a mod with an unmet dependency.")?
                {
                    Dependency::Enable(ids) => return self.switch_on(root, &ids),
                    Dependency::Find(name) => {
                        self.query = word(&name)?.to_owned();
                        return self.load(root, Section::Discover);
                    }
                }
            }
            "allow" => return self.review_code(root, &row),
            "details" => return self.details(root, &row),
            _ => bail!("Unrecognized mod action."),
        }
        Ok(())
    }
}

/// An emulator mod's parts, as the review lists them.
fn emu_parts(emu: &pick::Emu) -> Vec<&'static str> {
    let mut parts = Vec::new();
    if emu.romfs {
        parts.push("romfs");
    }
    if emu.exefs {
        parts.push("exefs");
    }
    parts
}
