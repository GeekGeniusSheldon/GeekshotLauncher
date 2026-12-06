use super::*;
use serde_json::json;

fn file(path: &Path, value: &[u8]) -> Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, value)?;
    Ok(())
}

#[test]
fn reclaims_only_owned_obsolete_outputs_and_keeps_sources_backups_and_unknown_neighbors()
-> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("home");
    let work = tmp.path().join("work");
    let stable = tmp.path().join("older-game");
    let inputs = tmp.path().join("source-dump");
    let current = root.join("versions/v3.2.0");
    let prior = root.join("versions/v3.1.0");
    let incomplete = root.join("versions/nightly-99-01234567");
    let tools = root.join("versions/nightly-100-fedcba98");
    let exe = if cfg!(windows) {
        "Longshot.exe"
    } else {
        "Longshot.x86_64"
    };
    home::patch_settings(&root, &json!({"work":work}))?;
    crate::players::initialize(&root)?;
    let key = "acbd18db4cc2f85cedef654fccc4a4d800000001";
    let obj = work.join("objcache").join(format!("{key}.o"));
    let private = work.join("objcache/mod-author.o");
    let shared = work.join("objcache/0123456789abcdef0123456789abcdef01234567.o");
    let missing = root.join("versions/v3.0.0/builds/default");
    let orphan = work.join("longshot-builder/work/old-note");
    let source = stable.join("cache/longshot_prepared.bin");
    let runtime = stable.join("bin/longshot");
    let stable_shader = stable.join("cache/longshot_programs.bin");
    let absent_tool = tools.join(exe);
    let old_program = incomplete.join("builds/default/bin/longshot");
    let obj_dup = work
        .join("obj-store/0123456789abcdef")
        .join(format!("{key}.o"));
    for path in [
        &obj,
        &private,
        &shared,
        &source,
        &runtime,
        &stable_shader,
        &absent_tool,
        &old_program,
        &incomplete.join(exe),
        &incomplete.join(".launcher-installing"),
        &current.join(exe),
        &prior.join(exe),
        &prior.join("builds/default/bin/longshot"),
        &current.join("builds/default/bin/longshot"),
        &stable.join("mods/mine.o"),
        &stable.join("user/slot.sav"),
        &stable.join("romfs/game.pack"),
        &stable.join("cache/readme.txt"),
        &incomplete.join("builds/default/my-backup.zip"),
        &inputs.join("original.nup"),
        &orphan.join("image/image.bin"),
        &orphan.join("image/other.bin"),
    ] {
        file(path, b"fixture")?;
    }
    file(&incomplete.join(".launcher-installing"), b"")?;
    file(
        &orphan.join("game_folder.txt"),
        missing.to_str().unwrap().as_bytes(),
    )?;
    file(&work.join("system_headers.txt"), key.as_bytes())?;
    fs::hard_link(&shared, stable.join("mods/resident.data"))?;
    fs::create_dir_all(obj_dup.parent().unwrap())?;
    fs::hard_link(&obj, &obj_dup)?;
    home::write_json(
        &current.join("version.json"),
        &json!({"format":1,"version":"v3.2.0","id":"mine","nup":inputs.join("original.nup")}),
    )?;
    home::write_json(
        &root.join("builds.json"),
        &json!({"format":1,"builds":[{"id":"old", "folder":stable,"nup":source}]}),
    )?;
    home::write_json(
        &tools.join("longshot_release.json"),
        &json!({"v":1,"version":"nightly-100-fedcba98"}),
    )?;
    let retired = root.join("versions/nightly-833-abcabcab");
    let retired_game = retired.join("builds/default/bin/longshot");
    file(&retired.join(exe), b"retired builder")?;
    file(&retired_game, b"retired executable")?;
    file(
        &retired.join(".longshot-retired"),
        b"Longshot Launcher retired installation, format 1\n",
    )?;
    let previous_work = work.join("longshot-builder/work/old-instance");
    let active_work = work.join("longshot-builder/work/still-installed");
    for (area, version) in [(&previous_work, &retired), (&active_work, &current)] {
        file(
            &area.join("game_folder.txt"),
            version.join("builds/default").to_str().unwrap().as_bytes(),
        )?;
        file(&area.join("build/obj/cpu-2.o"), b"unit")?;
        file(&area.join("build/obj/private.o"), b"private")?;
        file(
            &area.join("build/compile_state.json"),
            br#"{"seconds":{"cpu-2.o":14,"../../other.o":4}}"#,
        )?;
    }
    let prefetch = work.join("longshot-builder/downloads/v3.0.0");
    file(&prefetch.join(exe), b"builder")?;
    file(&prefetch.join("player-file"), b"private")?;
    home::write_json(
        &prefetch.join("longshot_release.json"),
        &json!({"v":1,"version":"v3.0.0","program":exe,"full":{"size":7}}),
    )?;
    let registry = fs::read(root.join("builds.json"))?;
    let plan = scan::plan(&root)?;
    assert!(plan.review().contains("file"));
    assert!(
        plan.files
            .contains_key(&previous_work.join("build/obj/cpu-2.o").canonicalize()?)
    );
    assert!(
        !plan
            .files
            .contains_key(&previous_work.join("build/obj/private.o").canonicalize()?)
    );
    assert!(
        !plan
            .files
            .contains_key(&active_work.join("build/obj/cpu-2.o").canonicalize()?)
    );
    assert!(plan.files.contains_key(&retired_game.canonicalize()?));
    for path in [
        &obj,
        &obj_dup,
        &stable_shader,
        &runtime,
        &absent_tool,
        &old_program,
        &orphan.join("image/image.bin"),
    ] {
        assert!(
            plan.files.contains_key(&path.canonicalize()?),
            "missing {}",
            path.display()
        );
    }
    for path in [
        &private,
        &shared,
        &source,
        &prior.join(exe),
        &current.join(exe),
        &orphan.join("image/other.bin"),
    ] {
        assert!(
            !plan.files.contains_key(&path.canonicalize()?),
            "unexpected {}",
            path.display()
        );
    }
    let mut counts = Vec::new();
    plan.execute_with_progress(&root, |removed, total| {
        assert_eq!(total, plan.files.len());
        counts.push(removed);
    })?;
    assert_eq!(counts, (0..=plan.files.len()).collect::<Vec<_>>());
    assert!(
        !runtime.exists()
            && !obj.exists()
            && !obj_dup.exists()
            && !absent_tool.exists()
            && !old_program.exists()
    );
    assert!(
        current.join(exe).exists()
            && prior.join(exe).exists()
            && source.exists()
            && private.exists()
            && shared.exists()
    );
    for p in [
        "mods/mine.o",
        "user/slot.sav",
        "romfs/game.pack",
        "cache/readme.txt",
    ] {
        assert_eq!(fs::read(stable.join(p))?, b"fixture");
    }
    assert!(!prefetch.join(exe).exists());
    assert_eq!(fs::read(prefetch.join("player-file"))?, b"private");
    assert!(incomplete.join("builds/default/my-backup.zip").exists());
    assert_eq!(fs::read(root.join("builds.json"))?, registry);
    Ok(())
}

