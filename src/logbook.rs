//! Local session logs from the launcher and selected build. Logs are only read on this page.
mod entries;
mod transcript;
use crate::{Game, LogEntry, Logbook, MainWindow, game, players};
use anyhow::{Context, Result, ensure};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};
pub(crate) use transcript::{BuildLog, Transcript};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn visible_build_log(ui: &MainWindow) -> BuildLog {
    if ui.get_page() == crate::Page::Launch {
        BuildLog::Launch
    } else {
        BuildLog::Build
    }
}

const SESSIONS: [(&str, &str); 6] = [
    ("Launcher · current session", "launcher.log"),
    ("Build · latest session", "last-build.log"),
    ("Launch · latest session", "last-launch.log"),
    ("Launcher · previous session", "launcher.1.log"),
    ("Play shortcut", "play.log"),
    ("Play shortcut · previous session", "play.1.log"),
];

fn add_files(
    rows: &mut Vec<(&'static str, PathBuf)>,
    folder: &Path,
    names: &[(&'static str, &str)],
) {
    if !players::is_dir(folder) {
        return;
    }
    rows.extend(names.iter().filter_map(|&(label, filename)| {
        let path = folder.join(filename);
        players::is_file(&path).then_some((label, path))
    }));
}

fn available(root: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut rows = Vec::new();
    if let Ok(build) = game::selected_build(root) {
        add_files(
            &mut rows,
            &build.join("logs"),
            &[
                ("Game · latest session", "longshot_log.txt"),
                ("Game · previous session", "longshot_log.1.txt"),
                ("Game · update", "longshot_update.log"),
            ],
        );
    }
    add_files(&mut rows, &root.join("logs"), &SESSIONS);
    rows
}

fn local(time: SystemTime) -> chrono::DateTime<chrono::Local> {
    time.into()
}

/// The name "Save a copy" proposes: which log it is and the day it was last written.
fn copy_name(path: &Path, modified: Option<SystemTime>) -> String {
    let kind = match path.file_name().and_then(|s| s.to_str()) {
        Some("longshot_log.txt") => "game".into(),
        Some("longshot_log.1.txt") => "game-previous".into(),
        Some("longshot_update.log") => "game-update".into(),
        Some("last-build.log") => "build".into(),
        Some("last-launch.log") => "launch".into(),
        Some("launcher.log") => "launcher".into(),
        Some("launcher.1.log") => "launcher-previous".into(),
        Some("play.log") => "play-shortcut".into(),
        Some("play.1.log") => "play-shortcut-previous".into(),
        // A log this list doesn't name yet keeps its own stem.
        _ => path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("log")
            .replace(['_', '.', ' '], "-"),
    };
    match modified {
        Some(time) => format!("longshot-{kind}-{}.txt", local(time).format("%Y-%m-%d")),
        None => format!("longshot-{kind}.txt"),
    }
}

/// When in the index, in UTC as the launcher's own log writes it.
fn utc(time: SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(time)
        .format("%Y-%m-%d %H:%M:%S UTC")
        .to_string()
}

/// The name "Save all logs" proposes, from when it is saved.
fn bundle_name(now: chrono::DateTime<chrono::Local>) -> String {
    format!("longshot-logs-{}.zip", now.format("%Y-%m-%d-%H%M"))
}

const INDEX: &str = "index.txt";

/// Saves every log the page lists into one zip at `out`: each under its own file name, and an
/// index.txt that names the launcher, the selected game and each file. It stays on this PC.
fn save_all(root: &Path, out: &Path) -> Result<()> {
    let logs = available(root);
    ensure!(!logs.is_empty(), "There is no local session log to save.");
    let header = format!(
        "Longshot Launcher logs\nLauncher: {}\nGame: {}\nSaved: {}\n",
        crate::update::own_tag(),
        game::selected_tag(root).unwrap_or_else(|| "none selected".into()),
        utc(SystemTime::now()),
    );
    write_bundle(out, &header, &logs)
}

fn write_bundle(out: &Path, header: &str, logs: &[(&str, PathBuf)]) -> Result<()> {
    let dest =
        tempfile::NamedTempFile::new_in(out.parent().context("Choose a destination folder.")?)?;
    let mut zip = ZipWriter::new(dest.reopen()?);
    let mut index = format!("{header}\nFiles:\n");
    let mut names = HashSet::from([INDEX.to_owned()]);
    for (label, path) in logs {
        let file = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("log.txt");
        let mut name = file.to_owned();
        for n in 2.. {
            if names.insert(name.clone()) {
                break;
            }
            name = format!("{n}-{file}");
        }
        // A log can rotate away between the list and the copy: say so rather than lose the rest.
        let opened = File::open(path).and_then(|input| Ok((input.metadata()?, input)));
        let (meta, input) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                index.push_str(&format!("{name}  not included: {e}  ({label})\n"));
                continue;
            }
        };
        let modified = meta.modified().ok();
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(players::zip_time(modified.unwrap_or_else(SystemTime::now)))
            .large_file(meta.len() >= u64::from(u32::MAX));
        zip.start_file(name.as_str(), options)?;
        // The launcher keeps writing its own log: copy what it held when the copy started.
        let bytes = std::io::copy(&mut input.take(meta.len()), &mut zip)?;
        let when = modified.map_or_else(|| "unknown".to_owned(), utc);
        index.push_str(&format!(
            "{name}  {bytes} bytes  modified {when}  ({label})\n"
        ));
    }
    zip.start_file(
        INDEX,
        SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(players::zip_time(SystemTime::now())),
    )?;
    std::io::Write::write_all(&mut zip, index.as_bytes())?;
    zip.finish()?.sync_all()?;
    dest.persist(out)?;
    Ok(())
}

const PREVIEW_BYTES: u64 = 1 << 20;

fn read_session(path: &Path) -> Result<(ModelRc<LogEntry>, bool)> {
    ensure!(
        path.parent().is_some_and(players::is_dir) && players::is_file(path),
        "Choose a regular session log."
    );
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(PREVIEW_BYTES);
    let mut partial = false;
    if start > 0 {
        file.seek(SeekFrom::Start(start - 1))?;
        let mut previous = [0u8];
        file.read_exact(&mut previous)?;
        partial = previous[0] != b'\n';
    }
    let mut bytes = Vec::new();
    file.take(PREVIEW_BYTES).read_to_end(&mut bytes)?;
    let session = match path.file_name().and_then(|s| s.to_str()) {
        Some("last-build.log" | "last-launch.log") => "build",
        Some("launcher.log" | "launcher.1.log" | "play.log" | "play.1.log") => "launcher",
        _ => "game",
    };
    let mut reader = entries::Reader::new(session);
    let rows = String::from_utf8_lossy(&bytes)
        .lines()
        .skip(usize::from(partial))
        .filter_map(|line| reader.line(line))
        .collect::<Vec<_>>();
    Ok((ModelRc::new(VecModel::from(rows)), start != 0))
}

fn raw(ui: &MainWindow, path: &Path) -> slint::SharedString {
    let result = || -> Result<String> {
        ensure!(
            path.parent().is_some_and(players::is_dir) && players::is_file(path),
            "There is no local session log to copy."
        );
        Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned())
    };
    match result() {
        Ok(text) => text.into(),
        Err(e) => {
            ui.set_notice(e.to_string().into());
            Default::default()
        }
    }
}

