//! What a path the player chose to add holds, worked out from what is inside it rather than from its name alone: a
//! Longshot mod (the builder's `mod add`), mods in the emulators' layout (`mod import`), or a refusal that says what
//! was found and what to do.
//!
//! - `mod add` takes a `.lsmod`, a folder with `mod.toml`, or a zip with `mod.toml` at its root or in its one top
//!   folder. A folder holding one such folder (a wrapper) gives the inner one.
//! - `mod import` takes a folder or zip of `romfs`/`exefs` folders (any case): at its root, under wrapper folders, in
//!   an Atmosphere layout (`atmosphere/contents/<title id>/romfs`, `<title id>/romfs`), several at once. A chosen
//!   folder named `romfs` or `exefs` is its mod's.
//! - A file inside a mod (its `mod.toml`, an `.ips` or `.pchtxt`, anything under its `romfs` or `exefs`) is its mod's
//!   folder.
//!
//! The rules follow the builder's own (`import::find`, `import::slug`, `sources::package_files`) and its limits, so
//! a review says what the builder then writes.
mod archive;
mod rar;
mod sevenz;

use super::stable::slug;
use super::words::Words;
pub(super) use archive::StagedArchive;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

/// The game's title id, as emulators name its folders (the builder's `emulators::TITLE`).
pub(super) const TITLE: &str = "0400486024DEC000";
/// One mod's limits, the builder's: `sources::MOD_MAX` bytes, `mod_archive::MAX_ENTRIES` entries.
pub(super) const MOD_MAX: u64 = 512 << 20;
pub(super) const ENTRIES: usize = 50_000;
/// How deep below the chosen folder mods are looked for (the builder's `import::DEPTH`).
const DEPTH: usize = 4;
const MANIFEST: &str = "mod.toml";

/// What a chosen path is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Found {
    /// A Longshot mod, for `mod add <path>`.
    Add { path: PathBuf, kind: Kind },
    /// Emulator-layout mods, for `mod import <path>`; `zip` when the path is a zip.
    Import {
        path: PathBuf,
        zip: bool,
        mods: Vec<Emu>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Package,
    Folder,
    Zip,
}

/// One emulator-layout mod of an import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Emu {
    /// Its folder within the chosen folder or zip, `/`-separated; empty: the chosen one itself.
    pub(super) rel: String,
    /// The name it gets, and its slug (its id `local/<slug>`, its folder `mods/local~<slug>`).
    pub(super) name: String,
    pub(super) slug: String,
    pub(super) romfs: bool,
    pub(super) exefs: bool,
    /// It has cheats, which a Longshot mod does not run: they are left out.
    pub(super) cheats: bool,
    /// What else its folder holds, which the import leaves out (a folder's name ends in `/`).
    pub(super) left_out: Vec<String>,
}

/// A path read: what it is, and a stamp of its contents (a later reading that differs means it changed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Picked {
    pub(super) found: Found,
    pub(super) stamp: String,
    /// Its name as the player sees it.
    pub(super) shown: String,
}

/// Why a chosen path cannot be added, with what was found; `say` words it for the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Problem {
    OldFormat(String),
    Archive(String),
    UnreadableArchive(String),
    Empty(String),
    NoMod(String, Vec<String>),
    Several(String, Vec<String>),
    Mixed(String, Vec<String>),
    Damaged(String),
    Password(String),
    TooLarge(String),
    OtherGame(String, String),
    Save(String),
    GameFile(String),
    InProfile(String),
    NoPermission(String),
    Exists(String),
    SameName(String, String),
    OnlyCheats(String),
    TooDeep(String),
    NoTools(String),
    NotMod(String),
    Unsafe(String),
    Changed,
}