#[test]
fn requires_new_confirmation_when_the_reviewed_files_change_and_skips_links() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("home");
    crate::players::initialize(&root)?;
    let tool = root.join("toolchains/v3.1.0");
    let exe = tool.join("Longshot.x86_64");
    file(&exe, b"old")?;
    home::write_json(
        &tool.join("toolchain.json"),
        &json!({"kind":"LongshotBuild","run":"Longshot.x86_64"}),
    )?;
    let plan = scan::plan(&root)?;
    assert_eq!(plan.size(), 3);
    file(&exe, b"changed after review")?;
    assert!(plan.execute(&root).is_err());
    assert_eq!(fs::read(&exe)?, b"changed after review");
    #[cfg(unix)]
    {
        fs::rename(&exe, tool.join("personal"))?;
        std::os::unix::fs::symlink("personal", &exe)?;
        assert!(scan::plan(&root)?.files.is_empty());
        assert_eq!(fs::read(tool.join("personal"))?, b"changed after review");
    }
    Ok(())
}

fn reviewed(path: &Path) -> Result<(PathBuf, File)> {
    let path = path.canonicalize()?;
    let meta = fs::symlink_metadata(&path)?;
    let identity = super::super::file_identity(&path, &meta).context("no identity")?;
    let file = File {
        category: "Extracted RomFS",
        group: path.parent().unwrap().to_owned(),
        lock: None,
        identity,
        len: meta.len(),
        modified: meta.modified()?,
    };
    Ok((path, file))
}