fn selected(ui: &MainWindow, home: &Path) -> Option<PathBuf> {
    let book = ui.global::<Logbook>();
    let name = book
        .get_sessions()
        .row_data(usize::try_from(book.get_selected()).ok()?)?;
    available(home)
        .into_iter()
        .find(|(label, _)| *label == name.as_str())
        .map(|(_, path)| path)
}
pub fn refresh(ui: &MainWindow, root: &Path) -> Result<()> {
    let book = ui.global::<Logbook>();
    let sessions = available(root);
    let labels: Vec<_> = sessions.iter().map(|(label, _)| (*label).into()).collect();
    book.set_sessions(ModelRc::new(VecModel::from(labels)));
    let index = usize::try_from(book.get_selected())
        .unwrap_or(0)
        .min(sessions.len().saturating_sub(1));
    if let Some((_, path)) = sessions.get(index) {
        book.set_selected(index as i32);
        let (rows, tail) = read_session(path)?;
        book.set_rows(rows);
        book.set_tail(tail);
    } else {
        book.set_selected(-1);
        book.set_rows(Default::default());
        book.set_tail(false);
    }
    Ok(())
}

pub fn bind(ui: &MainWindow, root: &Path) {
    let book = ui.global::<Logbook>();
    let (weak, path) = (ui.as_weak(), root.to_owned());
    book.on_reload(move || {
        if let Some(ui) = weak.upgrade()
            && let Err(error) = refresh(&ui, &path)
        {
            ui.set_notice(error.to_string().into());
        }
    });
    let weak = ui.as_weak();
    book.on_select(move |index| {
        if let Some(ui) = weak.upgrade() {
            let book = ui.global::<Logbook>();
            book.set_selected(index);
            book.invoke_reload();
        }
    });
    let (weak, folder) = (ui.as_weak(), root.join("logs"));
    book.on_folder(move || {
        if let Err(e) = open::that_detached(&folder)
            && let Some(ui) = weak.upgrade()
        {
            ui.set_notice(e.to_string().into());
        }
    });
    let (weak, home) = (ui.as_weak(), root.to_owned());
    book.on_raw(move || {
        weak.upgrade()
            .and_then(|ui| selected(&ui, &home).map(|p| raw(&ui, &p)))
            .unwrap_or_default()
    });
    let (weak, home) = (ui.as_weak(), root.to_owned());
    book.on_save(move || {
        let Some(ui) = weak.upgrade() else { return };
        let Some(source) = selected(&ui, &home) else {
            return;
        };
        let modified = source.metadata().and_then(|m| m.modified()).ok();
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(copy_name(&source, modified))
            .save_file()
        else {
            return;
        };
        let save = || -> Result<()> {
            let mut input = File::open(&source)?;
            let mut output = tempfile::NamedTempFile::new_in(
                path.parent().context("Choose a destination folder")?,
            )?;
            std::io::copy(&mut input, &mut output)?;
            output.persist(path)?;
            Ok(())
        };
        if let Err(e) = save() {
            ui.set_notice(format!("Saving the log: {e}").into());
        }
    });
    let (weak, home) = (ui.as_weak(), root.to_owned());
    book.on_save_all(move || {
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(bundle_name(chrono::Local::now()))
            .add_filter("Zip", &["zip"])
            .save_file()
        else {
            return;
        };
        // A game log can be large: compress it away from the window's thread.
        let (weak, home) = (weak.clone(), home.clone());
        std::thread::spawn(move || {
            if let Err(e) = save_all(&home, &path) {
                let notice = format!("Saving the logs: {e}");
                let _ = weak.upgrade_in_event_loop(move |ui| ui.set_notice(notice.into()));
            }
        });
    });
    book.on_filter(|rows, search, level| {
        if search.is_empty() && level == "DEBUG" {
            return rows;
        }
        let needle = search.to_lowercase();
        let filtered = rows
            .iter()
            .filter(|row| {
                (match level.as_str() {
                    "ERROR" => row.level == "ERROR",
                    "WARN" => matches!(row.level.as_str(), "WARN" | "ERROR"),
                    "INFO" => row.level != "DEBUG",
                    _ => true,
                }) && [&row.time, &row.level, &row.source, &row.message]
                    .iter()
                    .any(|part| part.to_lowercase().contains(&needle))
            })
            .collect::<Vec<_>>();
        ModelRc::new(VecModel::from(filtered))
    });
    let live = ui.global::<Game>();
    let (weak, logs) = (ui.as_weak(), root.join("logs"));
    let previous = std::cell::Cell::new(None);
    live.on_refresh_log(move || {
        let Some(ui) = weak.upgrade() else { return };
        let kind = visible_build_log(&ui);
        let path = logs.join(kind.filename());
        if !path.parent().is_some_and(players::is_dir) || !players::is_file(&path) {
            return;
        }
        let stamp = path
            .metadata()
            .ok()
            .map(|m| (kind, m.len(), m.modified().ok()));
        let game = ui.global::<Game>();
        if stamp != previous.get() || game.get_log_rows().row_count() == 0 {
            if let Ok((rows, tail)) = read_session(&path) {
                game.set_log_rows(rows);
                game.set_log_tail(tail);
            }
            previous.set(stamp);
        }
    });
    let (weak, logs) = (ui.as_weak(), root.join("logs"));
    live.on_raw_log(move || {
        weak.upgrade()
            .map(|ui| raw(&ui, &logs.join(visible_build_log(&ui).filename())))
            .unwrap_or_default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use zip::ZipArchive;

    fn entries(zip: &Path) -> Result<Vec<(String, String)>> {
        let mut archive = ZipArchive::new(File::open(zip)?)?;
        (0..archive.len())
            .map(|i| {
                let mut entry = archive.by_index(i)?;
                let mut text = String::new();
                entry.read_to_string(&mut text)?;
                Ok((entry.name()?.into_owned(), text))
            })
            .collect()
    }

    #[test]
    fn save_all_zips_every_listed_log_with_an_index() -> Result<()> {
        let home = tempfile::tempdir()?;
        let logs = home.path().join("logs");
        fs::create_dir(&logs)?;
        fs::write(logs.join("launcher.log"), "launcher started\n")?;
        fs::write(logs.join("last-build.log"), "built\n")?;
        fs::write(logs.join("notes.txt"), "not a session log")?;
        let out = home.path().join("bundle.zip");
        save_all(home.path(), &out)?;
        let files: std::collections::HashMap<_, _> = entries(&out)?.into_iter().collect();
        let mut names: Vec<_> = files.keys().map(String::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, [INDEX, "last-build.log", "launcher.log"]);
        assert_eq!(files["launcher.log"], "launcher started\n");
        assert_eq!(files["last-build.log"], "built\n");
        let mut left: Vec<_> = fs::read_dir(home.path())?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<std::io::Result<_>>()?;
        left.sort();
        assert_eq!(
            left,
            ["bundle.zip", "logs"],
            "no temporary file is left behind"
        );
        let index = &files[INDEX];
        assert!(index.starts_with("Longshot Launcher logs\n"), "{index}");
        assert!(index.contains(&format!("Launcher: {}\n", crate::update::own_tag())));
        assert!(index.contains("Game: none selected\n"));
        assert!(index.contains("\nSaved: 20"), "{index}");
        assert!(
            index.contains("launcher.log  17 bytes  modified 20"),
            "{index}"
        );
        assert!(index.contains(" UTC  (Launcher"), "{index}");
        assert!(
            index.contains("last-build.log  6 bytes  modified "),
            "{index}"
        );
        assert!(!index.contains("notes.txt"));
        assert!(!index.contains(&home.path().display().to_string()));
        Ok(())
    }

    #[test]
    fn save_all_refuses_an_empty_list_and_keeps_names_apart() -> Result<()> {
        let home = tempfile::tempdir()?;
        assert!(save_all(home.path(), &home.path().join("none.zip")).is_err());
        assert!(!home.path().join("none.zip").exists());
        let (game, launcher) = (home.path().join("game"), home.path().join("launcher"));
        fs::create_dir(&game)?;
        fs::create_dir(&launcher)?;
        fs::write(game.join("play.log"), "game")?;
        fs::write(launcher.join("play.log"), "launcher")?;
        fs::write(launcher.join(INDEX), "a log named like the index")?;
        let out = home.path().join("bundle.zip");
        let logs = [
            ("Game", game.join("play.log")),
            ("Launcher", launcher.join("play.log")),
            ("Odd", launcher.join(INDEX)),
            ("Gone", launcher.join("launcher.1.log")),
        ];
        write_bundle(&out, "Header\n", &logs)?;
        let files = entries(&out)?;
        let names: Vec<_> = files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["play.log", "2-play.log", "2-index.txt", INDEX]);
        assert_eq!(files[1].1, "launcher");
        assert!(files[3].1.starts_with("Header\n\nFiles:\n"));
        assert!(files[3].1.contains("launcher.1.log  not included: "));
        Ok(())
    }

    #[test]
    fn proposed_names_say_which_log_and_when() {
        let day = SystemTime::UNIX_EPOCH + Duration::from_secs(1_795_000_000);
        let date = local(day).format("%Y-%m-%d").to_string();
        let name = |file: &str| copy_name(Path::new("logs").join(file).as_path(), Some(day));
        assert_eq!(
            name("longshot_log.txt"),
            format!("longshot-game-{date}.txt")
        );
        assert_eq!(
            name("launcher.1.log"),
            format!("longshot-launcher-previous-{date}.txt")
        );
        assert_eq!(name("last-build.log"), format!("longshot-build-{date}.txt"));
        assert_eq!(
            name("longshot_update.log"),
            format!("longshot-game-update-{date}.txt")
        );
        assert_eq!(
            name("play.1.log"),
            format!("longshot-play-shortcut-previous-{date}.txt")
        );
        assert_eq!(
            copy_name(Path::new("play.log"), None),
            "longshot-play-shortcut.txt"
        );
        assert_eq!(
            name("new_log.2.txt"),
            format!("longshot-new-log-2-{date}.txt")
        );
        let saved = chrono::TimeZone::with_ymd_and_hms(&chrono::Local, 2026, 11, 28, 14, 5, 0);
        assert_eq!(
            bundle_name(saved.unwrap()),
            "longshot-logs-2026-11-28-1405.zip"
        );
    }
}
