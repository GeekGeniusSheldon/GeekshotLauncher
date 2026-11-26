#[cfg(unix)]
use super::{
    Screen,
    builder::{args, name, run},
};
use super::{Section, builder::word, view::description};
use serde_json::json;
#[cfg(unix)]
use std::fs;

#[test]
fn installed_problem_and_dependencies_come_from_the_builder() {
    let row = json!({"id":"quick", "on":true, "state":"held","why":"Needs Text Core.",
            "manifest":{"author":"Example","dependencies":[{"kind":"required","id":"text-core","range":"2.0"}],"permissions":{"required":["settings.read"]}}});
    let text = description(&row, Section::Installed);
    for part in [
        "Needs Text Core.",
        "By Example",
        "required · text-core 2.0",
        "required permissions · settings.read",
    ] {
        assert!(text.contains(part));
    }
    assert!(word("--yes").is_err());
}

#[cfg(unix)]
fn fixture() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let version = home.join("versions/v3.2.0");
    fs::create_dir_all(version.join("builds/default")).unwrap();
    fs::create_dir_all(home.join("profiles/default")).unwrap();
    fs::create_dir_all(home.join("profiles/p-aabbccdd")).unwrap();
    let exe = version.join("Longshot.x86_64");
    fs::write(&exe,r#"#!/bin/sh
test "$1" = mod && test "$2" = --profile && test "$4" = --cache && test "$6" = --output && test "$7" = json || exit 2
profile=$3
shift 7
case "$1" in
 installed) if test -f "$profile/without-mod-tools"; then
     echo '{"v":1,"type":"error","code":"mod_tooling_missing","text":"mod tooling not built in to this builder"}'; exit 125
   fi
   if test -f "$profile/installed.json"; then cat "$profile/installed.json"; exit 0; fi
 echo '{"ok":true,"result":{"mods":[{"id":"demo","name":"Example","version":"1.0","on":true,"update":{"version":"2.0"},"source":"https://example.test/repo","sha256":"fixture-digest","code_hash":"distinct-code-hash","trust":{"asks":true,"unsafe":{"required":["unsafe.native"]}},"warning":"Review this code."}]}}' ;;
 details) echo '{"ok":true,"result":{"versions":[{"version":"2.0","sha256":"123","permissions":["settings.read"]}]}}' ;;
 gc) echo '{"ok":true,"result":{"removed":["example"],"freed":128,"dry_run":true}}' ;;
 noisy) head -c 200000 /dev/zero >&2; echo '{"ok":true,"result":"complete"}' ;;
 oversized) head -c 18000000 /dev/zero ;;
 add)
   if test -f "$profile/plan.json" && test "$3" = --plan; then
     cat "$profile/plan.json"
   elif test -d "$2/romfs"; then
     echo '{"v":1,"type":"error","code":"mod_tooling_missing","text":"mod tooling not built in to this builder"}'
     exit 125
   elif test "$3" = --plan; then
     echo 'Starting the mod tools'
     echo '{"ok":true,"result":{"id":"demo","version":"1.0","replaces":true,"code":true,"permissions":["settings.read"]}}'
   elif test "$3" = --replace; then
     printf '%s' "$2" > "$profile/added"
     echo '{"ok":true,"result":{"id":"demo"},"notes":["Added demo"]}'
   else exit 2; fi ;;
 allow) printf '%s\n' "$@" > "$profile/granted"; echo '{"ok":true,"result":{"accepted":true}}' ;;
 *) echo '{"ok":false,"error":{"text":"Unknown command"}}'; exit 1 ;;
esac
"#.replace("fixture-digest", &"ab".repeat(32))).unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    tmp
}

#[cfg(unix)]
#[test]
fn manual_add_requires_review_and_cannot_cross_profiles() {
    let tmp = fixture();
    let home = tmp.path();
    let file = home.join("manual mod.lsmod");
    fs::write(&file, []).unwrap();
    let mut screen = Screen::default();
    screen.act(home, "installed", "", None).unwrap();
    assert_eq!(name(&screen.rows[0]), "Example");
    screen.act(home, "add", "", Some(file.clone())).unwrap();
    let review = &screen.review.as_ref().unwrap().text;
    assert!(review.contains("replaces") && review.contains("settings.read"));
    assert!(!home.join("profiles/default/added").exists());
    crate::home::patch_settings(home, &json!({"currentProfile":"p-aabbccdd"})).unwrap();
    assert!(screen.act(home, "confirm", "", None).is_err());
    assert!(!home.join("profiles/p-aabbccdd/added").exists());
    screen.act(home, "add", "", Some(file.clone())).unwrap();
    // Exercise the same reviewed argv without depending on the workstation's running-game state.
    let (result, _) = run(
        home,
        &screen.review.as_ref().unwrap().args,
        screen.identity.as_ref(),
    )
    .unwrap();
    assert_eq!(result["id"], "demo");
    assert_eq!(
        fs::read_to_string(home.join("profiles/p-aabbccdd/added")).unwrap(),
        file.to_str().unwrap()
    );
}