#[test]
fn removal_keeps_a_file_replaced_or_changed_after_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("romfs/Area/Sub");
    let (kept, replaced, gone) = (dir.join("a.bin"), dir.join("b.bin"), dir.join("c.bin"));
    for path in [&kept, &replaced, &gone] {
        file(path, b"generated")?;
    }
    let removed = dir.join("d.bin");
    file(&removed, b"generated")?;
    let mut files = BTreeMap::from([reviewed(&removed)?]);
    remove_files(&files, |_, _| {})?;
    assert!(!removed.exists() && kept.exists());

    files = BTreeMap::from([reviewed(&replaced)?]);
    fs::remove_file(&replaced)?;
    file(&replaced, b"player's")?;
    assert!(remove_files(&files, |_, _| {}).is_err());
    assert_eq!(fs::read(&replaced)?, b"player's");

    files = BTreeMap::from([reviewed(&kept)?]);
    fs::write(&kept, b"generated, then edited")?;
    assert!(remove_files(&files, |_, _| {}).is_err());
    assert_eq!(fs::read(&kept)?, b"generated, then edited");

    files = BTreeMap::from([reviewed(&gone)?]);
    fs::remove_file(&gone)?;
    let error = remove_files(&files, |_, _| {}).unwrap_err();
    assert!(format!("{error:#}").contains("Review the cleanup again"));
    Ok(())
}

#[test]
fn removal_refuses_a_folder_replaced_by_a_link_after_review() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let folder = tmp.path().join("game/romfs");
    let generated = folder.join("Sub/a.bin");
    file(&generated, b"generated")?;
    let files = BTreeMap::from([reviewed(&generated)?]);
    // The same file, now reached through a link: the review no longer describes this path.
    let moved = tmp.path().join("elsewhere");
    fs::rename(&folder, &moved)?;
    #[cfg(windows)]
    junction::create(&moved, &folder)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&moved, &folder)?;
    assert!(remove_files(&files, |_, _| {}).is_err());
    assert_eq!(fs::read(moved.join("Sub/a.bin"))?, b"generated");
    Ok(())
}

#[test]
fn removal_takes_a_read_only_generated_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let generated = tmp.path().join("romfs/Sub/a.bin");
    file(&generated, b"generated")?;
    let mut permissions = fs::metadata(&generated)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&generated, permissions)?;
    remove_files(&BTreeMap::from([reviewed(&generated)?]), |_, _| {})?;
    assert!(!generated.exists());
    Ok(())
}

