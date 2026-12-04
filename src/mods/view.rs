//! What the page shows of the builder's documents: each row, the selected mod's lines, and the list's notes. Every fact is
//! the builder's (`installed`, `resolve`, `search`, `details`, `permissions`); only the words are the launcher's.
use super::{
    Dependency, Part, Screen, Section,
    builder::{args, field, name, names, word},
};
use crate::{MainWindow, ModRow, Mods, RepoCard};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use slint::{ComponentHandle, ModelRc};
use std::{ffi::OsString, path::Path};

/// Its name: the manifest's, else its folder's (an owner in front, `local/FastText`, left out).
pub(super) fn shown_name(row: &Value) -> &str {
    if let Some(name) = row["manifest"]["name"].as_str().filter(|s| !s.is_empty()) {
        return name;
    }
    let all = name(row);
    all.rsplit('/').next().unwrap_or(all)
}

/// The first letters of a name's first two words, in capitals.
pub(super) fn initials(name: &str) -> String {
    name.split(|c: char| !c.is_alphanumeric())
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

/// On at the next start: switched on, and its code not waiting for its warning.
pub(super) fn on(row: &Value) -> bool {
    row["on"] == true && row["trust"]["asks"] != true
}

/// A mod that asks to load last (its manifest's `order`): the builder keeps it below the others.
pub(super) fn loads_last(row: &Value) -> bool {
    field(&row["manifest"], "order") == "last"
}

/// A built-in mod: Longshot's own, accepted and granted what it lists (the builder's `native` and `build.code` of
/// `system` say how it ships, not a risk the player takes).
fn builtin(row: &Value) -> bool {
    row["system"] == true
}

/// A built-in mod the game always loads: the builder's `required` (or a manifest whose switch is "always"). The launcher
/// keeps no list of its own.
pub(super) fn always_on(row: &Value) -> bool {
    builtin(row)
        && (row["required"] == true || field(&row["manifest"]["switch"], "enabled") == "always")
}

fn native(row: &Value) -> bool {
    row["native"] == true && !builtin(row)
}

fn unsafe_tier(row: &Value) -> bool {
    !builtin(row) && !names(&row["trust"]["unsafe"]["required"]).is_empty()
        || native(row)
        || is_sites(&row["manifest"]["sites"])
}

fn is_sites(sites: &Value) -> bool {
    match sites {
        Value::Bool(b) => *b,
        Value::Object(_) | Value::Array(_) | Value::String(_) => true,
        _ => false,
    }
}

pub(super) fn has_code(row: &Value) -> bool {
    !builtin(row) && row["code_hash"].is_string()
        || row["build"]["code"].as_str().is_some_and(|c| c != "none")
}

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or(0)
}

fn required(dep: &Value) -> bool {
    matches!(field(dep, "kind"), "required" | "unordered")
}

impl Screen {
    /// The profile's own reading of a row's mod: the row itself on Installed, `installed`'s entry on Discover.
    pub(super) fn installed_row<'a>(&'a self, row: &'a Value) -> Option<&'a Value> {
        match self.section {
            Section::Installed if !row.is_null() => Some(row),
            Section::Discover => self
                .profile_mods
                .iter()
                .find(|m| m["id"] == row["id"] && !row["id"].is_null()),
            _ => None,
        }
    }

    pub(super) fn selected(&self) -> &Value {
        self.rows.get(self.selection).unwrap_or(&Value::Null)
    }

    /// A line saying what a mod is, for the row.
    fn describe(&self, row: &Value) -> String {
        let m = &row["manifest"];
        let c = &row["content"];
        let key = if native(row) {
            "Brings native code that the build compiles into the game."
        } else if is_sites(&m["sites"]) {
            "Hooks into the game's own code."
        } else if m["exports"].as_array().is_some_and(|e| !e.is_empty()) {
            "A library other mods build on."
        } else if m["runtime"].is_string() {
            "A script the game runs, with the permissions you give it."
        } else if count(&c["exefs_patches"]) > 0 || count(&c["modules"]) > 0 {
            "Changes the game's code. A build puts it into the game."
        } else if count(&c["romfs_files"]) > 0 || c["romfs_more"] == true {
            "Replaces or adds to the game's files."
        } else if count(&c["cheats"]) > 0 {
            "Cheats made for an emulator."
        } else {
            return String::new();
        };
        self.words.t(key)
    }

    /// Its kinds, one name each: Script, Library, Files, Code patch, Code module, Cheats, Unsafe.
    fn chips(&self, row: &Value) -> Vec<String> {
        let w = &self.words;
        let m = &row["manifest"];
        let c = &row["content"];
        let mut chips = Vec::new();
        if m["runtime"].is_string() {
            chips.push(w.t("Script"));
        }
        if m["exports"].as_array().is_some_and(|e| !e.is_empty()) {
            chips.push(w.t("Library"));
        }
        if count(&c["romfs_files"]) > 0 || c["romfs_more"] == true {
            chips.push(w.t("Files"));
        }
        if count(&c["exefs_patches"]) > 0 {
            chips.push(w.t("Code patch"));
        }
        if count(&c["modules"]) > 0 {
            chips.push(w.t("Code module"));
        }
        if count(&c["cheats"]) > 0 {
            chips.push(w.t("Cheats"));
        }
        chips
    }

    /// Whether the selected mod, one of the player's own, can take the place `to`: another of theirs, on its side of the
    /// line between the mods that load last and the others.
    pub(super) fn can_move(&self, to: Option<usize>) -> bool {
        let row = self.selected();
        !row.is_null()
            && !builtin(row)
            && to
                .and_then(|i| self.rows.get(i))
                .is_some_and(|other| !builtin(other) && loads_last(other) == loads_last(row))
    }

    /// Its safety tag: Built in (Longshot's own), Unsafe (the unsafe tier, hook sites, native code), Review… (its code
    /// waits for its warning), else none.
    fn safety(&self, row: &Value) -> String {
        let w = &self.words;
        if builtin(row) {
            w.t("Built in")
        } else if unsafe_tier(row) {
            w.t("Unsafe")
        } else if row["trust"]["asks"] == true {
            w.t("Review…")
        } else {
            String::new()
        }
    }