#[cfg(unix)]
#[test]
fn update_pins_the_reviewed_release_and_code_grants_pin_the_reviewed_hash() {
    let tmp = fixture();
    let home = tmp.path();
    let mut screen = Screen::default();
    screen.act(home, "installed", "", None).unwrap();
    screen.act(home, "update", "", None).unwrap();
    let update = screen.review.as_ref().unwrap();
    assert!(update.text.contains("settings.read"));
    assert_eq!(
        update.args,
        args(&[
            "update",
            "demo",
            "--source",
            "https://example.test/repo",
            "--version",
            "2.0",
            "--sha256",
            "123"
        ])
    );
    screen.act(home, "cancel", "", None).unwrap();
    screen.act(home, "allow", "", None).unwrap();
    let grant = screen.review.as_ref().unwrap();
    assert!(grant.text.contains("Review this code.") && grant.text.contains("unsafe.native"));
    assert_eq!(
        grant.args,
        args(&[
            "allow",
            "demo",
            "--yes",
            "--sha256",
            &"ab".repeat(32),
            "--permissions",
            "unsafe.native"
        ])
    );
}

#[cfg(unix)]
#[test]
fn read_errors_and_large_responses_without_blocking_the_builder() {
    let tmp = fixture();
    let home = tmp.path();
    assert_eq!(run(home, &args(&["noisy"]), None).unwrap().0, "complete");
    assert!(
        run(home, &args(&["oversized"]), None)
            .unwrap_err()
            .to_string()
            .contains("16 MiB")
    );
    assert_eq!(super::store_gc(home, true).unwrap()["freed"], 128);
}

#[cfg(unix)]
#[test]
fn builder_without_mod_tools_imports_a_reviewed_folder() -> anyhow::Result<()> {
    let tmp = fixture();
    let home = tmp.path();
    let profile = home.join("profiles/default");
    fs::write(profile.join("profile.json"), r#"{"v":1,"mods":[]}"#)?;
    fs::write(profile.join("without-mod-tools"), [])?;
    let folder = home.join("loose-mod");
    fs::create_dir_all(folder.join("romfs"))?;
    fs::write(folder.join("romfs/example"), b"example")?;
    let installed = profile.join("mods/local~loose-mod");
    let mut screen = Screen::default();
    screen.act(home, "add", "", Some(folder.clone()))?;
    assert!(screen.basic && screen.local_import.is_some());
    screen.act(home, "cancel", "", None)?;
    assert!(screen.local_import.is_none() && !installed.exists());
    screen.act(home, "add", "", Some(folder.clone()))?;
    screen.act(home, "confirm", "", None)?;
    assert_eq!(fs::read(installed.join("romfs/example"))?, b"example");
    assert!(installed.join("mod.json").is_file());
    assert!(folder.join("romfs/example").is_file());
    Ok(())
}

#[cfg(unix)]
#[test]
fn preflight_uses_the_builders_enabled_state_and_pins_the_reviewed_content() {
    use super::trust::pending;
    let tmp = fixture();
    let home = tmp.path();
    let exe = home.join("versions/v3.2.0/Longshot.x86_64");
    let profile = home.join("profiles/default");
    let hash = "dc".repeat(32);
    let code = json!({"id":"me/code","name":"Demo code","on":true,"live":false,
        "code_hash":"different", "path":"mods/code","in_profile":true,
        "trust":{"asks":true,"unsafe":{"required":["memory.read"]}},"warning":"Can read game memory."});
    let mut off = code.clone();
    off["on"] = json!(false);
    let mut trusted = code.clone();
    trusted["trust"]["asks"] = json!(false);
    let mut loose = code.clone();
    loose["in_profile"] = json!(false);
    loose["path"] = serde_json::Value::Null;
    fs::write(
        profile.join("installed.json"),
        json!({"ok":true,"result":{"mods":[off, trusted, loose, code]}}).to_string(),
    )
    .unwrap();
    let plan = |hash: &str| {
        fs::write(
            profile.join("plan.json"),
            json!({"ok":true,"result":{"id":"me/code","same_content":true,"sha256":hash}})
                .to_string(),
        )
        .unwrap()
    };
    plan(&hash);
    let grants = pending(home, &exe, &profile).unwrap();
    assert_eq!(grants.len(), 1);
    let grant = &grants[0];
    assert!(grant.description().contains("memory.read"));
    assert_eq!(grant.name(), "Demo code");
    assert!(
        grant
            .approve(home, &exe, &home.join("profiles/p-aabbccdd"))
            .is_err()
    );
    plan(&"ab".repeat(32));
    assert!(grant.approve(home, &exe, &profile).is_err());
    assert!(!profile.join("granted").exists());
    plan(&hash);
    grant.approve(home, &exe, &profile).unwrap();
    assert_eq!(
        fs::read_to_string(profile.join("granted")).unwrap(),
        format!("allow\nme/code\n--yes\n--sha256\n{hash}\n--permissions\nmemory.read\n")
    );
}

#[cfg(unix)]
#[test]
fn preflight_recognizes_old_builders_and_propagates_query_errors() {
    let tmp = fixture();
    let home = tmp.path();
    let exe = home.join("versions/v3.2.0/Longshot.x86_64");
    let profile = home.join("profiles/default");
    fs::write(
        profile.join("installed.json"),
        r#"{"ok":false,"error":{"text":"Profile unavailable"}}"#,
    )
    .unwrap();
    assert!(
        super::trust::pending(home, &exe, &profile)
            .unwrap_err()
            .to_string()
            .contains("Profile unavailable")
    );
    fs::write(profile.join("without-mod-tools"), []).unwrap();
    assert!(
        super::trust::pending(home, &exe, &profile)
            .unwrap()
            .is_empty()
    );
}