impl Problem {
    pub(super) fn say(&self, w: &Words) -> String {
        use Problem::*;
        match self {
            OldFormat(n) => w.f("{0} is a mod in an older format (mod.json) that this Longshot no longer reads. Get a newer version of the mod, one with a mod.toml file.", &[n]),
            Archive(n) => w.f("Extract {0} first, then choose the extracted folder.", &[n]),
            UnreadableArchive(n) => w.f("Could not extract {0}. If another program can open it, extract it there and choose the extracted folder.", &[n]),
            Empty(n) => w.f("{0} is empty. Choose the folder or zip that holds the mod's files.", &[n]),
            NoMod(n, seen) => w.f("No mod found in {0}. A mod has a mod.toml file, or romfs or exefs folders. Found: {1}.", &[n, &seen.join(", ")]),
            Several(n, names) => w.f("{0} holds several Longshot mods: {1}. Add them one at a time: choose each mod's own folder.", &[n, &names.join(", ")]),
            Mixed(n, names) => w.f("{0} holds Longshot mods and emulator mods together: {1}. Add them one at a time: choose each mod's own folder.", &[n, &names.join(", ")]),
            Damaged(n) => w.f("{0} is damaged or is not a complete zip. Download it again, or extract it with another program and choose the extracted folder.", &[n]),
            Password(n) => w.f("{0} is protected with a password. Extract it with its password first, then choose the extracted folder.", &[n]),
            TooLarge(n) => w.f("{0} is too large: a mod can hold at most 512 MB in 50,000 files.", &[n]),
            OtherGame(n, id) => w.f("{0} is a mod for another game (title ID {1}). Mods for this game are in folders named {2}.", &[n, id, TITLE]),
            Save(n) => w.f("{0} is a game save, not a mod. Import saves on the Saves page.", &[n]),
            GameFile(n) => w.f("{0} is a game file, not a mod. Choose a mod: a .lsmod file, a .zip, or a folder.", &[n]),
            InProfile(n) => w.f("{0} is already inside this profile. Choose the mod where you downloaded or extracted it.", &[n]),
            NoPermission(n) => w.f("Longshot cannot read {0}. Check that it still exists and that you may open it, or copy it to your own folders and choose it again.", &[n]),
            Exists(n) => w.f("This profile already has a mod named {0}. Remove it first, or rename the folder or zip you chose.", &[n]),
            SameName(n, name) => w.f("Two mods in {0} would get the same name, {1}. Rename one of their folders, then choose it again.", &[n, name]),
            OnlyCheats(n) => w.f("{0} holds only cheats, which Longshot does not run. A mod needs romfs or exefs files.", &[n]),
            TooDeep(n) => w.f("The mod in {0} is more than one folder deep. Extract the zip, then choose the folder that holds mod.toml.", &[n]),
            NoTools(n) => w.f("This Longshot version has no mod tools, so it cannot add {0}. Update Longshot to add Longshot mods (.lsmod or mod.toml), or choose a folder or zip of romfs and exefs.", &[n]),
            NotMod(n) => w.f("{0} is not a mod. Choose a .lsmod file, a .zip, or a folder with mod.toml, romfs or exefs.", &[n]),
            Unsafe(n) => w.f("{0} holds links or paths that lead outside it, which Longshot does not copy. Extract it yourself, then choose the extracted folder.", &[n]),
            Changed => w.t("The mod changed after you reviewed it. Choose it again."),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.say(&Words::default()))
    }
}

impl std::error::Error for Problem {}

/// A folder's or zip's name as the player sees it.
pub(super) fn shown(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// An emulator-layout part's name, any case.
fn part(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "romfs" => Some("romfs"),
        "exefs" => Some("exefs"),
        "cheats" => Some("cheats"),
        _ => None,
    }
}

fn title_id(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Files zips and file managers add that are no mod's.
fn junk(name: &str) -> bool {
    name.split('/')
        .any(|p| matches!(p, "__MACOSX" | ".DS_Store" | "Thumbs.db" | "desktop.ini"))
}

fn io_problem(path: &Path, _: &io::Error) -> Problem {
    Problem::NoPermission(shown(path))
}

/// Whether `path` lies inside `profile`.
fn inside(path: &Path, profile: &Path) -> bool {
    match (path.canonicalize(), profile.canonicalize()) {
        (Ok(p), Ok(q)) => p.starts_with(q),
        _ => path.starts_with(profile),
    }
}

/// What `path` is, for the profile at `profile`.
pub(super) fn read(path: &Path, profile: &Path) -> Result<Picked, Problem> {
    let meta = fs::metadata(path).map_err(|e| io_problem(path, &e))?;
    if inside(path, profile) {
        return Err(Problem::InProfile(shown(path)));
    }
    if meta.is_dir() {
        folder(path)
    } else {
        file(path)
    }
}

fn file(path: &Path) -> Result<Picked, Problem> {
    let shown = shown(path);
    let name = shown.to_lowercase();
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "lsmod" => {
            return Ok(Picked {
                found: Found::Add {
                    path: path.to_owned(),
                    kind: Kind::Package,
                },
                stamp: file_stamp(path)?,
                shown,
            });
        }
        "7z" | "rar" => return Err(Problem::Archive(shown)),
        "nsp" | "xci" | "nsz" | "xcz" | "nca" | "nro" | "nso" | "nup" | "nax0" | "nacp" => {
            return Err(Problem::GameFile(shown));
        }
        "sav" => return Err(Problem::Save(shown)),
        _ => (),
    }
    if name == "mod.json" {
        return Err(Problem::OldFormat(shown));
    }
    let dir = path.parent().unwrap_or(path);
    if name == MANIFEST {
        return folder(dir);
    }
    if ext == "zip" {
        return zip(path);
    }
    // (a file inside a mod's romfs or exefs: the mod is the folder holding that romfs or exefs)
    if let Some(mod_dir) = path
        .ancestors()
        .skip(1)
        .find(|a| {
            a.file_name()
                .is_some_and(|n| matches!(part(&n.to_string_lossy()), Some("romfs" | "exefs")))
        })
        .and_then(Path::parent)
    {
        return folder(mod_dir);
    }
    let mut head = [0u8; 8];
    let read = File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .map_err(|e| io_problem(path, &e))?;
    let head = &head[..read];
    if head.starts_with(b"7z\xBC\xAF\x27\x1C") || head.starts_with(b"Rar!\x1A\x07") {
        return Err(Problem::Archive(shown));
    }
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return zip(path);
    }
    Err(Problem::NotMod(shown))
}