    /// What needs the player's eye: the unsafe tier, code waiting for its warning, a refused mod.json, a patch that cannot
    /// be applied, why the game does not load it (the builder's `why`).
    fn caution(&self, row: &Value) -> Vec<String> {
        let w = &self.words;
        let mut notes = Vec::new();
        if native(row) {
            notes.push(w.t("Unsafe, native code: runs as you, with full access to your PC, only for mods whose source you trust."));
        } else if !builtin(row) && is_sites(&row["manifest"]["sites"]) {
            notes.push(w.t("Unsafe: full access to the running game, only for mods you trust. Its own hook sites (sites.toml), built into the game."));
        }
        let missing = names(&row["trust"]["unsafe"]["missing"]);
        if !missing.is_empty() {
            notes.push(w.f(
                "It needs what you have not granted: {0}.",
                &[&missing.join(", ")],
            ));
        }
        if row["trust"]["asks"] == true {
            notes.push(w.t("Changes the game's code. Off until you accept its warning."));
        }
        let problem = &row["manifest_problem"];
        if let Some(bad) = problem["text"].as_str() {
            let at = field(problem, "field");
            let said = if at.is_empty() {
                bad.to_owned()
            } else {
                format!("{at}: {bad}")
            };
            notes.push(w.f(
                "Its mod.json cannot be read ({0}), so it is a local mod by its folder's name.",
                &[&said],
            ));
        }
        let build = &row["build"];
        if count(&build["exefs"]["bad"]) > 0 {
            notes.push(
                build["exefs"]["note"]
                    .as_str()
                    .map_or_else(|| w.t("A code patch cannot be applied."), str::to_owned),
            );
        }
        if field(row, "state") == "broken" && problem["text"].is_null() {
            let why = field(row, "why");
            if !why.is_empty() {
                notes.push(why.to_owned());
            }
        }
        if field(row, "state") == "missing" {
            notes.push(
                w.t("Its files are not there: install it again, or remove it from this profile."),
            );
        }
        notes
    }

    /// How its code stands against the build (`build`: what the last build put in).
    fn build_note(&self, row: &Value) -> Vec<String> {
        let w = &self.words;
        let mut notes = Vec::new();
        if has_code(row) {
            notes.push(w.t("Built into the game: takes effect after the next build."));
        }
        let b = &row["build"];
        if b.is_object() {
            let is_on = row["on"] == true;
            let waiting = count(&b["exefs"]["waiting"]) as usize;
            if is_on && waiting > 0 {
                notes.push(w.p(
                    waiting,
                    "1 code patch is not in the game yet: build this version again to apply it.",
                    "{0} code patches are not in the game yet: build this version again to apply them.",
                    &[],
                ));
            } else if !is_on && waiting > 0 {
                notes.push(w.t("Its code patches are not applied while it is off."));
            }
            if !is_on && count(&b["exefs"]["built"]) > 0 {
                notes.push(w.t("Its code stays in the game until it is built again."));
            }
            if is_on && field(b, "code") == "built" && b["needs_build"] != true {
                notes.push(w.t("Its code patches are in this build."));
            }
            let other = count(&b["exefs"]["other"]) as usize;
            if other > 0 {
                notes.push(w.p(
                    other,
                    "1 code patch is for another version of the game.",
                    "{0} code patches are for another version of the game.",
                    &[],
                ));
            }
            if field(b, "code") == "left" && !field(b, "held").is_empty() {
                notes.push(field(b, "held").to_owned());
            }
        }
        notes
    }

    /// Why it will not load at the next start, and the system mods it runs without (`resolve`).
    fn deps_note(&self, row: &Value) -> Vec<String> {
        let w = &self.words;
        let mut notes = Vec::new();
        if !on(row) {
            return notes;
        }
        let id = field(row, "id");
        if let Some(off) = self.off_of(id) {
            notes.push(w.f("It will not load: {0}", &[field(off, "text")]));
        }
        for need in self.needs_of(id) {
            let dep = &need["dep"];
            if field(dep, "id").starts_with("system/")
                && !required(dep)
                && field(need, "state") != "loads"
            {
                notes.push(w.f(
                    "It runs without {0}, which does not run: its calls to it are refused (not-running).",
                    &[field(dep, "id")],
                ));
            }
        }
        notes
    }

    pub(super) fn off_of(&self, id: &str) -> Option<&Value> {
        self.resolution["off"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|o| o["id"] == id)
    }

    pub(super) fn needs_of(&self, id: &str) -> Vec<&Value> {
        self.resolution["needs"][id]
            .as_array()
            .into_iter()
            .flatten()
            .collect()
    }

