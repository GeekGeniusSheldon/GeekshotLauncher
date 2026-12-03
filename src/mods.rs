//! The selected game’s builder owns the mod store, load order and code grants. The launcher keeps no copy of the game's mod
//! rules: everything it shows is read from the builder's `mod` commands (`installed`, `resolve`, `settings`,
//! `permissions`, `source list`, `search`, `tags`...), each `--output json`'s format 1 document.
use crate::UiMutexExt as _;
mod actions;
mod builder;
pub(crate) mod local;
mod old_format;
mod pick;
mod reorder;
mod settings;
mod stable;
pub(crate) mod trust;
pub(crate) use old_format::upgrade_all as upgrade_old_mods;
pub(crate) use stable::migrate as migrate_stable;
#[cfg(test)]
mod tests;
mod view;
mod words;

use crate::{Locale, MainWindow, Mods, ReorderMath};
use anyhow::{Context, Result, ensure};
pub use builder::store_gc;
use serde_json::Value;
use slint::ComponentHandle;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use words::{Permissions, Words};

/// A `mod` command of the builder `command` (the profile's, from `game::mod_command`) and its JSON document.
pub(crate) fn query(command: std::process::Command, words: &[&str]) -> Result<(Value, String)> {
    builder::execute(command, &builder::args(words))
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
enum Section {
    #[default]
    Installed,
    Discover,
    Sources,
}

impl Section {
    fn name(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Discover => "discover",
            Self::Sources => "sources",
        }
    }
}

struct Screen {
    deadline: Option<std::time::Instant>,
    section: Section,
    /// The builder has no mod tools: local folder mods only (#284's basic mode).
    basic: bool,
    pending_permissions: Vec<trust::Grant>,
    rows: Vec<Value>,
    catalog: Vec<Value>,
    categories: Vec<String>,
    category: usize,
    selection: usize,
    query: String,
    review: Option<Review>,
    details: String,
    showing_details: bool,
    dependency: Option<Dependency>,
    message: String,
    /// `message` is a failure (shown as an error card), not a note about what was done.
    failed: bool,
    identity: Option<(PathBuf, PathBuf)>,
    /// The mods whose switch the last action changed (the game, if running, asks a restart for them).
    changed_switch: Vec<String>,
    words: Words,
    /// `mod permissions`, read once for the game version and profile.
    permissions: Permissions,
    /// `mod installed`'s document: its `list`, `skipped` and `game`.
    installed: Value,
    /// `mod installed`'s mods, kept on Discover too: an installed mod's actions are the same there.
    profile_mods: Vec<Value>,
    /// `mod resolve`: the load order at the next start, why a mod that is on will not load, its dependencies.
    resolution: Value,
    /// Per mod id, the mods `resolve --on`'s preview found it loads with.
    switch_on: Vec<(String, Vec<String>)>,
    /// `mod settings <id>`: the selected mod's declared settings with their values.
    settings: Vec<Value>,
    showing_settings: bool,
    /// Discover's pages read so far (`search --page`, from 0) and the builder's count of every match.
    page: usize,
    total: usize,
    /// The Details page's sections (Discover's mod, from `details`).
    detail_parts: Vec<Part>,
    /// The sources by URL, with their names (`source list`), for Discover's "From <name>".
    source_names: Vec<(String, String)>,
    /// A mod that changes the game's code was added, switched or moved: the next build puts it in.
    code_changed: bool,
    /// The command being run changes the game's code if it succeeds (set by the action, taken by `change`).
    code_pending: bool,
    /// The signing keys the builder showed for sources added this session, by URL (`source list` has none).
    source_keys: std::collections::HashMap<String, String>,
    /// The URL of the source the last action added (its card says "Added"), or empty.
    added_source: String,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            section: Section::default(),
            basic: false,
            deadline: None,
            pending_permissions: Vec::new(),
            rows: Vec::new(),
            catalog: Vec::new(),
            categories: Vec::new(),
            category: 0,
            selection: 0,
            query: String::new(),
            review: None,
            details: String::new(),
            showing_details: false,
            dependency: None,
            message: String::new(),
            failed: false,
            identity: None,
            words: Words::default(),
            permissions: Permissions::default(),
            installed: Value::Null,
            profile_mods: Vec::new(),
            resolution: Value::Null,
            switch_on: Vec::new(),
            settings: Vec::new(),
            showing_settings: false,
            page: 0,
            total: 0,
            source_names: Vec::new(),
            detail_parts: Vec::new(),
            code_changed: false,
            changed_switch: Vec::new(),
            code_pending: false,
            source_keys: Default::default(),
            added_source: String::new(),
        }
    }
}