#[cfg(windows)]
#[test]
fn legacy_removal_handles_read_only_and_restores_it_on_failure() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_READ_ATTRIBUTES};

    let tmp = tempfile::tempdir()?;
    let generated = tmp.path().join("a.bin");
    file(&generated, b"generated")?;
    let mut permissions = fs::metadata(&generated)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&generated, permissions)?;

    // Without DELETE access, disposition fails after clearing the attribute.
    let no_delete = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .open(&generated)?;
    assert!(remove_legacy(&no_delete).is_err());
    assert!(fs::metadata(&generated)?.permissions().readonly());
    drop(no_delete);

    // Exercise the same fallback used when extended disposition is unsupported.
    let handle = fs::OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .open(&generated)?;
    remove_legacy(&handle)?;
    drop(handle);
    assert!(!generated.exists());
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "requires LONGSHOT_LEGACY_DELETE_TEST_DIR on a filesystem without extended disposition"]
fn legacy_removal_on_filesystem_without_extended_disposition() -> Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX, FILE_READ_ATTRIBUTES,
        FileDispositionInfoEx, SetFileInformationByHandle,
    };

    let dir = tempfile::tempdir_in(
        std::env::var_os("LONGSHOT_LEGACY_DELETE_TEST_DIR")
            .context("set LONGSHOT_LEGACY_DELETE_TEST_DIR to a suitable filesystem")?,
    )?;
    let generated = dir.path().join("a.bin");
    file(&generated, b"generated")?;
    let mut permissions = fs::metadata(&generated)?.permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&generated, permissions)?;
    let (path, reviewed_file) = reviewed(&generated)?;
    let handle = fs::OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .open(&path)?;
    let posix = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    assert_eq!(
        unsafe {
            SetFileInformationByHandle(
                handle.as_raw_handle(),
                FileDispositionInfoEx,
                (&raw const posix).cast(),
                size_of_val(&posix) as u32,
            )
        },
        0,
        "filesystem supports extended disposition"
    );
    drop(handle);
    remove_reviewed(&path, &reviewed_file)?;
    assert!(!generated.exists());
    Ok(())
}

#[test]
fn removal_keeps_a_look_alike_or_a_link_put_in_the_reviewed_place() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("romfs/Sub");
    let generated = dir.join("a.bin");
    file(&generated, b"generated")?;
    let files = BTreeMap::from([reviewed(&generated)?]);
    // Another file with the same size and time: only its identity tells it apart.
    let time = fs::metadata(&generated)?.modified()?;
    fs::rename(&generated, dir.join("kept.bin"))?;
    file(&generated, b"lookalike")?;
    fs::File::options()
        .write(true)
        .open(&generated)?
        .set_modified(time)?;
    assert!(remove_files(&files, |_, _| {}).is_err());
    assert_eq!(fs::read(&generated)?, b"lookalike");

    // A link to the reviewed file, in its place.
    fs::remove_file(&generated)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("kept.bin"), &generated)?;
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file(dir.join("kept.bin"), &generated).is_err() {
        // (creating a symbolic link needs Developer Mode or an administrator)
        return Ok(());
    }
    let files = BTreeMap::from([reviewed(&dir.join("kept.bin"))?])
        .into_values()
        .map(|file| (generated.clone(), file))
        .collect();
    assert!(remove_files(&files, |_, _| {}).is_err());
    assert!(fs::symlink_metadata(&generated)?.file_type().is_symlink());
    assert_eq!(fs::read(dir.join("kept.bin"))?, b"generated");
    Ok(())
}

#[test]
fn removal_stops_when_a_folder_becomes_a_link_during_the_cleanup() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let folder = tmp.path().join("game/romfs");
    let (first, second) = (folder.join("Sub/a.bin"), folder.join("Sub/b.bin"));
    file(&first, b"generated")?;
    file(&second, b"generated")?;
    let files = BTreeMap::from([reviewed(&first)?, reviewed(&second)?]);
    let moved = tmp.path().join("elsewhere");
    // Once the first file is gone, the folder moves and a link takes its place.
    let result = remove_files(&files, |removed, _| {
        if removed == 1 {
            fs::rename(&folder, &moved).unwrap();
            #[cfg(windows)]
            junction::create(&moved, &folder).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&moved, &folder).unwrap();
        }
    });
    assert!(result.is_err());
    assert!(!moved.join("Sub/a.bin").exists());
    assert_eq!(fs::read(moved.join("Sub/b.bin"))?, b"generated");
    Ok(())
}