    /// An installed mod's lines for the side card.
    pub(super) fn installed_detail(&self, row: &Value) -> String {
        let w = &self.words;
        let mut lines = vec![self.describe(row)];
        if row["system"] == true {
            lines.push(if always_on(row) {
                w.t("Required: always on.")
            } else {
                field(row, "why").to_owned()
            });
            let id = field(row, "id");
            if row["on"] != true {
                let by: Vec<&str> = self.resolution["needs"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, needs)| {
                        needs
                            .as_array()
                            .into_iter()
                            .flatten()
                            .any(|n| n["dep"]["id"] == id && required(&n["dep"]))
                    })
                    .map(|(k, _)| k.as_str())
                    .collect();
                if !by.is_empty() {
                    lines.push(w.f(
                        "Needed by {0}, which will not load while it is off.",
                        &[&by.join(", ")],
                    ));
                }
            }
        }
        lines.push(self.caution(row).join(" "));
        if row["trust"]["asks"] != true {
            lines.push(self.build_note(row).join(" "));
        }
        lines.push(self.deps_note(row).join(" "));
        let reads = names(&row["manifest"]["reads"]);
        if !reads.is_empty() {
            let reads: Vec<String> = reads.iter().map(|r| r.replace(':', " › ")).collect();
            lines.push(w.f(
                "Reads, never changes, these settings of other mods: {0}.",
                &[&reads.join(", ")],
            ));
        }
        let asks = names(&row["manifest"]["permissions"]["required"]);
        if !asks.is_empty() {
            lines.push(w.f("Asks for: {0}.", &[&w.permissions(asks, &self.permissions)]));
        }
        if let Some(version) = row["update"]["version"].as_str() {
            let from = field(row, "source");
            let update = w.f("Update to {0}", &[version]);
            lines.push(if from.is_empty() {
                update
            } else {
                format!("{update}. {}", w.f("From {0}.", &[from]))
            });
        }
        if let Some(pinned) = row["pinned"].as_str() {
            lines.push(w.f("Pinned to {0} in this profile.", &[pinned]));
        }
        lines.retain(|l| !l.trim().is_empty());
        lines.join("\n\n")
    }

    /// A row of Discover.
    pub(super) fn description(&self, row: &Value, section: Section) -> String {
        let w = &self.words;
        let mut lines: Vec<String> = Vec::new();
        let mut add = |text: String| {
            if !text.is_empty() {
                lines.push(text);
            }
        };
        add(field(row, "summary").to_owned());
        if section == Section::Discover {
            {
                let url = field(row, "source");
                let source = self
                    .source_names
                    .iter()
                    .find(|(u, _)| u == url)
                    .map_or(url, |(_, n)| n.as_str());
                add(if row["from_repo"] == false {
                    w.f("From {0}, not from a repo", &[source])
                } else if !source.is_empty() {
                    w.f("From {0}", &[source])
                } else {
                    String::new()
                });
                let others = names(&row["clash"]);
                if !others.is_empty() {
                    add(w.f(
                        "Also offered by {0}: your source order takes this one.",
                        &[&others.join(", ")],
                    ));
                }
                if row["replaces_game_files"] == true {
                    add(w.t("Replaces game files"));
                }
                if let Some(v) = row["installed"].as_str() {
                    add(w.f("Installed: {0}", &[v]));
                }
                add(row["licence"]
                    .as_str()
                    .map_or_else(|| w.t("no licence stated"), str::to_owned));
            }
        }
        lines.join("\n\n")
    }

    /// A release's sections: what it asks for in the permissions' words, what it needs, its licence.
    pub(super) fn release_parts(&self, release: &Value) -> Vec<Part> {
        let w = &self.words;
        let mut parts = Vec::new();
        let permissions = names(&release["permissions"]);
        parts.push(if permissions.is_empty() {
            Part::new(
                w.t("IT ASKS FOR"),
                "text",
                vec![w.t("Asks for no permission.")],
            )
        } else {
            let mut all = permissions.clone();
            all.sort_by_key(|p| !p.starts_with("net"));
            Part::new(
                w.t("IT ASKS FOR"),
                "list",
                all.iter()
                    .map(|p| upper_first(&w.permission(p, &self.permissions)))
                    .collect(),
            )
        });
        let needs = names(&release["dependencies"]);
        if !needs.is_empty() {
            parts.push(Part::new(
                w.t("IT NEEDS"),
                "list",
                needs.iter().map(|d| (*d).to_owned()).collect(),
            ));
        }
        let mut notes = Vec::new();
        if release["fits"] == false {
            notes.push(w.t("Does not run on this version of the game."));
        }
        if release["withdrawn"] == true {
            notes.push(w.t("Withdrawn: never installed, updated to or taken as a dependency."));
        }
        if !notes.is_empty() {
            parts.push(Part::new(w.t("NOTE"), "text", notes));
        }
        if let Some(licence) = release["licence"].as_str() {
            parts.push(Part::new(w.t("LICENCE"), "chips", vec![licence.to_owned()]));
        }
        parts
    }

    /// A Discover row's sections for the side panel.
    pub(super) fn discover_parts(&self, row: &Value) -> Vec<Part> {
        let w = &self.words;
        let mut parts = Vec::new();
        if let Some(about) = about(&[row]) {
            parts.push(Part::new(w.t("ABOUT"), "text", vec![about]));
        }
        let url = field(row, "source");
        if !url.is_empty() {
            let from = self
                .source_names
                .iter()
                .find(|(u, _)| u == url)
                .map_or(url, |(_, n)| n.as_str());
            let mut lines = vec![from.to_owned()];
            let clash = names(&row["clash"]);
            if !clash.is_empty() {
                lines.push(w.f(
                    "Also offered by {0}: your source order takes this one.",
                    &[&clash.join(", ")],
                ));
            }
            parts.push(Part::new(w.t("FROM"), "text", lines));
        }
        let mut notes = Vec::new();
        if row["replaces_game_files"] == true {
            notes.push(w.t("Replaces game files"));
        }
        if let Some(v) = row["installed"].as_str() {
            notes.push(w.f("Installed: {0}", &[v]));
        }
        if !notes.is_empty() {
            parts.push(Part::new(w.t("NOTE"), "text", notes));
        }
        parts.extend(self.source_link(source_code(row)));
        if let Some(licence) = row["licence"].as_str() {
            parts.push(Part::new(w.t("LICENCE"), "chips", vec![licence.to_owned()]));
        }
        parts
    }

    /// An installed mod's side card: what it is (its manifest's description), the page's lines about it, where its
    /// source is, its licence.
    pub(super) fn installed_parts(&self, row: &Value) -> Vec<Part> {
        let w = &self.words;
        let mut parts = Vec::new();
        if let Some(about) = about(&[&row["manifest"], row]) {
            parts.push(Part::new(w.t("ABOUT"), "text", vec![about]));
        }
        let detail = self.installed_detail(row);
        parts.push(Part::new(
            String::new(),
            "text",
            detail.split("\n\n").map(str::to_owned).collect(),
        ));
        parts.extend(self.source_link(source_code(row)));
        if let Some(licence) = row["manifest"]["licence"]
            .as_str()
            .or(row["licence"].as_str())
        {
            parts.push(Part::new(w.t("LICENCE"), "chips", vec![licence.to_owned()]));
        }
        parts
    }

    /// The SOURCE CODE section: a link the player opens in the browser, when the mod gives an https:// address.
    pub(super) fn source_link(&self, url: Option<&str>) -> Option<Part> {
        let url = url.filter(|u| link_ok(u))?;
        Some(Part::new(
            self.words.t("SOURCE CODE"),
            "link",
            vec![url.to_owned(), shown_link(url)],
        ))
    }

    /// One release of `mod details`: its version, what it asks for in the permissions' words, its fit, where it comes from.
    pub(super) fn release_details(&self, release: &Value) -> String {
        let w = &self.words;
        let mut title = field(release, "version").to_owned();
        if release["prerelease"] == true {
            title.push_str(&format!(" · {}", w.t("Pre-release")));
        }
        if release["unsafe"] == true {
            title.push_str(&format!(" · {}", w.t("Unsafe")));
        } else if release["replaces_game_files"] == true {
            title.push_str(&format!(" · {}", w.t("Replaces game files")));
        }
        let mut lines = vec![title];
        let permissions = names(&release["permissions"]);
        lines.push(if permissions.is_empty() {
            w.t("Asks for no permission.")
        } else {
            w.f(
                "Asks for: {0}.",
                &[&w.permissions(permissions, &self.permissions)],
            )
        });
        let dependencies = names(&release["dependencies"]);
        if !dependencies.is_empty() {
            lines.push(w.f("Needs: {0}.", &[&dependencies.join(", ")]));
        }
        if release["fits"] == false {
            lines.push(w.t("Does not run on this version of the game."));
        }
        if release["withdrawn"] == true {
            lines.push(w.t("Withdrawn: never installed, updated to or taken as a dependency."));
        }
        if let Some(licence) = release["licence"].as_str() {
            lines.push(licence.to_owned());
        }
        lines.join("\n")
    }

    /// Under the list: the list file's state, the folders left out by name, the load order, what will not load, the build.
    pub(super) fn page_notes(&self) -> String {
        let w = &self.words;
        if self.section != Section::Installed {
            return String::new();
        }
        let mut notes = Vec::new();
        let list = &self.installed["list"];
        if field(list, "state") == "not-a-list" {
            notes.push(w.t("This profile's list cannot be read as a list of mods, so every mod is on. The next change writes a new list."));
        }
        let old: Vec<&str> = names(&list["old_lists"])
            .into_iter()
            .map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p))
            .collect();
        if !old.is_empty() {
            notes.push(w.f(
                "The game folder still has lists from before profiles ({0}): neither the game nor the build reads them.",
                &[&old.join(", ")],
            ));
        }
        let skipped: Vec<&str> = self.installed["skipped"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                let p = field(s, "path").trim_end_matches(['/', '\\']);
                p.rsplit(['/', '\\']).next().unwrap_or(p)
            })
            .collect();
        if !skipped.is_empty() {
            notes.push(w.f(
                "Left out by their names (starting with - or _): {0}.",
                &[&skipped.join(", ")],
            ));
        }
        let off: Vec<&str> = self.resolution["off"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|o| field(o, "text"))
            .collect();
        if !off.is_empty() {
            notes.push(format!(
                "{} {}",
                w.p(
                    off.len(),
                    "1 mod that is on will not load: the game starts without it.",
                    "{0} mods that are on will not load: the game starts without them.",
                    &[],
                ),
                off.join(" ")
            ));
        }
        if self.code_changed
            || self
                .rows
                .iter()
                .any(|m| m["on"] == true && m["build"]["needs_build"] == true)
        {
            notes.push(w.t("A mod that changes the game's code was added, switched or moved. Its code is built into the game: build this version again (Update, or Build another version, on the home page) for it to take effect."));
        }
        notes.join("\n")
    }

    pub(super) fn select(&mut self, index: usize) {
        self.selection = index;
        self.review = None;
        self.pending_permissions.clear();
        self.details.clear();
        self.showing_details = false;
        self.showing_settings = false;
        self.settings.clear();
        self.detail_parts.clear();
        let id = field(self.selected(), "id").to_owned();
        self.dependency = self
            .switch_on
            .iter()
            .find(|(m, _)| *m == id)
            .map(|(_, ids)| Dependency::Enable(ids.clone()))
            .or_else(|| self.to_get(&id).map(Dependency::Find));
    }

    /// A required dependency of a mod that will not load that no installed mod gives (missing, or at a version that does
    /// not fit), and no built-in one: got from the sources.
    fn to_get(&self, id: &str) -> Option<String> {
        if self.section != Section::Installed || self.off_of(id).is_none() {
            return None;
        }
        self.needs_of(id)
            .into_iter()
            .find(|n| {
                required(&n["dep"])
                    && matches!(field(n, "state"), "missing" | "wrong-version")
                    && !field(&n["dep"], "id").starts_with("system/")
            })
            .map(|n| field(&n["dep"], "id").to_owned())
    }

    pub(super) fn category(&mut self, index: usize) {
        let Some(category) = self.categories.get(index) else {
            return;
        };
        self.category = index;
        self.rows = self
            .catalog
            .iter()
            .filter(|r| {
                index == 0
                    || names(&r["categories"])
                        .iter()
                        .chain(names(&r["tags"]).iter())
                        .any(|c| c.eq_ignore_ascii_case(category))
            })
            .cloned()
            .collect();
        self.select(0);
    }

    /// Discover's `search`: only what fits this game, a hundred a page, its words after `--` so one that starts with a
    /// dash is text to the builder, not an option.
    fn search_command(&self, page: usize) -> Vec<OsString> {
        let mut cmd = args(&["search", "--fits", "--per-page", "100", "--page"]);
        cmd.push(page.to_string().into());
        let words: Vec<&str> = self
            .query
            .split_whitespace()
            .filter(|w| !w.contains('\0'))
            .collect();
        if !words.is_empty() {
            cmd.push("--".into());
            cmd.extend(words.into_iter().map(OsString::from));
        }
        cmd
    }

    /// The next page of Discover's results, added to the ones shown (the category and the selection kept).
    pub(super) fn load_more(&mut self, root: &Path) -> Result<()> {
        ensure!(
            self.section == Section::Discover && self.catalog.len() < self.total,
            "There are no more mods to show."
        );
        let next = self.page + 1;
        let (data, _) = self.run(root, &self.search_command(next))?;
        let more = data["mods"]
            .as_array()
            .context("The builder returned an unreadable mod list.")?;
        if more.is_empty() {
            // (the builder's count was too high: nothing more to ask for)
            self.total = self.catalog.len();
            return Ok(());
        }
        self.page = next;
        self.total = data["total"].as_u64().map_or(self.total, |t| t as usize);
        self.catalog.extend(more.iter().cloned());
        let (selection, category) = (self.selection, self.category);
        self.category(category);
        self.select(selection.min(self.rows.len().saturating_sub(1)));
        Ok(())
    }

    pub(super) fn load(&mut self, root: &Path, section: Section) -> Result<()> {
        self.section = section;
        self.rows.clear();
        self.catalog.clear();
        self.categories.clear();
        self.category = 0;
        self.switch_on.clear();
        self.select(0);
        self.page = 0;
        self.total = 0;
        if self.permissions.is_empty()
            && let Ok((table, _)) = self.run(root, &args(&["permissions"]))
        {
            self.permissions = super::words::Permissions::parse(&table);
        }
        let cmd = match section {
            Section::Installed => args(&["installed"]),
            Section::Discover => self.search_command(0),
            Section::Sources => args(&["source", "list"]),
        };
        let (data, notes) = match self.run(root, &cmd) {
            Ok(reply) => {
                self.basic = false;
                reply
            }
            Err(e) if e.is::<super::builder::MissingTools>() => {
                self.basic = true;
                if section == Section::Installed {
                    self.rows = super::local::installed_rows(&crate::players::current_dir(root)?)?;
                } else {
                    self.section = Section::Installed;
                    self.rows = super::local::installed_rows(&crate::players::current_dir(root)?)?;
                }
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let rows = if section == Section::Sources {
            &data
        } else {
            &data["mods"]
        };
        self.rows = rows
            .as_array()
            .context("The builder returned an unreadable mod list.")?
            .clone();
        if matches!(section, Section::Installed | Section::Discover)
            && let Ok((list, _)) = self.run(root, &args(&["source", "list"]))
        {
            self.source_names = list
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| (field(s, "url").to_owned(), name(s).to_owned()))
                .collect();
        }
        // (the builder's notes repeat its rows as text: the page shows the rows)
        let _ = notes;
        match section {
            Section::Installed => {
                self.installed = data;
                self.profile_mods = self.rows.clone();
                // (once the builder says what needs a build, the page says no more than it does)
                if self
                    .rows
                    .iter()
                    .any(|r| r["build"]["needs_build"].is_boolean())
                    && !self.rows.iter().any(|r| r["build"]["needs_build"] == true)
                {
                    self.code_changed = false;
                }
                // (the player's own mods in load order, then the built-in ones as a group of their own)
                self.rows.sort_by_key(builtin);
                self.resolution = match self.run(root, &args(&["resolve"])) {
                    Ok((r, _)) => r,
                    Err(error) => {
                        self.message = self.say(&error);
                        self.failed = true;
                        Value::Null
                    }
                };
                self.preview_needs(root);
            }
            Section::Discover => {
                self.total = data["total"]
                    .as_u64()
                    .map_or(self.rows.len(), |t| t as usize);
                if let Ok((own, _)) = self.run(root, &args(&["installed"])) {
                    self.profile_mods = own["mods"].as_array().cloned().unwrap_or_default();
                }
                self.catalog = self.rows.clone();
                self.categories.push(self.words.t("All categories"));
                let mut available = std::collections::BTreeSet::new();
                if let Ok((tags, _)) = self.run(root, &args(&["tags"])) {
                    for key in ["categories", "tags"] {
                        for t in tags[key].as_array().into_iter().flatten() {
                            available.insert(field(t, "name").to_owned());
                        }
                    }
                } else {
                    for r in &self.rows {
                        available.extend(names(&r["categories"]).into_iter().map(str::to_owned));
                    }
                }
                available.remove("");
                self.categories.extend(available);
            }
            Section::Sources => {
                let bad: Vec<String> = self
                    .rows
                    .iter()
                    .filter_map(|s| {
                        s["error"]
                            .as_str()
                            .map(|e| self.words.f("{0} could not be read: {1}", &[name(s), e]))
                    })
                    .collect();
                if !bad.is_empty() {
                    self.failed = true;
                    self.message = bad.join(" ");
                }
            }
        }
        self.select(0);
        Ok(())
    }

    /// "Switch on what it needs", worked out by the game's resolver: `resolve --on` its required dependencies that are
    /// off, then theirs the preview says are off too (three rounds at most), offered only when the preview has it load.
    fn preview_needs(&mut self, root: &Path) {
        let mut found = Vec::new();
        for row in &self.rows {
            let id = field(row, "id");
            if !on(row) || self.off_of(id).is_none() {
                continue;
            }
            let mut ids: Vec<String> = self
                .needs_of(id)
                .into_iter()
                .filter(|n| required(&n["dep"]) && field(n, "state") == "off")
                .map(|n| field(&n["dep"], "id").to_owned())
                .collect();
            if ids.is_empty() {
                continue;
            }
            for _ in 0..3 {
                let Ok(cmd) = preview_args(&ids) else { break };
                let Ok((r, _)) = self.run(root, &cmd) else {
                    break;
                };
                if names(&r["order"]).contains(&id) {
                    found.push((id.to_owned(), ids));
                    break;
                }
                let more: std::collections::BTreeSet<String> = ids
                    .iter()
                    .map(String::as_str)
                    .chain([id])
                    .flat_map(|m| r["needs"][m].as_array().into_iter().flatten())
                    .filter(|n| required(&n["dep"]) && field(n, "state") == "off")
                    .map(|n| field(&n["dep"], "id").to_owned())
                    .filter(|d| !ids.contains(d))
                    .collect();
                if more.is_empty() {
                    break;
                }
                ids.extend(more);
            }
        }
        self.switch_on = found;
    }

    pub(super) fn paint(&self, ui: &MainWindow) {
        let w = &self.words;
        let m = ui.global::<Mods>();
        m.set_basic(self.basic);
        // (the repositories are a sheet over Discover: the page under it keeps what it showed)
        m.set_sheet_open(self.section == Section::Sources);
        if self.section == Section::Sources {
            let rows = self.rows.iter().map(|r| self.row(r)).collect::<Vec<_>>();
            m.set_sheet_rows(ModelRc::from(rows.as_slice()));
            m.set_sheet_card(self.repository_card());
            m.set_sheet_index(if self.rows.is_empty() {
                -1
            } else {
                self.selection as i32
            });
            self.paint_review(ui);
            m.set_status(self.message.as_str().into());
            m.set_status_error(self.failed && !self.message.is_empty());
            return;
        }
        m.set_section(self.section.name().into());
        m.set_has_sources(!self.source_names.is_empty());
        m.set_can_load_more(self.section == Section::Discover && self.catalog.len() < self.total);
        m.set_categories(ModelRc::from(
            self.categories
                .iter()
                .map(slint::SharedString::from)
                .collect::<Vec<_>>()
                .as_slice(),
        ));
        m.set_category_index(self.category as i32);
        m.set_active_profile(
            self.identity
                .as_ref()
                .map_or_else(slint::SharedString::default, |(profile, _)| {
                    profile.to_string_lossy().as_ref().into()
                }),
        );
        m.set_index(if self.rows.is_empty() {
            -1
        } else {
            self.selection as i32
        });
        let rows = self.rows.iter().map(|r| self.row(r)).collect::<Vec<_>>();
        m.set_rows(ModelRc::from(rows.as_slice()));
        let (own, system): (Vec<ModRow>, Vec<ModRow>) =
            rows.iter().cloned().partition(|r| !r.system);
        m.set_own_rows(ModelRc::from(own.as_slice()));
        m.set_system_rows(ModelRc::from(system.as_slice()));
        let row = self.selected();
        m.set_selected_name(
            if self.section == Section::Installed {
                shown_name(row)
            } else {
                name(row)
            }
            .into(),
        );
        m.set_selected_author(field(&row["manifest"], "author").into());
        m.set_selected_system(row["system"] == true);
        m.set_selected_tags(ModelRc::from(
            match self.section {
                Section::Installed => self.chips(row),
                Section::Discover => names(&row["categories"])
                    .into_iter()
                    .chain(names(&row["tags"]))
                    .map(str::to_owned)
                    .collect(),
                _ => Vec::new(),
            }
            .into_iter()
            .map(slint::SharedString::from)
            .collect::<Vec<_>>()
            .as_slice(),
        ));
        m.set_selected_safety(
            if self.section == Section::Installed {
                self.safety(row)
            } else {
                String::new()
            }
            .into(),
        );
        let mine = self.installed_row(row);
        m.set_selected_installed(mine.is_some());
        m.set_selected_on(mine.is_some_and(on));
        m.set_selected_switchable(mine.is_some_and(|r| {
            if builtin(r) {
                !always_on(r) && field(r, "state") != "broken"
            } else {
                field(r, "state") != "missing"
            }
        }));
        let own = self.rows.iter().filter(|r| !builtin(r)).count();
        m.set_own_count(own as i32);
        m.set_own_split(
            self.rows
                .iter()
                .take(own)
                .position(loads_last)
                .unwrap_or(own) as i32,
        );
        m.set_any_last(self.section == Section::Installed && self.rows.iter().any(loads_last));
        m.set_own_place(if builtin(row) {
            0
        } else {
            self.selection as i32 + 1
        });
        m.set_can_earlier(self.can_move(self.selection.checked_sub(1)));
        m.set_can_later(self.can_move(self.selection.checked_add(1)));
        m.set_selected_pinned(row["pinned"].is_string());
        let needs = row["manifest"]["dependencies"].as_array().map(|deps| {
            deps.iter()
                .filter(|d| required(d))
                .map(|d| field(d, "id"))
                .collect::<Vec<_>>()
        });
        m.set_selected_needs(
            needs
                .map_or_else(String::new, |ids| {
                    if ids.is_empty() {
                        w.t("Nothing else")
                    } else {
                        ids.join(", ")
                    }
                })
                .into(),
        );
        m.set_needs_import(row["loose"] == true);
        m.set_selected_version(
            row["version"]
                .as_str()
                .or(row["latest"]["version"].as_str())
                .unwrap_or("")
                .into(),
        );
        m.set_update_version(field(&row["update"], "version").into());
        m.set_can_allow(
            row["trust"]["asks"] == true
                && !field(row, "code_hash").is_empty()
                && row["warning"].is_string(),
        );
        let settings = mine
            .and_then(|r| r["manifest"]["settings"].as_array())
            .map_or(0, Vec::len);
        m.set_settings_label(
            if settings == 0 {
                String::new()
            } else {
                w.p(settings, "1 setting", "{0} settings", &[])
            }
            .into(),
        );
        m.set_dependency_action(
            match &self.dependency {
                Some(Dependency::Enable(ids)) => {
                    w.f("Switch on what it needs ({0})", &[&ids.join(", ")])
                }
                Some(Dependency::Find(_)) => w.t("Get what it needs…"),
                None => String::new(),
            }
            .into(),
        );
        m.set_showing_details(self.showing_details);
        m.set_showing_settings(self.showing_settings);
        m.set_settings(ModelRc::from(self.setting_rows().as_slice()));
        m.set_full_detail(self.details.as_str().into());
        let text = if row.is_null() {
            match self.section {
                Section::Installed if self.basic => w.t("Add an extracted folder containing romfs or exefs. Before building with an ExeFS patch, the launcher asks for your approval."),
                Section::Installed => w.t("Discover mods from the repositories you follow, or add a .zip, .lsmod or mod folder from your computer."),
                Section::Sources => {
                    w.t("Add the address of a mod repository to inspect its contents and signing key.")
                }
                _ => w.t("Choose a mod to see its details."),
            }
        } else if self.section == Section::Installed {
            self.installed_detail(row)
        } else {
            self.description(row, self.section)
        };
        m.set_selected_detail(text.into());
        m.set_selected_parts(parts_model(&if row.is_null() {
            Vec::new()
        } else if self.section == Section::Discover {
            self.discover_parts(row)
        } else if self.section == Section::Installed {
            self.installed_parts(row)
        } else {
            Vec::new()
        }));
        m.set_detail_parts(parts_model(&self.detail_parts));
        m.set_notes(self.page_notes().into());
        self.paint_review(ui);
        m.set_status(self.message.as_str().into());
        m.set_status_error(self.failed && !self.message.is_empty());
    }

    fn paint_review(&self, ui: &MainWindow) {
        let w = &self.words;
        let m = ui.global::<Mods>();
        let review = self.review.as_ref();
        let permissions = !self.pending_permissions.is_empty();
        let text = if permissions {
            super::trust::descriptions(&self.pending_permissions)
        } else {
            review.map_or_else(String::new, |r| r.text.clone())
        };
        m.set_review(text.as_str().into());
        let review = review.filter(|_| !permissions);
        m.set_review_title(if permissions {
            w.t("Allow mod permissions?").into()
        } else {
            review.map_or("", |r| r.title.as_str()).into()
        });
        let parts: Vec<Part> = match review {
            Some(super::Review {
                source: Some(found),
                ..
            }) => {
                let mut parts = vec![Part::new(
                    format!(
                        "{}   ·   {}",
                        w.t("MODS IT LISTS"),
                        w.p(found.mods.len(), "1 mod", "{0} mods", &[])
                    ),
                    "chips",
                    found.mods.iter().map(|m| super::words::clean(m)).collect(),
                )];
                if !found.key.is_empty() {
                    parts.push(Part::new(
                        w.t("REPOSITORY KEY"),
                        "mono",
                        vec![super::words::clean(&found.key)],
                    ));
                    parts.push(Part::new(String::new(), "note", vec![w.t("Check this key with the repository's author: the builder accepts every later update only when it is signed with it.")]));
                } else {
                    parts.push(Part::new(
                        String::new(),
                        "note",
                        vec![w.t("This repository is unsigned. Its publisher cannot be verified.")],
                    ));
                }
                parts
            }
            Some(r) if !r.parts.is_empty() => r.parts.clone(),
            _ => vec![Part::new(
                String::new(),
                "text",
                text.split("\n\n")
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(str::to_owned)
                    .collect(),
            )],
        };
        m.set_review_parts(parts_model(&parts));
        m.set_review_subtitle(
            review
                .map(|r| {
                    r.source
                        .as_ref()
                        .map_or_else(|| r.subtitle.clone(), |f| super::words::clean(&f.host))
                })
                .unwrap_or_default()
                .into(),
        );
        m.set_review_initials(initials(review.map_or("", |r| r.subject.as_str())).into());
        let label = |pick: fn(&super::Review) -> &str, default: &str| -> slint::SharedString {
            review
                .map(pick)
                .filter(|k| !k.is_empty())
                .map_or_else(|| w.t(default), str::to_owned)
                .into()
        };
        m.set_review_keep(label(|r| r.keep.as_str(), "Cancel"));
        m.set_review_go(if permissions {
            w.t("Allow").into()
        } else {
            label(|r| r.go.as_str(), "Confirm")
        });
    }

    /// A row's small line above its name: its version and where it comes from.
    fn meta(&self, r: &Value) -> String {
        let w = &self.words;
        let source_name = |url: &str| {
            self.source_names
                .iter()
                .find(|(u, _)| u == url)
                .map_or_else(
                    || {
                        url.strip_prefix("https://")
                            .and_then(|u| u.split('/').next())
                            .unwrap_or(url)
                            .to_owned()
                    },
                    |(_, n)| n.clone(),
                )
        };
        let version = |v: &str| {
            if v.is_empty() {
                String::new()
            } else {
                format!("v{v}")
            }
        };
        let parts: Vec<String> = match self.section {
            Section::Installed => vec![
                version(field(r, "version")),
                if builtin(r) {
                    String::new()
                } else {
                    field(r, "id").to_owned()
                },
                if builtin(r) {
                    w.t("Built in")
                } else if !field(r, "source").is_empty() {
                    source_name(field(r, "source"))
                } else {
                    w.t("Your own")
                },
            ],
            Section::Discover => vec![
                version(field(&r["latest"], "version")),
                field(r, "id").to_owned(),
                source_name(field(r, "source")),
            ],
            Section::Sources => vec![
                field(r, "url")
                    .strip_prefix("https://")
                    .and_then(|u| u.split('/').next())
                    .unwrap_or("")
                    .to_owned(),
                r["mods"]
                    .as_u64()
                    .map_or_else(String::new, |n| w.p(n as usize, "1 mod", "{0} mods", &[])),
            ],
        };
        parts
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    /// The selected repository as its card: the builder's own fields (name, URL, count), and the key it showed.
    fn repository_card(&self) -> RepoCard {
        let Some(r) = self.rows.get(self.selection) else {
            return RepoCard::default();
        };
        let url = field(r, "url");
        let key = Some(field(r, "key"))
            .filter(|k| !k.is_empty())
            .or_else(|| self.source_keys.get(url).map(String::as_str))
            .unwrap_or("");
        let mut place = url.strip_prefix("https://").unwrap_or(url).split('/');
        let host = place.next().unwrap_or("");
        let owner = place.next().filter(|o| !o.contains('.')).unwrap_or("");
        let chars: Vec<char> = key.chars().collect();
        let short = if chars.len() > 24 {
            let head: String = chars[..14].iter().collect();
            let tail: String = chars[chars.len() - 6..].iter().collect();
            format!("{head}…{tail}")
        } else {
            key.to_owned()
        };
        RepoCard {
            name: name(r).into(),
            host: if owner.is_empty() {
                host.into()
            } else {
                format!("{host}/{owner}").into()
            },
            url: url.into(),
            mods: r["mods"]
                .as_u64()
                .map_or_else(String::new, |n| {
                    self.words.p(n as usize, "1 mod", "{0} mods", &[])
                })
                .into(),
            key: key.into(),
            key_short: short.into(),
            added: !url.is_empty() && url == self.added_source,
        }
    }

    fn row(&self, r: &Value) -> ModRow {
        let w = &self.words;
        let installed = self.section == Section::Installed;
        let title = if installed { shown_name(r) } else { name(r) };
        let initials = initials(title);
        let detail = if installed {
            self.describe(r)
        } else {
            ["summary", "emulator"]
                .iter()
                .find_map(|k| r[k].as_str().filter(|s| !s.is_empty()))
                .unwrap_or("")
                .to_owned()
        };
        let badge = match self.section {
            Section::Installed if r["loose"] == true => w.t("Needs import"),
            Section::Installed if r["trust"]["asks"] == true => w.t("Review…"),
            Section::Installed if always_on(r) => w.t("Always on"),
            Section::Installed if on(r) => w.t("On"),
            Section::Installed => w.t("Off"),
            Section::Discover if r["installed"].is_string() => w.t("Installed"),
            _ => String::new(),
        };
        let id = field(r, "id");
        let problem = if installed
            && (r["trust"]["asks"] == true
                || field(r, "state") == "missing"
                || (on(r) && self.off_of(id).is_some()))
        {
            self.caution(r)
                .into_iter()
                .chain(self.deps_note(r))
                .next()
                .unwrap_or_default()
        } else {
            String::new()
        };
        ModRow {
            installed: self.section == Section::Discover && r["installed"].is_string(),
            name: title.into(),
            detail: detail.into(),
            badge: badge.into(),
            initials: initials.into(),
            active: on(r),
            tone: id
                .bytes()
                .fold(0u32, |acc, byte| {
                    acc.wrapping_mul(31).wrapping_add(u32::from(byte))
                })
                .rem_euclid(5) as i32,
            update: field(&r["update"], "version").into(),
            kind: if installed {
                self.chips(r).join(" · ")
            } else {
                String::new()
            }
            .into(),
            problem: problem.into(),
            system: r["system"] == true,
            last: installed && loads_last(r),
            meta: self.meta(r).into(),
            safety: if installed {
                self.safety(r)
            } else {
                String::new()
            }
            .into(),
            switchable: if r["system"] == true {
                !always_on(r) && field(r, "state") != "broken"
            } else {
                field(r, "state") != "missing"
            },
        }
    }
}

fn upper_first(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// Sections as the page's model: chips packed into lines.
pub(super) fn parts_model(parts: &[Part]) -> ModelRc<crate::ReviewPart> {
    let strings = |items: &[String]| {
        ModelRc::from(
            items
                .iter()
                .map(slint::SharedString::from)
                .collect::<Vec<_>>()
                .as_slice(),
        )
    };
    ModelRc::from(
        parts
            .iter()
            .map(|p| {
                let (label, chips) = if p.style == "chips" {
                    let (prefix, lines) = chip_lines(&p.lines);
                    let label = if prefix.is_empty() {
                        p.label.clone()
                    } else {
                        format!("{}   ·   {prefix}/…", p.label)
                    };
                    (label, lines)
                } else {
                    (p.label.clone(), Vec::new())
                };
                crate::ReviewPart {
                    label: label.into(),
                    style: p.style.into(),
                    lines: strings(&p.lines),
                    chip_lines: ModelRc::from(
                        chips
                            .iter()
                            .map(|l| crate::ChipLine { items: strings(l) })
                            .collect::<Vec<_>>()
                            .as_slice(),
                    ),
                }
            })
            .collect::<Vec<_>>()
            .as_slice(),
    )
}

/// Mod ids as chip lines, in reading order: the owner every id shares said once (`longshotmods`), each line filled to
/// about the dialog's width.
pub(super) fn chip_lines(ids: &[String]) -> (String, Vec<Vec<String>>) {
    let owner = |id: &str| id.split_once('/').map(|(o, _)| o.to_owned());
    let prefix = match ids.first().and_then(|id| owner(id)) {
        Some(o)
            if ids
                .iter()
                .all(|id| owner(id).as_deref() == Some(o.as_str())) =>
        {
            o
        }
        _ => String::new(),
    };
    let mut lines: Vec<Vec<String>> = Vec::new();
    let mut used = 0usize;
    const LINE: usize = 70;
    for id in ids {
        let shown = if prefix.is_empty() {
            id.clone()
        } else {
            id[prefix.len() + 1..].to_owned()
        };
        let cost = shown.chars().count() + 4;
        if lines.is_empty() || used + cost > LINE {
            lines.push(Vec::new());
            used = 0;
        }
        used += cost;
        lines.last_mut().unwrap().push(shown);
    }
    (prefix, lines)
}

/// `resolve --on ID...`: as if those mods were switched on (a preview: nothing is written).
pub(super) fn preview_args(ids: &[String]) -> Result<Vec<std::ffi::OsString>> {
    let mut cmd = args(&["resolve"]);
    for id in ids {
        cmd.extend(args(&["--on", word(id)?]));
    }
    Ok(cmd)
}

/// What a mod does, from the first of `docs` that says it: its `description` (a sentence or two), else its `summary`.
pub(super) fn about(docs: &[&Value]) -> Option<String> {
    ["description", "summary"]
        .iter()
        .flat_map(|key| docs.iter().map(move |d| field(d, key)))
        .find(|t| !t.trim().is_empty())
        .map(str::to_owned)
}

/// Where a mod's source can be read: the repository's `source_code`, else its manifest's `sourceCode`.
pub(super) fn source_code(row: &Value) -> Option<&str> {
    [
        row["source_code"].as_str(),
        row["manifest"]["sourceCode"].as_str(),
    ]
    .into_iter()
    .flatten()
    .find(|u| !u.is_empty())
}

/// Where a link goes, as the side card shows it: the address without `https://`; a long one as its host, `…` and its
/// last two parts (`git.example.org/…/mods/heart-log`), so the host and the mod's own folder both show.
pub(super) fn shown_link(url: &str) -> String {
    let bare = url
        .strip_prefix("https://")
        .unwrap_or(url)
        .trim_end_matches('/');
    let parts: Vec<&str> = bare.split('/').collect();
    if bare.chars().count() <= 48 || parts.len() <= 3 {
        return bare.to_owned();
    }
    format!("{}/…/{}", parts[0], parts[parts.len() - 2..].join("/"))
}

/// Whether `url` may be opened in the browser: `https://`, a host, no space or control character.
pub(crate) fn link_ok(url: &str) -> bool {
    url.len() <= 1024
        && url.strip_prefix("https://").is_some_and(|rest| {
            !rest.is_empty()
                && !rest.starts_with('/')
                && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        })
}