fn folder(path: &Path) -> Result<Picked, Problem> {
    // (a mod's own romfs or exefs chosen: its mod is the folder holding it)
    if let Some(name) = path.file_name()
        && matches!(part(&name.to_string_lossy()), Some("romfs" | "exefs"))
        && let Some(parent) = path.parent()
    {
        return folder(parent);
    }
    let shown = shown(path);
    let tree = Tree::walk(path)?;
    // (a folder named by a title id is named for the player by the folder holding it)
    let root_name = if title_id(&shown) {
        path.parent().map_or_else(|| shown.clone(), self::shown)
    } else {
        shown.clone()
    };
    let found = tree.analyse(path, false, &shown, &root_name)?;
    Ok(Picked {
        found,
        stamp: tree.stamp,
        shown,
    })
}

fn zip(path: &Path) -> Result<Picked, Problem> {
    let shown = shown(path);
    let mut file = File::open(path).map_err(|e| io_problem(path, &e))?;
    // (a 7z or RAR named .zip)
    let mut head = [0u8; 8];
    let read = file.read(&mut head).map_err(|e| io_problem(path, &e))?;
    if head[..read].starts_with(b"7z\xBC\xAF\x27\x1C") || head[..read].starts_with(b"Rar!\x1A\x07")
    {
        return Err(Problem::Archive(shown));
    }
    let len = file.metadata().map_err(|e| io_problem(path, &e))?.len();
    if len > MOD_MAX {
        return Err(Problem::TooLarge(shown));
    }
    let archive = zip::ZipArchive::new(file).map_err(|e| match e {
        zip::result::ZipError::Io(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            io_problem(path, &e)
        }
        _ => Problem::Damaged(shown.clone()),
    })?;
    if archive.len() > ENTRIES {
        return Err(Problem::TooLarge(shown));
    }
    let mut tree = Tree::default();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let item = archive
            .by_index_data(i)
            .map_err(|_| Problem::Damaged(shown.clone()))?;
        if item.encrypted() {
            return Err(Problem::Password(shown));
        }
        let name = item
            .name()
            .map_err(|_| Problem::Damaged(shown.clone()))?
            .replace('\\', "/");
        if junk(&name) {
            continue;
        }
        if item.enclosed_name().is_none()
            || item.is_symlink()
            || name.split('/').any(|p| p == "..")
            || name.starts_with('/')
        {
            return Err(Problem::Unsafe(shown));
        }
        total = total.saturating_add(item.size());
        if total > MOD_MAX {
            return Err(Problem::TooLarge(shown));
        }
        let rel = name.trim_end_matches('/');
        if !rel.is_empty() {
            tree.add(rel, item.is_dir(), item.size(), false);
        }
    }
    tree.stamp = file_stamp(path)?;
    let stem = path
        .file_stem()
        .map_or_else(|| shown.clone(), |s| s.to_string_lossy().into_owned());
    let found = tree.analyse(path, true, &shown, &stem)?;
    Ok(Picked {
        found,
        stamp: tree.stamp,
        shown,
    })
}

fn file_stamp(path: &Path) -> Result<String, Problem> {
    let mut file = File::open(path).map_err(|e| io_problem(path, &e))?;
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash).map_err(|e| io_problem(path, &e))?;
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Clone, Copy, Debug)]
struct Node {
    dir: bool,
    size: u64,
    link: bool,
}

/// A folder's or zip's entries by their `/`-separated path, and what each folder holds.
#[derive(Default)]
struct Tree {
    nodes: BTreeMap<String, Node>,
    children: BTreeMap<String, BTreeSet<String>>,
    stamp: String,
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn last(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

impl Tree {
    /// An entry and the folders above it (a zip names its folders only by its files' paths).
    fn add(&mut self, rel: &str, dir: bool, size: u64, link: bool) {
        let mut parent = String::new();
        let parts: Vec<&str> = rel.split('/').collect();
        for (i, p) in parts.iter().enumerate() {
            let here = join(&parent, p);
            let is_last = i + 1 == parts.len();
            self.children
                .entry(parent.clone())
                .or_default()
                .insert((*p).to_owned());
            if is_last {
                self.nodes.insert(here.clone(), Node { dir, size, link });
            } else {
                self.nodes.entry(here.clone()).or_insert(Node {
                    dir: true,
                    size: 0,
                    link: false,
                });
            }
            parent = here;
        }
    }

    fn walk(root: &Path) -> Result<Self, Problem> {
        let mut tree = Self::default();
        let mut stamp = Vec::new();
        let mut stack = vec![(root.to_owned(), String::new())];
        while let Some((dir, rel)) = stack.pop() {
            let read = fs::read_dir(&dir).map_err(|e| io_problem(root, &e))?;
            for entry in read {
                let entry = entry.map_err(|e| io_problem(root, &e))?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let here = join(&rel, &name);
                if junk(&here) {
                    continue;
                }
                let meta = fs::symlink_metadata(entry.path()).map_err(|e| io_problem(root, &e))?;
                let link = crate::fsx::is_link(&meta);
                let is_dir = meta.is_dir() && !link;
                let size = if meta.is_file() { meta.len() } else { 0 };
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                stamp.push(format!("{here}\0{size}\0{modified}\0{link}"));
                tree.add(&here, is_dir, size, link);
                if tree.nodes.len() > ENTRIES {
                    return Err(Problem::TooLarge(shown(root)));
                }
                if is_dir {
                    stack.push((entry.path(), here));
                }
            }
        }
        stamp.sort();
        let mut hash = Sha256::new();
        for line in stamp {
            hash.update(line.as_bytes());
            hash.update(b"\n");
        }
        tree.stamp = format!("{:x}", hash.finalize());
        Ok(tree)
    }

    fn kids<'a>(&'a self, dir: &str) -> impl Iterator<Item = (String, Node)> + 'a {
        let dir = dir.to_owned();
        self.children
            .get(&dir)
            .into_iter()
            .flatten()
            .filter_map(move |name| {
                let rel = join(&dir, name);
                self.nodes.get(&rel).map(|n| (rel, *n))
            })
    }