enum Dependency {
    /// Its required dependencies that are off, theirs too, switched on together (as `resolve --on` previewed).
    Enable(Vec<String>),
    /// What it needs that no installed mod gives, looked for in the sources.
    Find(String),
}

#[derive(Default)]
struct Review {
    title: String,
    text: String,
    args: Vec<OsString>,
    preview: Option<(Vec<OsString>, Value)>,
    /// The folders a builder without mod tools adds: copied in by the launcher itself, with no command.
    local: Vec<local::Import>,
    /// Where a zip those folders come from was unpacked: removed with the review.
    scratch: Option<tempfile::TempDir>,
    /// The path an import reads and what it held when reviewed: a change since refuses the import.
    picked: Option<(PathBuf, pick::Picked)>,
    /// The safe answer's label (Cancel when empty) and the other one's (Confirm when empty).
    keep: String,
    go: String,
    /// What `source add <url>` found, shown as its own card rather than text.
    source: Option<SourceFound>,
    /// Under the title: a version, a host.
    subtitle: String,
    /// The mod's or repository's own name: the avatar's initials come from it, not from the translated title.
    subject: String,
    /// The review's sections, each a label and its content; none: `text` as one section.
    parts: Vec<Part>,
}

/// One section of a review or a mod's details: a label, then its lines as `text` (paragraphs), `list` (one item a line),
/// `chips` or `mono` (a hash or a key).
#[derive(Clone, Default)]
pub(super) struct Part {
    label: String,
    style: &'static str,
    lines: Vec<String>,
}

impl Part {
    /// A part whose lines come from a repository or a mod: cleaned, as every value in a review is.
    fn new(label: String, style: &'static str, lines: Vec<String>) -> Self {
        Self {
            label,
            style,
            lines: lines.iter().map(|l| words::clean(l)).collect(),
        }
    }

    /// A mod's own README, shown as the document it is: its paragraphs stay, its control characters go.
    fn document(label: String, text: &str) -> Self {
        Self {
            label,
            style: "text",
            lines: vec![words::clean_text(text)],
        }
    }
}

#[derive(Default, Clone)]
struct SourceFound {
    host: String,
    mods: Vec<String>,
    key: String,
}

impl Screen {
    /// The Installed list itself, with no review, question or page of one mod over it.
    fn plain_installed(&self) -> bool {
        self.section == Section::Installed
            && self.review.is_none()
            && self.pending_permissions.is_empty()
            && !self.showing_details
            && !self.showing_settings
    }

    /// An empty Installed page, keeping what holds for the same profile and game version.
    fn emptied(&mut self) -> Self {
        Self {
            identity: self.identity.clone(),
            words: self.words.clone(),
            permissions: self.permissions.clone(),
            source_names: self.source_names.clone(),
            source_keys: self.source_keys.clone(),
            code_changed: self.code_changed,
            message: self.message.clone(),
            failed: self.failed,
            ..Default::default()
        }
    }

    /// Takes a list read in the background, keeping the mod the player has selected meanwhile.
    fn adopt(&mut self, mut read: Screen) {
        let selected = self
            .rows
            .get(self.selection)
            .map(|r| (r["id"].clone(), r["path"].clone()));
        // (a change on disk keeps what the page was saying)
        if read.message.is_empty() {
            read.message = std::mem::take(&mut self.message);
            read.failed = self.failed;
        }
        *self = read;
        if let Some((id, path)) = selected
            && let Some(i) = self
                .rows
                .iter()
                .position(|r| r["id"] == id && r["path"] == path)
        {
            self.select(i);
        }
    }