#[test]
fn the_stable_launchers_tools_and_work_are_previous_launcher_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("home");
    let old = tmp.path().join("old-cache");
    let work = old.join("work");
    // This launcher's cache, apart from stable's default work folder as on an installed PC.
    home::patch_settings(&root, &json!({"work": tmp.path().join("cache")}))?;
    crate::players::initialize(&root)?;
    home::write_json(
        &root.join("settings.json"),
        &json!({"relistedLostBuilds":false,"keptFolders":[],"keptFolderNames":[],"work":work}),
    )?;
    let tool = root.join("toolchains/v3.2.0");
    file(
        &tool.join("LongshotBuilder/LongshotBuilder.exe"),
        b"builder",
    )?;
    file(
        &tool.join("LongshotBuilder/tools/python/python.exe"),
        b"python",
    )?;
    file(&tool.join("notes.txt"), b"player's own")?;
    // As large as a real record: it lists every file the tools unpacked.
    let mut entries: Vec<_> = (0..4000)
        .map(|i| json!({"path": format!("LongshotBuilder/tools/gone/{i:04}.py"), "link": null}))
        .collect();
    entries.extend([
        json!({"path":"LongshotBuilder/LongshotBuilder.exe","link":null}),
        json!({"path":"LongshotBuilder/tools/python/python.exe","link":null}),
        json!({"path":"../escape","link":null}),
    ]);
    home::write_json(
        &tool.join("toolchain.json"),
        &json!({"format":1,"tag":"v3.2.0","kind":"Setup","run":"LongshotBuilder/LongshotBuilder.exe",
            "parts":[{"sha":"","size":0,"dest":".","url":"","entries":entries}]}),
    )?;
    assert!(fs::metadata(tool.join("toolchain.json"))?.len() > 64 * 1024);
    file(&tmp.path().join("escape"), b"outside")?;
    // A Linux builder: its whole unpacked AppImage, though its record lists only its tools.
    let linux = root.join("toolchains/v3.1.0");
    file(&linux.join("AppRun"), b"#!/bin/sh")?;
    file(&linux.join("usr/bin/python3"), b"python")?;
    file(&linux.join("profiles/kept.txt"), b"never a builder's")?;
    home::write_json(
        &linux.join("toolchain.json"),
        &json!({"format":1,"tag":"v3.1.0","kind":"Linux","run":"AppRun",
            "parts":[{"sha":"","size":0,"dest":".","url":""}]}),
    )?;
    file(&root.join("toolchains/.downloads/abc.zip.part"), b"half")?;
    file(&root.join("toolchains/v3.3.0.part/AppRun"), b"half")?;
    file(&work.join("lift-store/a.bin"), b"lift")?;
    file(&work.join("exefs/main"), b"generated")?;
    file(&work.join("exefs/save/slot.sav"), b"keep")?;
    // Beside a work folder the player chose: not stable's, kept.
    file(&old.join("ngx-sdk/lib.so"), b"someone else's")?;
    // Stable's own cache: its SDKs sit beside its default work folder.
    file(&home::previous_work(&root).join("objcache/x.o"), b"")?;
    file(&root.join("ngx-sdk/lib.so"), b"sdk")?;
    let plan = scan::plan_for(&root, &Scope::Previous)?;
    let has = |p: &Path| p.canonicalize().is_ok_and(|p| plan.files.contains_key(&p));
    assert!(has(&tool.join("LongshotBuilder/LongshotBuilder.exe")));
    assert!(has(&tool.join("LongshotBuilder/tools/python/python.exe")));
    assert!(has(&tool.join("toolchain.json")));
    assert!(!has(&tool.join("notes.txt")));
    assert!(!has(&tmp.path().join("escape")));
    assert!(has(&linux.join("AppRun")) && has(&linux.join("usr/bin/python3")));
    assert!(has(&linux.join("toolchain.json")));
    assert!(!has(&linux.join("profiles/kept.txt")));
    assert!(has(&root.join("toolchains/.downloads/abc.zip.part")));
    assert!(has(&root.join("toolchains/v3.3.0.part/AppRun")));
    assert!(has(&work.join("lift-store/a.bin")));
    assert!(has(&work.join("exefs/main")));
    assert!(!has(&work.join("exefs/save/slot.sav")));
    assert!(!has(&old.join("ngx-sdk/lib.so")));
    assert!(has(&root.join("ngx-sdk/lib.so")));
    Ok(())
}