    fn has_file(&self, dir: &str, name: &str) -> bool {
        self.nodes
            .get(&join(dir, name))
            .is_some_and(|n| !n.dir && !n.link)
    }

    /// The builder's `is_emulator_mod`: no manifest, and a romfs, exefs or cheats folder.
    fn is_emu(&self, dir: &str) -> bool {
        !self.has_file(dir, MANIFEST)
            && self
                .kids(dir)
                .any(|(rel, n)| n.dir && part(last(&rel)).is_some())
    }

    /// The builder's `import::find`, and the folders with `mod.toml` the same walk meets.
    fn mods(&self) -> (Vec<String>, Vec<String>) {
        let (mut emus, mut manifests) = (Vec::new(), Vec::new());
        if self.has_file("", MANIFEST) {
            manifests.push(String::new());
        } else if self.is_emu("") {
            emus.push(String::new());
        } else {
            self.find("", 1, &mut emus, &mut manifests);
        }
        (emus, manifests)
    }

    fn find(&self, dir: &str, depth: usize, emus: &mut Vec<String>, manifests: &mut Vec<String>) {
        for (rel, node) in self.kids(dir) {
            if !node.dir || last(&rel).starts_with('.') {
                continue;
            }
            if self.has_file(&rel, MANIFEST) {
                manifests.push(rel);
            } else if self.is_emu(&rel) {
                emus.push(rel);
            } else if depth < DEPTH {
                self.find(&rel, depth + 1, emus, manifests);
            }
        }
    }

    /// The files under `dir`: their count, total size, and whether any is a link.
    fn under(&self, dir: &str) -> (usize, u64, bool) {
        let prefix = format!("{dir}/");
        self.nodes
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .fold((0, 0, false), |(n, size, link), (_, node)| {
                (
                    n + usize::from(!node.dir && !node.link),
                    size + node.size,
                    link || node.link,
                )
            })
    }