    fn run(&self, root: &Path, words: &[OsString]) -> Result<(Value, String)> {
        builder::run(root, words, self.identity.as_ref(), self.deadline)
    }

    // Catch while the caller still holds the lock. A panicking operation
    // discards its partial screen state without poisoning the UI mutex.
    fn run_job(&mut self, action: impl FnOnce(&mut Self) -> Result<()>) {
        self.deadline = Some(std::time::Instant::now() + builder::ACTION_TIMEOUT);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| action(self))) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                self.message = self.say(&error);
                self.failed = true;
            }
            Err(_) => {
                *self = Self::default();
                self.message =
                    "The mod operation stopped unexpectedly. Open Mods to try again.".into();
                self.failed = true;
                crate::diagnostics::event("Mod worker panicked");
            }
        }
        self.deadline = None;
    }

    /// A failure in the page's words: the launcher's for a refusal it knows, else the builder's own.
    fn say(&self, error: &anyhow::Error) -> String {
        if let Some(refused) = error.downcast_ref::<builder::Refused>() {
            return self
                .words
                .refusal(&refused.code)
                .unwrap_or_else(|| refused.text.clone());
        }
        format!("{error:#}")
    }
}

pub(crate) fn review_paragraphs(text: slint::SharedString) -> slint::ModelRc<slint::SharedString> {
    let sections: Vec<_> = text
        .split("\n\n")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(slint::SharedString::from)
        .collect();
    slint::ModelRc::from(sections.as_slice())
}