#[test]
fn stable_parts_in_its_reused_build_files_folder_are_previous_launcher_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("home");
    // The stable launcher's custom build-files folder, which this launcher took as its cache.
    let shared = tmp.path().join("build-files");
    home::patch_settings(&root, &json!({"work": shared}))?;
    crate::players::initialize(&root)?;
    home::write_json(
        &root.join("settings.json"),
        &json!({"relistedLostBuilds":false,"keptFolders":[],"keptFolderNames":[],"work":shared}),
    )?;
    file(
        &shared.join("system_headers.txt"),
        b"0123456789abcdef0123456789abcdef01234567",
    )?;
    file(&shared.join("sa/a.bin"), b"stable")?;
    file(&shared.join("objcache/x.o"), b"stable")?;
    file(&shared.join("exefs/save/slot.sav"), b"keep")?;
    file(
        &shared.join("longshot-builder/store/live"),
        b"this launcher's",
    )?;
    file(
        &shared.join("longshot-builder/downloads/x/y"),
        b"this launcher's",
    )?;
    let plan = scan::plan_for(&root, &Scope::Previous)?;
    let has = |p: &Path| p.canonicalize().is_ok_and(|p| plan.files.contains_key(&p));
    assert!(has(&shared.join("sa/a.bin")));
    assert!(has(&shared.join("objcache/x.o")));
    assert!(!has(&shared.join("exefs/save/slot.sav")));
    assert!(!has(&shared.join("longshot-builder/store/live")));
    assert!(!has(&shared.join("longshot-builder/downloads/x/y")));
    // Without stable's compiler fingerprint, nothing there is taken as stable's.
    fs::remove_file(shared.join("system_headers.txt"))?;
    let plan = scan::plan_for(&root, &Scope::Previous)?;
    let shared = shared.canonicalize()?;
    assert!(!plan.files.keys().any(|p| p.starts_with(&shared)));
    Ok(())
}

#[test]
fn stable_sdks_beside_its_default_work_reused_as_the_cache_are_cleaned_and_folders_go() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("home");
    // An old portable layout: this launcher's cache is stable's own default work folder.
    let shared = home::previous_work(&root);
    home::patch_settings(&root, &json!({"work": shared}))?;
    crate::players::initialize(&root)?;
    home::write_json(
        &root.join("settings.json"),
        &json!({"relistedLostBuilds":false,"keptFolders":[],"keptFolderNames":[]}),
    )?;
    file(
        &shared.join("system_headers.txt"),
        b"0123456789abcdef0123456789abcdef01234567",
    )?;
    file(&shared.join("sa/deep/a.bin"), b"stable")?;
    let sdk = shared.parent().unwrap().join("ngx-sdk");
    file(&sdk.join("lib/x.so"), b"sdk")?;
    file(
        &shared.join("longshot-builder/store/live"),
        b"this launcher's",
    )?;
    let plan = scan::plan_for(&root, &Scope::Previous)?;
    let has = |p: &Path| p.canonicalize().is_ok_and(|p| plan.files.contains_key(&p));
    assert!(has(&sdk.join("lib/x.so")) && has(&shared.join("sa/deep/a.bin")));
    assert!(!has(&shared.join("longshot-builder/store/live")));
    plan.execute(&root)?;
    // The folders the cleanup emptied go too; this launcher's stay.
    assert!(!sdk.exists() && !shared.join("sa").exists());
    assert!(shared.join("longshot-builder/store/live").is_file());
    Ok(())
}