    fn analyse(
        &self,
        path: &Path,
        zip: bool,
        shown: &str,
        root_name: &str,
    ) -> Result<Found, Problem> {
        if !self.nodes.values().any(|n| !n.dir) {
            return Err(Problem::Empty(shown.to_owned()));
        }
        let (emus, manifests) = self.mods();
        let name_of = |rel: &str| {
            if rel.is_empty() {
                root_name.to_owned()
            } else {
                last(rel).to_owned()
            }
        };
        match (emus.len(), manifests.len()) {
            (0, 0) => {
                let any = |test: &dyn Fn(&str) -> bool| {
                    self.nodes
                        .iter()
                        .find(|(k, n)| !n.dir && test(&last(k).to_lowercase()))
                        .map(|(k, _)| last(k).to_owned())
                };
                if any(&|n| n == "mod.json").is_some() {
                    return Err(Problem::OldFormat(shown.to_owned()));
                }
                if let Some(archive) = any(&|n| {
                    n.ends_with(".7z")
                        || n.ends_with(".rar")
                        || n.ends_with(".zip")
                        || n.ends_with(".lsmod")
                }) {
                    return Err(
                        if archive.to_lowercase().ends_with(".zip")
                            || archive.to_lowercase().ends_with(".lsmod")
                        {
                            Problem::NoMod(shown.to_owned(), vec![archive])
                        } else {
                            Problem::Archive(archive)
                        },
                    );
                }
                if let Some(rom) = any(&|n| {
                    [".nsp", ".xci", ".nsz", ".xcz", ".nca", ".nup"]
                        .iter()
                        .any(|e| n.ends_with(e))
                }) {
                    return Err(Problem::GameFile(rom));
                }
                let mut seen: Vec<String> = self
                    .kids("")
                    .map(|(rel, n)| if n.dir { format!("{rel}/") } else { rel })
                    .collect();
                if seen.len() > 8 {
                    let more = seen.len() - 7;
                    seen.truncate(7);
                    seen.push(format!("… (+{more})"));
                }
                Err(Problem::NoMod(shown.to_owned(), seen))
            }
            (0, 1) => {
                let rel = &manifests[0];
                if !zip {
                    return Ok(Found::Add {
                        path: if rel.is_empty() {
                            path.to_owned()
                        } else {
                            path.join(rel)
                        },
                        kind: Kind::Folder,
                    });
                }
                // (the builder takes a zip's mod at its root, or in its one top folder holding everything)
                let one_top = !rel.contains('/')
                    && self
                        .nodes
                        .keys()
                        .all(|k| k == rel || k.starts_with(&format!("{rel}/")));
                if rel.is_empty() || one_top {
                    Ok(Found::Add {
                        path: path.to_owned(),
                        kind: Kind::Zip,
                    })
                } else {
                    Err(Problem::TooDeep(shown.to_owned()))
                }
            }
            (0, _) => Err(Problem::Several(
                shown.to_owned(),
                manifests.iter().map(|r| name_of(r)).collect(),
            )),
            (_, 0) => {
                let mut mods = Vec::new();
                let mut slugs = BTreeSet::new();
                for rel in &emus {
                    for component in [shown, root_name].into_iter().chain(rel.split('/')) {
                        if title_id(component) && !component.eq_ignore_ascii_case(TITLE) {
                            return Err(Problem::OtherGame(
                                shown.to_owned(),
                                component.to_uppercase(),
                            ));
                        }
                    }
                    let mut emu = Emu {
                        rel: rel.clone(),
                        name: String::new(),
                        slug: String::new(),
                        romfs: false,
                        exefs: false,
                        cheats: false,
                        left_out: Vec::new(),
                    };
                    let mut total = 0u64;
                    for (kid, node) in self.kids(rel) {
                        if !node.dir {
                            emu.left_out.push(last(&kid).to_owned());
                            continue;
                        }
                        let (files, size, link) = self.under(&kid);
                        if link {
                            return Err(Problem::Unsafe(shown.to_owned()));
                        }
                        match part(last(&kid)) {
                            Some("romfs") => {
                                emu.romfs |= files > 0;
                                total += size;
                            }
                            Some("exefs") => {
                                emu.exefs |= files > 0;
                                total += size;
                            }
                            Some("cheats") => emu.cheats = true,
                            _ => emu.left_out.push(format!("{}/", last(&kid))),
                        }
                    }
                    if total > MOD_MAX {
                        return Err(Problem::TooLarge(shown.to_owned()));
                    }
                    if !emu.romfs && !emu.exefs {
                        return Err(if emu.cheats {
                            Problem::OnlyCheats(shown.to_owned())
                        } else {
                            Problem::Empty(shown.to_owned())
                        });
                    }
                    // (one mod gets the name of what was chosen, unless its own folder names it; several keep
                    // their folders' names, as the builder gives them)
                    emu.name = if emus.len() == 1 {
                        let own = last(rel);
                        if rel.is_empty() || title_id(own) {
                            root_name.to_owned()
                        } else {
                            own.to_owned()
                        }
                    } else {
                        name_of(rel)
                    };
                    // (the builder's slug, `import::slug`)
                    emu.slug = slug(&emu.name);
                    if !slugs.insert(emu.slug.clone()) {
                        return Err(Problem::SameName(shown.to_owned(), emu.name));
                    }
                    mods.push(emu);
                }
                Ok(Found::Import {
                    path: path.to_owned(),
                    zip,
                    mods,
                })
            }
            _ => Err(Problem::Mixed(
                shown.to_owned(),
                manifests.iter().chain(&emus).map(|r| name_of(r)).collect(),
            )),
        }
    }
}