pub fn bind(ui: &MainWindow, root: &Path) {
    ui.global::<Mods>().on_review_paragraphs(review_paragraphs);
    let screen = Arc::new(Mutex::new(Screen::default()));
    let weak = ui.as_weak();
    let filtering = Arc::clone(&screen);
    ui.global::<Mods>().on_filter_category(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.global::<Mods>().get_busy() {
            return;
        }
        if let Ok(i) = usize::try_from(index) {
            let mut state = filtering.guard();
            state.category(i);
            state.paint(&ui);
        }
    });
    let weak = ui.as_weak();
    let selection = Arc::clone(&screen);
    ui.global::<Mods>().on_select(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.global::<Mods>().get_busy() {
            return;
        }
        let mut screen = selection.guard();
        if let Ok(i) = usize::try_from(index)
            && i < screen.rows.len()
        {
            screen.select(i);
            screen.paint(&ui);
        }
    });
    let root = root.to_owned();
    let (setting, home) = (Arc::clone(&screen), root.clone());
    let weak = ui.as_weak();
    ui.global::<Mods>()
        .on_set_setting(move |index, value, pad| {
            let Some(ui) = weak.upgrade() else { return };
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            let value = (value.to_string(), pad.to_string());
            start(&ui, &home, &setting, move |state, root| {
                state.set_setting(root, index, Some(value))
            });
        });
    let (resetting, home) = (Arc::clone(&screen), root.clone());
    let weak = ui.as_weak();
    ui.global::<Mods>().on_reset_setting(move |index| {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(index) = usize::try_from(index) else {
            return;
        };
        start(&ui, &home, &resetting, move |state, root| {
            state.set_setting(root, index, None)
        });
    });
    let (adding, home) = (Arc::clone(&screen), root.clone());
    let weak = ui.as_weak();
    ui.global::<Mods>().on_add_source(move |url| {
        let Some(ui) = weak.upgrade() else { return };
        let url = url.to_string();
        start(&ui, &home, &adding, move |state, root| {
            state.act(root, "add-source", &url, None)
        });
    });
    // (the drag's index math is the page's own tested code: the list widget asks for it)
    let math = ui.global::<ReorderMath>();
    math.on_target(|top, stride, count| {
        reorder::target(top, stride, usize::try_from(count).unwrap_or(0)) as i32
    });
    math.on_slot(|row, from, to| {
        let place = |n: i32| usize::try_from(n).unwrap_or(0);
        reorder::slot(place(row), place(from), place(to)) as i32
    });
    let (moving, home) = (Arc::clone(&screen), root.clone());
    let weak = ui.as_weak();
    ui.global::<Mods>().on_reorder(move |from, to| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.global::<Mods>().get_busy() || crate::busy(&ui) {
            return;
        }
        let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) else {
            return;
        };
        // (the rows move at once; a refusal puts them back and says why)
        let id = {
            let mut state = moving.guard();
            let Some(id) = state.begin_reorder(from, to) else {
                return;
            };
            state.paint(&ui);
            id
        };
        start(&ui, &home, &moving, move |state, root| {
            state.save_order(root, &id, from, to)
        });
    });
    // (a mod's source: opened only when it is an https:// address, the one the side card shows)
    ui.global::<Mods>().on_open_link(|url| {
        if view::link_ok(&url)
            && let Err(e) = open::that_detached(url.as_str())
        {
            eprintln!("could not open {url}: {e}");
        }
    });
    let (ordering, home) = (Arc::clone(&screen), root.clone());
    let weak = ui.as_weak();
    ui.global::<Mods>().on_reorder_sources(move |from, to| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.global::<Mods>().get_busy() || crate::busy(&ui) {
            return;
        }
        let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) else {
            return;
        };
        start(&ui, &home, &ordering, move |state, root| {
            state.move_source(root, from, to)
        });
    });
    let weak = ui.as_weak();
    ui.global::<Mods>().on_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let m = ui.global::<Mods>();
        if m.get_busy() || crate::busy(&ui) {
            return;
        }
        // (showing the installed mods is only reading: the page stays usable while it is done)
        if matches!(action.as_str(), "installed" | "disk-refresh") {
            if action == "installed" {
                m.set_entry("".into());
            }
            read_installed(&ui, &root, &screen, action == "disk-refresh");
            return;
        }
        let entry = m.get_entry().to_string();
        let selected = match action.as_str() {
            // (what was chosen is read for what it holds: a file of another kind is answered with what it is)
            "file" => {
                let lang = ui.global::<Locale>().get_language().to_string();
                rfd::FileDialog::new()
                    .add_filter(
                        crate::i18n::lookup(&lang, "Mods"),
                        &["lsmod", "zip", "toml", "ips", "pchtxt", "7z", "rar"],
                    )
                    .add_filter(crate::i18n::lookup(&lang, "All files"), &["*"])
                    .pick_file()
            }
            "directory" => rfd::FileDialog::new().pick_folder(),
            "drop" => Some(PathBuf::from(&entry)),
            _ => None,
        };
        let action = if matches!(action.as_str(), "file" | "directory" | "drop") {
            if selected.is_none() {
                return;
            }
            "add".to_owned()
        } else {
            action.to_string()
        };
        if matches!(action.as_str(), "discover" | "add") {
            m.set_entry("".into());
        }
        start(&ui, &root, &screen, move |state, root| {
            state.act(root, &action, &entry, selected)
        });
    });
}

/// Counts the jobs started, so that a background read overtaken by a later job is dropped.
static JOBS: AtomicU64 = AtomicU64::new(0);

/// Reads the installed mods without holding the page: its buttons stay enabled, and whatever the player does
/// meanwhile wins over this read. `disk`: after a change on disk, which leaves anything but the plain list alone.
fn read_installed(ui: &MainWindow, root: &Path, screen: &Arc<Mutex<Screen>>, disk: bool) {
    let lang = ui.global::<Locale>().get_language().to_string();
    let profile = crate::players::current_dir(root).ok();
    let mut read = {
        let mut state = screen.guard();
        state.words = Words { lang };
        if disk && !state.plain_installed() {
            return;
        }
        if state
            .identity
            .as_ref()
            .is_some_and(|(shown, _)| Some(shown) != profile.as_ref())
        {
            // (another profile's mods are not left on the screen)
            *state = Screen {
                words: state.words.clone(),
                ..Default::default()
            };
        } else if !disk {
            if !state.plain_installed() {
                *state = state.emptied();
            }
            state.message.clear();
            state.failed = false;
        }
        state.paint(ui);
        let mut read = state.emptied();
        read.message.clear();
        read.failed = false;
        read
    };
    let job = JOBS.fetch_add(1, Ordering::AcqRel) + 1;
    ui.global::<Mods>().set_loading(true);
    let root = root.to_owned();
    let weak = ui.as_weak();
    let screen = Arc::clone(screen);
    std::thread::spawn(move || {
        read.run_job(|state| state.act(&root, "installed", "", None));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if JOBS.load(Ordering::Acquire) != job {
                return;
            }
            ui.global::<Mods>().set_loading(false);
            crate::game::languages::refresh(&ui, &root, false);
            let current = crate::players::current_dir(&root).ok();
            if read
                .identity
                .as_ref()
                .is_some_and(|(profile, _)| Some(profile) != current.as_ref())
            {
                return;
            }
            let mut state = screen.guard();
            state.adopt(read);
            state.paint(&ui);
        });
    });
}

