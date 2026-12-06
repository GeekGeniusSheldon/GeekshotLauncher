//! Reclaim recognized generated files without deleting a directory tree or changing the game registries.
#[cfg(test)]
mod preservation;
mod scan;
#[cfg(test)]
mod tests;

use crate::{Game, MainWindow, Preferences, game, home, players};
use anyhow::{Context, Result, ensure};
use slint::{ComponentHandle, Model};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct File {
    pub(super) category: &'static str,
    group: PathBuf,
    lock: Option<PathBuf>,
    identity: (u64, u64, u64),
    len: u64,
    modified: SystemTime,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
enum Scope {
    #[default]
    All,
    Previous,
    Selected(BTreeSet<String>),
    Folder(PathBuf, String),
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) files: BTreeMap<PathBuf, File>,
    scope: Scope,
}

pub(super) use crate::fsx::direct;

impl Plan {
    fn keep_shared(&mut self) {
        let mut links = HashMap::new();
        for f in self.files.values().filter(|f| f.identity.2 > 1) {
            *links.entry(f.identity).or_insert(0) += 1;
        }
        self.files
            .retain(|_, f| f.identity.2 == 1 || links.get(&f.identity) == Some(&f.identity.2));
    }

    fn size(&self) -> u64 {
        let mut seen = BTreeSet::new();
        self.files
            .values()
            .filter(|f| seen.insert(f.identity))
            .map(|f| f.len)
            .sum()
    }

    fn categories(&self) -> Vec<crate::SettingToggle> {
        let mut groups = BTreeMap::new();
        for file in self.files.values() {
            *groups.entry(file.category).or_insert(0usize) += 1;
        }
        groups
            .into_iter()
            .map(|(name, count)| crate::SettingToggle {
                key: name.into(),
                label: format!(
                    "{name} · {count} {}",
                    if count == 1 { "file" } else { "files" }
                )
                .into(),
                checked: true,
                enabled: true,
            })
            .collect()
    }

    fn selected_size(&self, categories: &BTreeSet<String>) -> u64 {
        let mut links = HashMap::new();
        for file in self
            .files
            .values()
            .filter(|file| categories.contains(file.category))
        {
            links.entry(file.identity).or_insert((0, file.len)).0 += 1;
        }
        links
            .into_iter()
            .filter(|(id, (count, _))| id.2 == *count)
            .map(|(_, (_, bytes))| bytes)
            .sum()
    }

    fn select(&mut self, categories: BTreeSet<String>) {
        self.files
            .retain(|_, file| categories.contains(file.category));
        self.keep_shared();
        self.scope = Scope::Selected(categories);
    }