/// A zip of emulator-layout mods unpacked into `into` for a launcher without the builder's mod tools: no path out of
/// `into`, no links or special files, no password, the builder's size and count limits.
pub(super) fn unpack(path: &Path, into: &Path) -> Result<(), Problem> {
    let shown = shown(path);
    let damaged = |_| Problem::Damaged(shown.clone());
    let file = File::open(path).map_err(|e| io_problem(path, &e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(damaged)?;
    if archive.len() > ENTRIES {
        return Err(Problem::TooLarge(shown));
    }
    let mut total = 0u64;
    let mut seen = BTreeSet::new();
    for i in 0..archive.len() {
        let mut item = archive.by_index(i).map_err(|e| match e {
            zip::result::ZipError::UnsupportedArchive(t) if t.contains("assword") => {
                Problem::Password(shown.clone())
            }
            _ => Problem::Damaged(shown.clone()),
        })?;
        if item.encrypted() {
            return Err(Problem::Password(shown));
        }
        let name = item
            .name()
            .map_err(|_| Problem::Damaged(shown.clone()))?
            .replace('\\', "/");
        if junk(&name) {
            continue;
        }
        let Some(relative) = item.enclosed_name() else {
            return Err(Problem::Unsafe(shown));
        };
        if item.is_symlink()
            || name.split('/').any(|p| p == "..")
            || relative
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            || !item
                .unix_mode()
                .is_none_or(|m| matches!(m & 0o170000, 0 | 0o100000 | 0o040000))
        {
            return Err(Problem::Unsafe(shown));
        }
        if !seen.insert(name.trim_end_matches('/').to_lowercase()) {
            return Err(Problem::Damaged(shown));
        }
        let target = into.join(&relative);
        if item.is_dir() {
            fs::create_dir_all(&target).map_err(|e| io_problem(path, &e))?;
            continue;
        }
        let size = item.size();
        total = total.saturating_add(size);
        if total > MOD_MAX {
            return Err(Problem::TooLarge(shown));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| io_problem(path, &e))?;
        }
        let mut out = File::create_new(&target).map_err(|_| Problem::Unsafe(shown.clone()))?;
        let copied = io::copy(&mut (&mut item).take(size + 1), &mut out)
            .map_err(|_| Problem::Damaged(shown.clone()))?;
        if copied != size {
            return Err(Problem::Damaged(shown));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use zip::write::SimpleFileOptions;

    /// Game-free fixtures: a profile, and the places a player keeps downloads.
    struct Place {
        _dir: tempfile::TempDir,
        root: PathBuf,
        profile: PathBuf,
    }

    fn place() -> Place {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Downloads");
        let profile = dir.path().join("profiles/default");
        fs::create_dir_all(profile.join("mods")).unwrap();
        fs::create_dir_all(&root).unwrap();
        Place {
            _dir: dir,
            root,
            profile,
        }
    }

    impl Place {
        fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let path = self.root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        fn zip(&self, rel: &str, entries: &[(&str, &[u8])]) -> PathBuf {
            let path = self.root.join(rel);
            let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
            let stored =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            for (name, bytes) in entries {
                if name.ends_with('/') {
                    zip.add_directory(*name, stored).unwrap();
                } else {
                    zip.start_file(*name, stored).unwrap();
                    zip.write_all(bytes).unwrap();
                }
            }
            zip.finish().unwrap();
            path
        }

        fn read(&self, rel: &str) -> Result<Found, Problem> {
            read(&self.root.join(rel), &self.profile).map(|p| p.found)
        }
    }

    fn import(found: Found) -> Vec<Emu> {
        match found {
            Found::Import { mods, .. } => mods,
            other => panic!("not an import: {other:?}"),
        }
    }

    fn one(found: Found) -> Emu {
        let mut mods = import(found);
        assert_eq!(mods.len(), 1, "{mods:?}");
        mods.remove(0)
    }

    #[test]
    fn longshot_mods_are_added() {
        let p = place();
        let lsmod = p.write("Faster Text.LSMOD", b"package");
        assert_eq!(
            p.read("Faster Text.LSMOD").unwrap(),
            Found::Add {
                path: lsmod,
                kind: Kind::Package
            }
        );
        p.write("Mod/mod.toml", b"id = \"a/b\"");
        assert_eq!(
            p.read("Mod").unwrap(),
            Found::Add {
                path: p.root.join("Mod"),
                kind: Kind::Folder
            }
        );
        // (a wrapper folder: the mod inside it)
        p.write("Wrapper/Inner/mod.toml", b"id = \"a/b\"");
        p.write("Wrapper/Inner/romfs/a", b"a");
        assert_eq!(
            p.read("Wrapper").unwrap(),
            Found::Add {
                path: p.root.join("Wrapper/Inner"),
                kind: Kind::Folder
            }
        );
        // (a file inside a mod: its mod's folder)
        assert_eq!(
            p.read("Wrapper/Inner/mod.toml").unwrap(),
            Found::Add {
                path: p.root.join("Wrapper/Inner"),
                kind: Kind::Folder
            }
        );
        let zip = p.zip("root.zip", &[("mod.toml", b"x"), ("romfs/a", b"a")]);
        assert_eq!(
            p.read("root.zip").unwrap(),
            Found::Add {
                path: zip,
                kind: Kind::Zip
            }
        );
        p.zip(
            "top.zip",
            &[("Top/", b""), ("Top/mod.toml", b"x"), ("Top/romfs/a", b"a")],
        );
        assert!(matches!(
            p.read("top.zip"),
            Ok(Found::Add {
                kind: Kind::Zip,
                ..
            })
        ));
        p.zip("deep.zip", &[("a/b/mod.toml", b"x")]);
        assert_eq!(p.read("deep.zip"), Err(Problem::TooDeep("deep.zip".into())));
    }

    #[test]
    fn a_name_with_punctuation_gets_the_builders_slug() {
        for (name, want) in [
            ("Fierce Deity Armor + Reskins", "fierce-deity-armor-reskins"),
            ("Armor (Red) - HD", "armor-red-hd"),
            ("_Grass_", "grass"),
            ("Grass_v1.2", "grass_v1.2"),
            ("+++", "mod"),
        ] {
            assert_eq!(slug(name), want, "{name}");
        }
    }

    #[test]
    fn emulator_mods_are_imported_from_folders() {
        let p = place();
        p.write("Green Grass/RomFS/Model/grass.bfres", b"g");
        p.write("Green Grass/ExeFS/0123.ips", b"PATCHEOF");
        let emu = one(p.read("Green Grass").unwrap());
        assert_eq!(
            emu,
            Emu {
                rel: String::new(),
                name: "Green Grass".into(),
                slug: "green-grass".into(),
                romfs: true,
                exefs: true,
                cheats: false,
                left_out: Vec::new()
            }
        );
        // (its romfs chosen, or a file in its exefs: the mod is the folder holding them)
        assert_eq!(
            one(p.read("Green Grass/RomFS").unwrap()).name,
            "Green Grass"
        );
        assert_eq!(
            one(p.read("Green Grass/ExeFS/0123.ips").unwrap()).name,
            "Green Grass"
        );
        // (non-ASCII names keep their name; their id is the builder's slug)
        p.write("Zelda Ünïcode 日本/romfs/a", b"a");
        let emu = one(p.read("Zelda Ünïcode 日本").unwrap());
        assert_eq!(
            (emu.name.as_str(), emu.slug.as_str()),
            ("Zelda Ünïcode 日本", "zelda-n-code")
        );
        // (wrapper folders: the mod inside, by its own name)
        p.write("Pack v2/Pack/Real Mod/romfs/a", b"a");
        let emu = one(p.read("Pack v2").unwrap());
        assert_eq!(
            (emu.rel.as_str(), emu.name.as_str()),
            ("Pack/Real Mod", "Real Mod")
        );
        // (Atmosphere layouts: named by what was chosen, not by the title id)
        p.write("SD/atmosphere/contents/0400486024DEC000/romfs/a", b"a");
        let emu = one(p.read("SD").unwrap());
        assert_eq!(
            (emu.rel.as_str(), emu.name.as_str()),
            ("atmosphere/contents/0400486024DEC000", "SD")
        );
        p.write("Speed/0400486024dec000/exefs/p.pchtxt", b"@nsobid");
        assert_eq!(one(p.read("Speed").unwrap()).name, "Speed");
        assert_eq!(one(p.read("Speed/0400486024dec000").unwrap()).name, "Speed");
        // (several at once: each by its folder's name)
        p.write("Many/One/romfs/a", b"a");
        p.write("Many/Two/exefs/b.ips", b"b");
        p.write("Many/Two/cheats/c.txt", b"c");
        let mods = import(p.read("Many").unwrap());
        let names: Vec<_> = mods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["One", "Two"]);
        assert!(mods[1].exefs && mods[1].cheats && !mods[1].romfs);
    }

    #[test]
    fn emulator_mods_are_imported_from_zips() {
        let p = place();
        let path = p.zip(
            "Pack.zip",
            &[("atmosphere/contents/0400486024DEC000/exefs/p.ips", b"p")],
        );
        let found = p.read("Pack.zip").unwrap();
        let Found::Import { path: got, zip, .. } = &found else {
            panic!()
        };
        assert!(*zip && *got == path);
        let emu = one(found);
        assert_eq!((emu.name.as_str(), emu.exefs), ("Pack", true));
        p.zip("Grass.zip", &[("romfs/a", b"a")]);
        assert_eq!(one(p.read("Grass.zip").unwrap()).name, "Grass");
        p.zip("w.zip", &[("Wrapped Mod/RomFS/a", b"a")]);
        assert_eq!(one(p.read("w.zip").unwrap()).name, "Wrapped Mod");
    }

    #[test]
    fn what_is_no_mod_is_said() {
        let p = place();
        let problem = |rel: &str| p.read(rel).unwrap_err();
        p.write("Old/mod.json", b"{}");
        assert_eq!(problem("Old"), Problem::OldFormat("Old".into()));
        assert_eq!(
            problem("Old/mod.json"),
            Problem::OldFormat("mod.json".into())
        );
        p.write("mod.7z", b"anything");
        assert_eq!(problem("mod.7z"), Problem::Archive("mod.7z".into()));
        p.write("renamed.zip", b"Rar!\x1A\x07\x01\x00rest");
        assert_eq!(
            problem("renamed.zip"),
            Problem::Archive("renamed.zip".into())
        );
        fs::create_dir_all(p.root.join("Nothing")).unwrap();
        assert_eq!(problem("Nothing"), Problem::Empty("Nothing".into()));
        p.write("Readme/readme.txt", b"hi");
        p.write("Readme/pics/a.png", b"png");
        assert_eq!(
            problem("Readme"),
            Problem::NoMod("Readme".into(), vec!["pics/".into(), "readme.txt".into()])
        );
        p.write("Two/A/mod.toml", b"x");
        p.write("Two/B/mod.toml", b"x");
        assert_eq!(
            problem("Two"),
            Problem::Several("Two".into(), vec!["A".into(), "B".into()])
        );
        p.write("Mixed/A/mod.toml", b"x");
        p.write("Mixed/B/romfs/a", b"a");
        assert_eq!(
            problem("Mixed"),
            Problem::Mixed("Mixed".into(), vec!["A".into(), "B".into()])
        );
        p.write("broken.zip", b"PK\x03\x04 not really");
        assert_eq!(problem("broken.zip"), Problem::Damaged("broken.zip".into()));
        // (a zip whose entries say they are encrypted)
        let locked = p.zip("locked.zip", &[("romfs/a", b"a")]);
        let mut bytes = fs::read(&locked).unwrap();
        for (sig, at) in [(b"PK\x03\x04", 6), (b"PK\x01\x02", 8)] {
            let i = bytes.windows(4).position(|w| w == sig).unwrap();
            bytes[i + at] |= 1;
        }
        fs::write(&locked, bytes).unwrap();
        assert_eq!(
            problem("locked.zip"),
            Problem::Password("locked.zip".into())
        );
        let big = p.write("Big/romfs/huge.bin", b"");
        File::options()
            .write(true)
            .open(&big)
            .unwrap()
            .set_len(MOD_MAX + 1)
            .unwrap();
        assert_eq!(problem("Big"), Problem::TooLarge("Big".into()));
        p.write("Other/0100000000010000/romfs/a", b"a");
        assert_eq!(
            problem("Other"),
            Problem::OtherGame("Other".into(), "0100000000010000".into())
        );
        p.write("progress.sav", b"save");
        assert_eq!(
            problem("progress.sav"),
            Problem::Save("progress.sav".into())
        );
        p.write("game.nsp", b"x");
        assert_eq!(problem("game.nsp"), Problem::GameFile("game.nsp".into()));
        p.write("notes.txt", b"x");
        assert_eq!(problem("notes.txt"), Problem::NotMod("notes.txt".into()));
        p.write("Cheaty/cheats/a.txt", b"x");
        assert_eq!(problem("Cheaty"), Problem::OnlyCheats("Cheaty".into()));
        p.write("Clash/A b/romfs/a", b"a");
        p.write("Clash/a-b/romfs/a", b"a");
        assert_eq!(
            problem("Clash"),
            Problem::SameName("Clash".into(), "a-b".into())
        );
        let inside = p.profile.join("mods/Here");
        fs::create_dir_all(inside.join("romfs")).unwrap();
        assert_eq!(
            read(&inside, &p.profile).unwrap_err(),
            Problem::InProfile("Here".into())
        );
        assert_eq!(
            read(&p.root.join("gone"), &p.profile).unwrap_err(),
            Problem::NoPermission("gone".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_folders_and_links_are_refused() {
        use std::os::unix::fs::PermissionsExt;
        let p = place();
        p.write("Locked/romfs/a", b"a");
        let locked = p.root.join("Locked/romfs");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        // (root reads everything: the check only means something for a player's account)
        if fs::read_dir(&locked).is_err() {
            assert_eq!(
                p.read("Locked"),
                Err(Problem::NoPermission("Locked".into()))
            );
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        p.write("Linked/romfs/a", b"a");
        std::os::unix::fs::symlink("/etc", p.root.join("Linked/romfs/etc")).unwrap();
        assert_eq!(p.read("Linked"), Err(Problem::Unsafe("Linked".into())));
    }

    #[test]
    fn zips_that_lead_outside_are_refused_and_good_ones_unpack() {
        let p = place();
        p.zip("slip.zip", &[("romfs/../../evil", b"x")]);
        assert_eq!(p.read("slip.zip"), Err(Problem::Unsafe("slip.zip".into())));
        let path = p.root.join("link.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        zip.start_file("romfs/a", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"a").unwrap();
        zip.add_symlink("romfs/b", "/etc/passwd", SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap();
        assert_eq!(p.read("link.zip"), Err(Problem::Unsafe("link.zip".into())));
        let out = tempfile::tempdir().unwrap();
        assert_eq!(
            unpack(&path, out.path()),
            Err(Problem::Unsafe("link.zip".into()))
        );
        let slip = p.root.join("slip.zip");
        let out = tempfile::tempdir().unwrap();
        assert_eq!(
            unpack(&slip, out.path()),
            Err(Problem::Unsafe("slip.zip".into()))
        );
        assert!(!out.path().parent().unwrap().join("evil").exists());
        let good = p.zip(
            "good.zip",
            &[("Mod/RomFS/a/b.bin", b"data"), ("__MACOSX/x", b"junk")],
        );
        let out = tempfile::tempdir().unwrap();
        unpack(&good, out.path()).unwrap();
        assert_eq!(
            fs::read(out.path().join("Mod/RomFS/a/b.bin")).unwrap(),
            b"data"
        );
        assert!(!out.path().join("__MACOSX").exists());
    }

    #[test]
    fn each_problem_says_what_was_found_and_what_to_do() {
        let w = Words::default();
        let n = || "Thing".to_owned();
        let all = [
            (Problem::OldFormat(n()), "older format (mod.json)"),
            (Problem::Archive(n()), "Extract Thing first"),
            (Problem::UnreadableArchive(n()), "Could not extract Thing"),
            (Problem::Empty(n()), "is empty"),
            (Problem::NoMod(n(), vec!["a.txt".into()]), "Found: a.txt."),
            (
                Problem::Several(n(), vec!["A".into(), "B".into()]),
                "several Longshot mods: A, B",
            ),
            (
                Problem::Mixed(n(), vec!["A".into()]),
                "emulator mods together: A",
            ),
            (Problem::Damaged(n()), "Download it again"),
            (Problem::Password(n()), "password"),
            (Problem::TooLarge(n()), "512 MB"),
            (
                Problem::OtherGame(n(), "0100000000010000".into()),
                "title ID 0100000000010000",
            ),
            (Problem::Save(n()), "Saves page"),
            (Problem::GameFile(n()), "game file, not a mod"),
            (Problem::InProfile(n()), "already inside this profile"),
            (Problem::NoPermission(n()), "cannot read Thing"),
            (Problem::Exists(n()), "already has a mod named Thing"),
            (Problem::SameName(n(), "x".into()), "same name, x"),
            (Problem::OnlyCheats(n()), "only cheats"),
            (Problem::TooDeep(n()), "Extract the zip"),
            (Problem::NoTools(n()), "no mod tools"),
            (Problem::NotMod(n()), "is not a mod"),
            (Problem::Unsafe(n()), "links or paths"),
            (Problem::Changed, "changed after you reviewed it"),
        ];
        for (problem, said) in all {
            let text = problem.say(&w);
            assert!(text.contains(said), "{text}");
            assert!(
                problem == Problem::Changed || text.contains("Thing"),
                "{text}"
            );
            assert_eq!(problem.to_string(), text);
        }
    }
}