/// One of the page's actions off the window's thread, then the page painted again; its failure said on the page.
fn start(
    ui: &MainWindow,
    root: &Path,
    screen: &Arc<Mutex<Screen>>,
    work: impl FnOnce(&mut Screen, &Path) -> Result<()> + Send + 'static,
) {
    let m = ui.global::<Mods>();
    if m.get_busy() || crate::busy(ui) {
        return;
    }
    JOBS.fetch_add(1, Ordering::AcqRel);
    m.set_loading(false);
    m.set_busy(true);
    let game = ui.global::<crate::Game>();
    let during_play = game.get_playing() && game.get_launch_phase() == "running";
    let lang = ui.global::<Locale>().get_language().to_string();
    let root = root.to_owned();
    let weak = ui.as_weak();
    let screen = Arc::clone(screen);
    std::thread::spawn(move || {
        let changed = {
            let mut state = screen.guard();
            state.words = Words { lang };
            state.changed_switch.clear();
            state.run_job(|state| work(state, &root));
            let keys = std::mem::take(&mut state.changed_switch);
            state
                .identity
                .as_ref()
                .map(|(profile, _)| (keys, profile.clone()))
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            // (a mod installed, switched on or off, updated or removed: the Game language choices asked again when
            // the mods' tree changed)
            crate::game::languages::refresh(&ui, &root, false);
            let mods = ui.global::<Mods>();
            if during_play
                && ui.global::<crate::Game>().get_playing()
                && let Some((keys, profile)) = changed
                && mods.get_playing_profile().as_str() == profile.to_string_lossy()
            {
                // (a mod switched back to how it was when the game started is no change any more)
                use slint::Model as _;
                let model = mods.get_changed_switches();
                let mut changes: Vec<_> = model.iter().collect();
                for key in keys {
                    if let Some(index) = changes.iter().position(|name| name.as_str() == key) {
                        changes.remove(index);
                    } else {
                        changes.push(key.into());
                    }
                }
                mods.set_changed_switches(slint::ModelRc::from(changes.as_slice()));
            }
            mods.set_busy(false);
            screen.lock().unwrap_or_else(|e| e.into_inner()).paint(&ui);
        });
    });
}

pub(crate) fn reload_installed(ui: &MainWindow) {
    ui.global::<Mods>().invoke_action("disk-refresh".into());
}

pub fn refresh(ui: &MainWindow) {
    ui.global::<Mods>().invoke_action("installed".into());
}

pub fn back(ui: &MainWindow) -> bool {
    let mods = ui.global::<Mods>();
    let action = if !mods.get_review().is_empty() {
        "cancel"
    } else if mods.get_sheet_open() {
        "close-sheet"
    } else if mods.get_showing_settings() || mods.get_showing_details() {
        "back-to-list"
    } else if mods.get_section().as_str() != "installed" {
        "installed"
    } else {
        return false;
    };
    mods.invoke_action(action.into());
    true
}

pub fn dropped(ui: &MainWindow, path: &Path) -> Result<()> {
    ensure!(!crate::busy(ui), "Finish the current operation first.");
    let mods = ui.global::<Mods>();
    ensure!(
        mods.get_review().is_empty(),
        "Answer the question on the screen first."
    );
    mods.set_entry(
        path.to_str()
            .context("This mod's path cannot be displayed.")?
            .into(),
    );
    mods.invoke_action("drop".into());
    Ok(())
}