    fn review(&self) -> String {
        if let Scope::Folder(folder, _) = &self.scope
            && self.files.len() <= 100
        {
            return self
                .files
                .iter()
                .map(|(path, file)| {
                    format!(
                        "{}  ·  {}",
                        super::format_size(file.len),
                        path.strip_prefix(folder).unwrap_or(path).display()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        let mut groups = BTreeMap::<_, (usize, u64)>::new();
        let mut counted = BTreeSet::new();
        for file in self.files.values() {
            let entry = groups.entry(&file.group).or_default();
            entry.0 += 1;
            if counted.insert(file.identity) {
                entry.1 += file.len;
            }
        }
        groups
            .into_iter()
            .map(|(path, (n, bytes))| {
                format!(
                    "{}  ·  {} {}  ·  {}",
                    super::format_size(bytes),
                    n,
                    if n == 1 { "file" } else { "files" },
                    home::display(path)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[cfg(test)]
    fn execute(&self, root: &Path) -> Result<()> {
        self.execute_with_progress(root, |_, _| {})
    }

    fn execute_with_progress(&self, root: &Path, progress: impl FnMut(usize, usize)) -> Result<()> {
        let _lease = game::move_lease(root)?;
        let groups: BTreeSet<_> = self
            .files
            .values()
            .map(|file| file.group.as_path())
            .collect();
        players::ensure_paths_idle(&groups.into_iter().collect::<Vec<_>>())?;
        let paths: BTreeSet<_> = self
            .files
            .values()
            .filter_map(|f| f.lock.as_ref())
            .collect();
        let mut locks = Vec::new();
        for path in paths {
            ensure!(
                path.parent().is_some_and(direct)
                    && (direct(path)
                        || fs::symlink_metadata(path)
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)),
                "A build lock changed. Review these files again."
            );
            let file = fs::File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            locks.push(
                home::FileLease::try_acquire(file, crate::fsx::LockMode::Exclusive)
                    .with_context(|| format!("A build is using {}.", home::display(path)))?,
            );
        }
        ensure!(
            *self == scan::plan_for(root, &self.scope)?,
            "Build files changed. Review the cleanup again."
        );
        // Invalidate the builder's unpack stamp before removing even the first
        // extracted file. Keep the provenance so the other half can be cleaned later.
        for game in self
            .files
            .values()
            .filter(|file| matches!(file.category, "Extracted RomFS" | "Extracted ExeFS"))
            .map(|file| &file.group)
            .collect::<BTreeSet<_>>()
        {
            let stamp = game.join(scan::UNPACK_STAMP);
            if direct(&stamp) {
                let retired = game.join(scan::RETIRED_STAMP);
                if retired.try_exists()? {
                    anyhow::ensure!(
                        direct(&retired) && fs::read(&retired)? == fs::read(&stamp)?,
                        "Extraction changed. Review these files again."
                    );
                    fs::remove_file(stamp)?;
                } else {
                    fs::rename(stamp, retired)?;
                }
            }
        }
        remove_files(&self.files, progress)?;
        // The previous launcher's folders are not refilled: leave none of them empty.
        if self.scope != Scope::All {
            remove_emptied_folders(&self.files);
        }
        Ok(())
    }
}

/// Remove the folders the cleanup left empty, from each file's folder up to its group, never
/// above it. A folder that still holds anything, or is a link, stays.
fn remove_emptied_folders(files: &BTreeMap<PathBuf, File>) {
    let mut folders: Vec<&Path> = files
        .iter()
        .flat_map(|(path, file)| {
            path.ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(&file.group))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    // Deepest first, so a parent is empty once its children are gone.
    folders.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
    for dir in folders {
        if fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && !super::is_link(&m)) {
            let _ = fs::remove_dir(dir);
        }
    }
}

/// Remove each reviewed file while it is still the file reviewed, at the place reviewed:
/// a folder on its way that became a link stops the cleanup.
fn remove_files(
    files: &BTreeMap<PathBuf, File>,
    mut progress: impl FnMut(usize, usize),
) -> Result<()> {
    let total = files.len();
    progress(0, total);
    for (index, (path, file)) in files.iter().enumerate() {
        remove_reviewed(path, file)?;
        progress(index + 1, total);
    }
    Ok(())
}

fn unchanged(meta: &fs::Metadata, identity: Option<(u64, u64, u64)>, file: &File) -> bool {
    !super::is_link(meta)
        && meta.is_file()
        && meta.len() == file.len
        && meta.modified().is_ok_and(|time| time == file.modified)
        && identity.is_some_and(|id| (id.0, id.1) == (file.identity.0, file.identity.1))
}

/// One handle checks the file and deletes it. The scan recorded each file at its resolved
/// path, so the path the handle was opened at must be that one: a link at any level, the
/// file itself included, leads elsewhere. An extraction holds hundreds of thousands of
/// files: reading only the attributes keeps the antivirus from scanning each one, and
/// checking the path through the handle replaces a check of every folder above every file.
#[cfg(windows)]
fn remove_reviewed(path: &Path, file: &File) -> Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FileDispositionInfoEx,
        SetFileInformationByHandle,
    };
    let changed = "A file changed. Review the cleanup again.";
    let failed = || format!("Could not remove {}.", home::display(path));
    let handle = match fs::OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
    {
        Ok(handle) => handle,
        // (a folder put in the file's place does not open as a file)
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                || fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) =>
        {
            anyhow::bail!(changed)
        }
        Err(e) => return Err(e).with_context(failed),
    };
    let meta = handle.metadata().with_context(failed)?;
    ensure!(
        unchanged(&meta, super::handle_identity(&handle), file)
            && final_path(&handle).is_ok_and(|actual| actual == path),
        changed
    );
    let set = |class, info: *const std::ffi::c_void, size: usize| {
        // The record lives across the call and its size is the one given.
        unsafe { SetFileInformationByHandle(handle.as_raw_handle(), class, info, size as u32) != 0 }
    };
    // POSIX semantics take the name away at once, and a read-only file goes too, as with
    // fs::remove_file. A file system without them (FAT) or a Windows older than 10 1809
    // deletes the file when the handle closes, which is at the end of this function.
    let posix = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    if !set(
        FileDispositionInfoEx,
        (&raw const posix).cast(),
        size_of_val(&posix),
    ) {
        remove_legacy(&handle).with_context(failed)?;
    }
    Ok(())
}

/// Legacy disposition requires clearing read-only first. Reopen the checked file by
/// handle, so a path replacement cannot redirect the attribute change.
#[cfg(windows)]
fn remove_legacy(handle: &fs::File) -> std::io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_BASIC_INFO, FILE_DISPOSITION_INFO,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_WRITE_ATTRIBUTES, FileBasicInfo, FileDispositionInfo,
            GetFileInformationByHandleEx, ReOpenFile, SetFileInformationByHandle,
        },
    };
    let set = |handle: &fs::File, class, info: *const std::ffi::c_void, size: usize| unsafe {
        SetFileInformationByHandle(handle.as_raw_handle(), class, info, size as u32) != 0
    };
    let mut basic: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
    if unsafe {
        GetFileInformationByHandleEx(
            handle.as_raw_handle(),
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of_val(&basic) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let attributes = if basic.FileAttributes & FILE_ATTRIBUTE_READONLY != 0 {
        let raw = unsafe {
            ReOpenFile(
                handle.as_raw_handle(),
                FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                0,
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        let attributes = unsafe { fs::File::from_raw_handle(raw) };
        // Zero times leave them unchanged. Preserve the other attributes.
        basic.CreationTime = 0;
        basic.LastAccessTime = 0;
        basic.LastWriteTime = 0;
        basic.ChangeTime = 0;
        basic.FileAttributes &= !FILE_ATTRIBUTE_READONLY;
        if basic.FileAttributes == 0 {
            basic.FileAttributes = FILE_ATTRIBUTE_NORMAL;
        }
        if !set(
            &attributes,
            FileBasicInfo,
            (&raw const basic).cast(),
            size_of_val(&basic),
        ) {
            return Err(std::io::Error::last_os_error());
        }
        Some(attributes)
    } else {
        None
    };
    let legacy = FILE_DISPOSITION_INFO { DeleteFile: true };
    if !set(
        handle,
        FileDispositionInfo,
        (&raw const legacy).cast(),
        size_of_val(&legacy),
    ) {
        let error = std::io::Error::last_os_error();
        if let Some(attributes) = attributes {
            basic.FileAttributes &= !FILE_ATTRIBUTE_NORMAL;
            basic.FileAttributes |= FILE_ATTRIBUTE_READONLY;
            if !set(
                &attributes,
                FileBasicInfo,
                (&raw const basic).cast(),
                size_of_val(&basic),
            ) {
                let restore_error = std::io::Error::last_os_error();
                return Err(std::io::Error::new(
                    restore_error.kind(),
                    format!("{error}; could not restore the read-only attribute: {restore_error}"),
                ));
            }
        }
        return Err(error);
    }
    Ok(())
}

/// The path an open file was reached at, spelled as fs::canonicalize spells it (which asks
/// Windows the same way): every link on the way resolved.
#[cfg(windows)]
fn final_path(handle: &fs::File) -> std::io::Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };
    let mut buffer = vec![0u16; 512];
    loop {
        let size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // Windows writes at most size characters into the buffer.
        let written = unsafe {
            GetFinalPathNameByHandleW(
                handle.as_raw_handle(),
                buffer.as_mut_ptr(),
                size,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        match written {
            0 => return Err(std::io::Error::last_os_error()),
            // (too small: the size needed, its terminating zero included)
            needed if needed >= buffer.len() => buffer.resize(needed, 0),
            length => return Ok(std::ffi::OsString::from_wide(&buffer[..length]).into()),
        }
    }
}

/// On Linux a check of each folder above the file is cheap, and the file goes by its path.
#[cfg(not(windows))]
fn remove_reviewed(path: &Path, file: &File) -> Result<()> {
    ensure!(direct(path), "A file changed. Review the cleanup again.");
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!("A file changed. Review the cleanup again.")
        }
        meta => meta?,
    };
    ensure!(
        unchanged(&meta, super::file_identity(path, &meta), file),
        "A file changed. Review the cleanup again."
    );
    fs::remove_file(path).with_context(|| format!("Could not remove {}.", home::display(path)))
}

pub(super) fn previous_plan(root: &Path) -> Result<Plan> {
    scan::plan_for(root, &Scope::Previous)
}

fn selected(prefs: &Preferences<'_>) -> BTreeSet<String> {
    prefs
        .get_reclaim_categories()
        .iter()
        .filter(|row| row.checked)
        .map(|row| row.key.to_string())
        .collect()
}

pub(crate) fn bind(ui: &MainWindow, root: &Path, snapshot: Arc<Mutex<Option<super::Snapshot>>>) {
    let reviewed = Arc::new(Mutex::new(None::<Plan>));
    let weak = ui.as_weak();
    let choices = reviewed.clone();
    ui.global::<Preferences>()
        .on_toggle_reclaim(move |index, checked| {
            let Some(ui) = weak.upgrade() else { return };
            let prefs = ui.global::<Preferences>();
            let model = prefs.get_reclaim_categories();
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            let Some(mut row) = model.row_data(index) else {
                return;
            };
            row.checked = checked;
            model.set_row_data(index, row);
            if let Some(plan) = choices.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let categories = selected(&prefs);
                prefs.set_reclaim_selected(!categories.is_empty());
                prefs.set_reclaim_size(super::format_size(plan.selected_size(&categories)).into());
            }
        });
    let weak = ui.as_weak();
    let root = root.to_owned();
    ui.global::<Preferences>()
        .on_reclaim_build_files(move |confirm, previous, category| {
            let Some(ui) = weak.upgrade() else { return };
            let prefs = ui.global::<Preferences>();
            if crate::busy(&ui) || ui.global::<Game>().get_playing() {
                prefs.set_status("Finish running builds and close Longshot first.".into());
                return;
            }
            if prefs.get_cleaning() {
                return;
            }
            // Storage already inspected these files. Present that exact selection now.
            // execute() checks it against the filesystem again after confirmation.
            if !confirm && !previous.is_empty() {
                let view = snapshot.lock().unwrap_or_else(|e| e.into_inner());
                let Some(view) = view.as_ref() else { return };
                let mut plan = if previous == "previous" {
                    view.previous.clone()
                } else {
                    let folder = PathBuf::from(previous.as_str());
                    let files = view
                        .previous
                        .files
                        .range(folder.clone()..)
                        .take_while(|(path, _)| path.starts_with(&folder))
                        .filter(|(_, file)| file.category == category.as_str())
                        .map(|(path, file)| (path.clone(), file.clone()))
                        .collect();
                    Plan {
                        files,
                        scope: Scope::Folder(folder, category.to_string()),
                    }
                };
                plan.keep_shared();
                prefs.set_status("".into());
                prefs.set_reclaim_previous(true);
                prefs.set_reclaim_selected(!plan.files.is_empty());
                prefs.set_reclaim_categories(if plan.scope == Scope::Previous {
                    slint::ModelRc::new(slint::VecModel::from(plan.categories()))
                } else {
                    Default::default()
                });
                prefs.set_reclaim_folder(match &plan.scope {
                    Scope::Folder(folder, label) => {
                        format!("{label} · {}", home::display(folder)).into()
                    }
                    _ => Default::default(),
                });
                prefs.set_reclaim_size(super::format_size(plan.size()).into());
                prefs.set_reclaim_list(if plan.files.is_empty() {
                    "No files to clean up.".into()
                } else {
                    plan.review().into()
                });
                *reviewed.lock().unwrap_or_else(|e| e.into_inner()) = Some(plan);
                return;
            }
            let choices = selected(&prefs);
            prefs.set_cleaning(true);
            prefs.set_reclaim_running(confirm);
            prefs.set_reclaim_total(0);
            prefs.set_reclaim_removed(0);
            if !confirm {
                prefs.set_reclaim_categories(Default::default());
                prefs.set_reclaim_list("".into());
                prefs.set_reclaim_size("".into());
            }
            prefs.set_status("".into());
            let (root, weak, reviewed) = (root.clone(), ui.as_weak(), reviewed.clone());
            std::thread::spawn(move || {
                let result = (|| -> Result<Option<Plan>> {
                    let mut last = reviewed.lock().unwrap_or_else(|e| e.into_inner());
                    if confirm {
                        let mut plan = last
                            .take()
                            .context("Review these files before cleaning up.")?;
                        if plan.scope == Scope::Previous {
                            ensure!(!choices.is_empty(), "Select files to clean up.");
                            plan.select(choices);
                        }
                        let mut last_update = std::time::Instant::now();
                        plan.execute_with_progress(&root, |removed, total| {
                            if removed <= 1
                                || removed == total
                                || last_update.elapsed() >= std::time::Duration::from_millis(100)
                            {
                                last_update = std::time::Instant::now();
                                let _ = weak.upgrade_in_event_loop(move |ui| {
                                    let prefs = ui.global::<Preferences>();
                                    prefs.set_reclaim_total(total as i32);
                                    prefs.set_reclaim_removed(removed as i32);
                                });
                            }
                        })?;
                        return Ok(None);
                    }
                    *last = None;
                    Ok(Some(scan::plan_for(&root, &Scope::All)?))
                })();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    let p = ui.global::<Preferences>();
                    p.set_cleaning(false);
                    p.set_reclaim_running(false);
                    if confirm {
                        p.set_reclaim_list(Default::default());
                        p.set_reclaim_categories(Default::default());
                    }
                    match result {
                        Ok(Some(plan)) if !plan.files.is_empty() => {
                            p.set_reclaim_selected(true);
                            p.set_reclaim_previous(false);
                            p.set_reclaim_folder(Default::default());
                            p.set_reclaim_size(super::format_size(plan.size()).into());
                            p.set_reclaim_list(plan.review().into());
                            *reviewed.lock().unwrap_or_else(|e| e.into_inner()) = Some(plan);
                        }
                        Ok(Some(_)) => p.set_status("No unused build files to clean up.".into()),
                        Ok(None) => {
                            p.invoke_measure();
                            p.set_status("Unused build files removed.".into());
                        }
                        Err(e) => {
                            p.set_reclaim_selected(false);
                            p.set_reclaim_list(format!("{e:#}").into());
                            p.invoke_measure();
                        }
                    }
                });
            });
        });
}
