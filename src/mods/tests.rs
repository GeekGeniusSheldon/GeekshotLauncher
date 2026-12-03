#[cfg(unix)]
use super::builder::{name, run};
use super::{
    Screen, Section,
    builder::{Refused, args, word},
    settings::json as setting_json,
    view::preview_args,
    words::{Permissions, Words},
};
use serde_json::json;
#[cfg(unix)]
use std::fs;

fn screen(rows: serde_json::Value, resolution: serde_json::Value) -> Screen {
    Screen {
        section: Section::Installed,
        rows: rows.as_array().unwrap().clone(),
        resolution,
        ..Default::default()
    }
}

#[test]
fn installed_lines_come_from_the_builder_documents() {
    let s = screen(
        json!([{"id":"quick", "on":true, "state":"held","why":"Needs Text Core.",
            "code_hash":"abc","trust":{"asks":true,"unsafe":{"missing":["hooks.unsafe"]}},
            "warning":"This mod changes the game's code.",
            "manifest":{"author":"Example","runtime":"ts","reads":["text-core:size"],
                "dependencies":[{"kind":"required","id":"text-core","range":">= 2.0"}],
                "permissions":{"required":["settings.read","net:wss://tiles.example.org"]}}}]),
        json!({"order":[],"off":[{"id":"quick","reason":"dependency-disabled","text":"Text Core is off."}],
               "needs":{"quick":[{"dep":{"kind":"required","id":"text-core","range":">= 2.0"},"state":"off","have":"2.1"}]}}),
    );
    let text = s.installed_detail(&s.rows[0]);
    for part in [
        "A script the game runs",
        "It needs what you have not granted: hooks.unsafe.",
        "Off until you accept its warning",
        "Reads, never changes, these settings of other mods: text-core › size.",
        "Asks for: talk to wss://tiles.example.org, see the settings of other mods it names.",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    // (asks: it is not on at the next start, so the resolver's line is not its own)
    assert!(!text.contains("It will not load"));
    assert!(word("--yes").is_err());
}

#[test]
fn a_mod_says_what_it_does_and_links_to_its_source_above_its_licence() {
    use super::view::{about, link_ok, source_code};
    let row = json!({"id":"a/hud","summary":"Hearts.","description":"Draws Link's hearts.",
        "source_code":"https://git.example/a/hud/","licence":"MIT","source":"https://example.test/repo"});
    let mut s = Screen {
        section: Section::Discover,
        rows: vec![row.clone()],
        ..Default::default()
    };
    let parts = s.discover_parts(&row);
    let labels: Vec<&str> = parts.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["ABOUT", "FROM", "SOURCE CODE", "LICENCE"]);
    assert_eq!(parts[0].lines, ["Draws Link's hearts."]);
    assert_eq!(parts[2].style, "link");
    assert_eq!(
        parts[2].lines,
        ["https://git.example/a/hud/", "git.example/a/hud"]
    );
    assert_eq!(
        super::view::shown_link(
            "https://git.magicbean.dev/HumanBean/LongshotMods/src/branch/main/mods/map-journal"
        ),
        "git.magicbean.dev/…/mods/map-journal"
    );
    // (no description: the summary; neither: no section)
    assert_eq!(
        about(&[&json!({"summary":"Hearts."})]).as_deref(),
        Some("Hearts.")
    );
    assert_eq!(about(&[&json!({})]), None);
    // (an installed mod: its manifest's)
    s.section = Section::Installed;
    let installed = json!({"id":"a/hud","on":true,"trust":{"asks":false},
        "manifest":{"description":"From the manifest.","sourceCode":"https://git.example/a/hud","licence":"GPL-3.0-or-later"}});
    let parts = s.installed_parts(&installed);
    let labels: Vec<&str> = parts.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["ABOUT", "", "SOURCE CODE", "LICENCE"]);
    assert_eq!(parts[0].lines, ["From the manifest."]);
    assert_eq!(parts[3].lines, ["GPL-3.0-or-later"]);
    // (only an https:// address is a link)
    for bad in [
        "http://git.example/a",
        "https://",
        "https:///x",
        "https://a b",
        "file:///etc/passwd",
        "javascript:x",
    ] {
        assert!(!link_ok(bad), "{bad}");
        assert!(s.source_link(Some(bad)).is_none(), "{bad}");
    }
    assert!(link_ok("https://git.example/a/hud"));
    assert_eq!(source_code(&json!({"source_code":""})), None);
}

#[test]
fn a_mod_that_will_not_load_offers_what_the_resolver_previews() {
    let mut s = screen(
        json!([{"id":"quick","on":true,"state":"not-loaded","trust":{"asks":false}},
               {"id":"text-core","on":false,"state":"off","trust":{"asks":false}}]),
        json!({"order":[],"off":[{"id":"quick","reason":"dependency-disabled","text":"Text Core is off."}],
               "needs":{"quick":[{"dep":{"kind":"required","id":"text-core","range":"*"},"state":"off"}]}}),
    );
    s.switch_on = vec![("quick".into(), vec!["text-core".into()])];
    s.select(0);
    assert!(matches!(&s.dependency, Some(super::Dependency::Enable(ids)) if ids == &["text-core"]));
    assert!(
        s.installed_detail(&s.rows[0])
            .contains("It will not load: Text Core is off.")
    );
    assert!(s.page_notes().contains("1 mod that is on will not load"));
    assert_eq!(
        preview_args(&["text-core".into(), "lib".into()]).unwrap(),
        args(&["resolve", "--on", "text-core", "--on", "lib"])
    );
}

#[test]
fn repository_chips_say_the_shared_owner_once_and_keep_reading_order() {
    let ids: Vec<String> = [
        "longshotmods/rupee-alarm",
        "longshotmods/map-journal",
        "longshotmods/sound-cues",
    ]
    .map(String::from)
    .to_vec();
    let (prefix, lines) = super::view::chip_lines(&ids);
    assert_eq!(prefix, "longshotmods");
    assert_eq!(lines.concat(), ["rupee-alarm", "map-journal", "sound-cues"]);
    let (prefix, _) = super::view::chip_lines(&["a/x".into(), "b/y".into()]);
    assert!(prefix.is_empty());
}

#[test]
fn refusals_and_the_not_set_up_profile_are_said_in_the_page_s_words() {
    let s = Screen::default();
    let said = s.say(
        &Refused {
            code: "no_game".into(),
            text: "the profile names no game files".into(),
        }
        .into(),
    );
    assert!(said.starts_with("This profile has no game files yet"));
    let own = s.say(
        &Refused {
            code: "bad_args".into(),
            text: "not one of its values".into(),
        }
        .into(),
    );
    assert_eq!(own, "not one of its values");
}

#[test]
fn settings_are_sent_as_the_builder_takes_them() {
    let choice = json!({"id":"mode","type":"choice","options":["Off","Fast"],"value":1});
    assert_eq!(setting_json(&choice, "1", ""), "1");
    assert_eq!(setting_json(&json!({"type":"toggle"}), "true", ""), "true");
    assert_eq!(setting_json(&json!({"type":"number"}), "3", ""), "3");
    assert_eq!(setting_json(&json!({"type":"slider"}), "0,5", ""), "0.5");
    assert_eq!(
        setting_json(&json!({"type":"text"}), "a \"b\"", ""),
        "\"a \\\"b\\\"\""
    );
    assert_eq!(
        setting_json(&json!({"type":"keybind"}), "F1", ""),
        "{\"key\":\"F1\",\"pad\":null}"
    );
}

#[test]
fn permissions_are_the_launcher_s_words_else_the_builder_s() {
    let table = Permissions::parse(&json!({"format":1,"permissions":[
        {"name":"new.thing","risk":"low","told":"Can do a new thing"},
        {"name":"relay:<origin>","risk":"medium","told":"Can relay through <origin>","pattern":true}]}));
    let w = Words::default();
    assert_eq!(w.permission("new.thing", &table), "do a new thing");
    assert_eq!(
        w.permission("relay:wss://x.example", &table),
        "relay through wss://x.example"
    );
    assert_eq!(w.permission("unknown.one", &table), "unknown.one");
    assert_eq!(
        w.permission("storage", &table),
        "keep its own data on this PC"
    );
}

#[test]
fn remove_says_what_it_does_first() {
    let mut s = screen(
        json!([{"id":"lib","on":true,"in_profile":true,"kind":"source"},
               {"id":"quick","manifest":{"dependencies":[{"kind":"required","id":"lib","range":"*"}]}},
               {"id":"extra","manifest":{"dependencies":[{"kind":"optional","id":"lib","range":"*"}]}},
               {"id":"local/stray","in_profile":false,"path":"mods/stray"},
               {"id":"system/discord","system":true}]),
        json!({}),
    );
    s.act_remove(0).unwrap();
    let review = s.review.as_ref().unwrap();
    assert_eq!(review.args, args(&["remove", "lib"]));
    for part in [
        "It is on in these profiles, which lose it: this list.",
        "These mods need it and will not load without it: quick.",
        "These mods use it when it is there and run without it: extra.",
    ] {
        assert!(review.text.contains(part), "{part}");
    }
    s.act_remove(3).unwrap();
    assert_eq!(
        s.review.as_ref().unwrap().args,
        args(&["remove", "mods/stray"])
    );
    assert!(s.act_remove(4).is_err());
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
if test "$1" = info; then
  echo '{"v":1,"type":"info","protocol":2,"capabilities":{}}'; exit 0
fi
test "$1" = mod && test "$2" = --profile && test "$4" = --output && test "$5" = json || exit 2
profile=$3
shift 5
case "$1" in
 installed) if test -f "$profile/without-mod-tools"; then
     echo '{"v":1,"type":"error","code":"mod_tooling_missing","text":"mod tooling not built in to this builder"}'; exit 125
   fi
   if test -f "$profile/installed.json"; then cat "$profile/installed.json"; exit 0; fi
   echo '{"ok":true,"result":{"format":1,"game":null,"list":{"state":"profile","old_lists":["mods.json"]},"skipped":[{"path":"mods/_old"}],"mods":[{"id":"demo","name":"Example","version":"1.0","on":true,"update":{"version":"2.0"},"source":"https://example.test/repo","sha256":"fixture-digest","code_hash":"abc","trust":{"asks":true,"unsafe":{"required":["unsafe.native"]}},"warning":"Review this code.","manifest":{"settings":[{"id":"mode"}]}}]}}' ;;
 resolve) echo '{"ok":true,"result":{"format":1,"game":null,"switched":[],"order":[],"off":[],"needs":{}}}' ;;
 permissions) echo '{"ok":true,"result":{"format":1,"permissions":[{"name":"settings.read","risk":"low","told":"Can see the settings of other mods it names"}]}}' ;;
 settings)
   if test "$3" = --set; then printf '%s' "$4" > "$profile/set"; fi
   echo '{"ok":true,"result":{"format":1,"id":"demo","settings":[{"id":"mode","type":"choice","label":"Mode","options":["Off","Fast"],"value":1,"text":"Fast","is_default":false,"editable":true,"store":"global","scope":"global"}],"changed":[]}}' ;;
 build-state) echo '{"ok":false,"command":"build-state","error":{"code":"no_game","text":"no game"},"result":null,"notes":[]}'; exit 1 ;;
 details) echo '{"ok":true,"result":{"versions":[{"version":"2.0","sha256":"123","permissions":["settings.read"]}]}}' ;;
 gc) echo '{"ok":true,"result":{"removed":["example"],"freed":128,"dry_run":true}}' ;;
 enable|disable) test "$2" = demo || exit 2
   printf '%s' "$1" > "$profile/switch"; echo '{"ok":true,"result":[]}' ;;
 noisy) head -c 200000 /dev/zero >&2; echo '{"ok":true,"result":"complete"}' ;;
 oversized) head -c 18000000 /dev/zero ;;
 update)
   case " $* " in
     *" --plan "*)
       if test -f "$profile/update-plan.json"; then cat "$profile/update-plan.json"; else
         echo '{"ok":true,"result":{"plan":[{"id":"dependency","version":"1.2"}],"missing":[]}}'
       fi ;;
     *) touch "$profile/updated"; echo '{"ok":true,"result":[]}' ;;
   esac ;;
 install)
   case " $* " in
     *" --plan "*) echo '{"ok":true,"result":{"plan":[{"id":"dependency","version":"1.2","needed_by":"a/new"},{"id":"a/new","version":"2.0"}],"missing":[]}}' ;;
     *) touch "$profile/installed-mod"; echo '{"ok":true,"result":{"id":"a/new"}}' ;;
   esac ;;
 import) touch "$profile/imported"; echo '{"ok":true,"result":[]}' ;;
 add)
   if test -f "$profile/reject-add"; then
     echo '{"ok":false,"error":{"code":"invalid_mod","text":"The builder rejected this mod."}}'; exit 1
   elif test -f "$profile/plan.json" && test "$3" = --plan; then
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
 source)
   case "$2" in
     list) if test -f "$profile/two-sources"; then
         echo '{"ok":true,"result":[{"url":"https://example.test/repo","name":"Example repo"},{"url":"https://example.test/b","name":"B repo"}]}'
       else echo '{"ok":true,"result":[{"url":"https://example.test/repo","name":"Example repo"}]}'; fi ;;
     order) printf '%s\n' "$@" > "$profile/order"; echo '{"ok":true,"result":[]}' ;;
     add) echo '{"ok":true,"result":{"name":"New repo","key":"KEY123","mods":["a/one"]}}' ;;
     *) exit 2 ;;
   esac ;;
 search)
   printf '%s\n' "$@" > "$profile/search-args"
   page=0; prev=
   for a in "$@"; do if test "$prev" = --page; then page=$a; fi; prev=$a; done
   if test "$page" = 0; then
     echo '{"ok":true,"result":{"total":3,"page":0,"mods":[{"id":"a/one","name":"One"},{"id":"a/two","name":"Two"}]}}'
   else
     echo '{"ok":true,"result":{"total":3,"page":1,"mods":[{"id":"a/three","name":"Three"}]}}'
   fi ;;
 *) echo '{"ok":false,"error":{"text":"Unknown command"}}'; exit 1 ;;
esac
"#.replace("fixture-digest", &"ab".repeat(32))).unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    crate::game::describe_fake_version(&version, "v3.2.0").unwrap();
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
    assert!(screen.page_notes().contains("mods.json") && screen.page_notes().contains("_old"));
    screen.act(home, "add", "", Some(file.clone())).unwrap();
    let review = screen.review.as_ref().unwrap();
    assert_eq!(review.title, "Replace demo?");
    assert!(
        review
            .text
            .contains("see the settings of other mods it names")
    );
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
        None,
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
fn an_install_reaches_the_profile_only_through_confirm() {
    let tmp = fixture();
    let home = tmp.path();
    let mut screen = Screen::default();
    screen.act(home, "installed", "", None).unwrap();
    screen.section = Section::Discover;
    screen.rows = vec![json!({"id":"a/new","name":"New","latest":{"version":"2.0"}})];
    screen.selection = 0;
    screen.act(home, "install", "", None).unwrap();
    let review = screen.review.as_ref().unwrap();
    assert_eq!(review.title, "Install New?");
    assert!(
        review
            .text
            .contains("see the settings of other mods it names")
    );
    assert!(review.text.contains("dependency  v1.2"));
    assert!(review.preview.is_some());
    assert_eq!(
        review.args,
        args(&["install", "a/new", "--version", "2.0", "--sha256", "123"])
    );
    let installed = home.join("profiles/default/installed-mod");
    assert!(!installed.exists());
    screen.act(home, "cancel", "", None).unwrap();
    assert!(screen.review.is_none() && !installed.exists());
}

#[cfg(unix)]
#[test]
fn a_new_mod_from_a_file_is_reviewed_before_it_is_added() {
    let tmp = fixture();
    let home = tmp.path();
    let file = home.join("new.lsmod");
    fs::write(&file, []).unwrap();
    fs::write(
        home.join("profiles/default/plan.json"),
        r#"{"ok":true,"result":{"id":"a/new","version":"1.0","replaces":false,"permissions":["settings.read"]}}"#,
    )
    .unwrap();
    let mut screen = Screen::default();
    screen.act(home, "add", "", Some(file)).unwrap();
    let review = screen.review.as_ref().unwrap();
    assert_eq!(review.title, "Add a/new?");
    assert!(
        review
            .text
            .contains("see the settings of other mods it names")
    );
    assert!(!review.args.contains(&"--replace".into()));
    assert!(!home.join("profiles/default/added").exists());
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
    assert!(
        update
            .text
            .contains("see the settings of other mods it names")
    );
    assert!(update.text.contains("dependency  v1.2"));
    assert!(update.preview.is_some());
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
    // (switching on a mod whose code waits shows the game's warning first)
    screen.act(home, "toggle", "", None).unwrap();
    let grant = screen.review.as_ref().unwrap();
    assert!(grant.text.contains("Review this code.") && grant.text.contains("unsafe.native"));
    assert_eq!(grant.go, "Accept");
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
fn settings_are_read_and_a_choice_is_set_by_its_index() {
    let tmp = fixture();
    let home = tmp.path();
    let mut screen = Screen::default();
    screen.act(home, "installed", "", None).unwrap();
    screen.act(home, "settings", "", None).unwrap();
    assert!(screen.showing_settings);
    let rows = screen.setting_rows();
    assert_eq!(rows[0].value, "1");
    assert_eq!(rows[0].shown, "Fast");
    // (the reviewed argv: ensure_idle may refuse on a workstation with a running game)
    let (result, _) = run(
        home,
        &args(&["settings", "demo", "--set", "mode=1"]),
        screen.identity.as_ref(),
        None,
    )
    .unwrap();
    assert_eq!(result["settings"][0]["value"], 1);
    assert_eq!(
        fs::read_to_string(home.join("profiles/default/set")).unwrap(),
        "mode=1"
    );
    let error = run(home, &args(&["build-state"]), None, None).unwrap_err();
    assert!(
        screen
            .say(&error)
            .starts_with("This profile has no game files yet")
    );
}

#[cfg(unix)]
#[test]
fn read_errors_and_large_responses_without_blocking_the_builder() {
    let tmp = fixture();
    let home = tmp.path();
    assert_eq!(
        run(home, &args(&["noisy"]), None, None).unwrap().0,
        "complete"
    );
    assert!(
        run(home, &args(&["oversized"]), None, None)
            .unwrap_err()
            .to_string()
            .contains("16 MiB")
    );
    assert_eq!(super::store_gc(home, true).unwrap()["freed"], 128);
}

#[cfg(unix)]
#[test]
fn builder_without_mod_tools_adds_romfs_once_confirmed() -> anyhow::Result<()> {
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
    assert!(screen.basic && screen.review.is_some() && !installed.exists());
    screen.act(home, "cancel", "", None)?;
    assert!(screen.review.is_none() && !installed.exists());
    screen.act(home, "add", "", Some(folder.clone()))?;
    screen.act(home, "confirm", "", None)?;
    assert!(screen.pending_permissions.is_empty());
    assert!(screen.review.is_none());
    assert_eq!(fs::read(installed.join("romfs/example"))?, b"example");
    assert!(installed.join("mod.json").is_file());
    assert!(folder.join("romfs/example").is_file());
    Ok(())
}

#[cfg(unix)]
#[test]
fn installed_switches_can_change_while_the_game_is_running() -> anyhow::Result<()> {
    const CHILD: &str = "LONGSHOT_TEST_MOD_SWITCH_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "mods::tests::installed_switches_can_change_while_the_game_is_running",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("LONGSHOT_TEST_PLAYER_PROCESSES", "Longshot")
            .status()?;
        assert!(status.success());
        return Ok(());
    }

    let tmp = fixture();
    let home = tmp.path();
    let profile = home.join("profiles/default");
    let mut screen = Screen::default();
    let busy = crate::players::ensure_idle().unwrap_err().to_string();
    // (a mod whose code waits for its warning counts as off here: start from one already accepted)
    fs::write(
        profile.join("installed.json"),
        r#"{"ok":true,"result":{"mods":[{"id":"demo","on":true}]}}"#,
    )?;
    screen.act(home, "installed", "", None)?;
    assert!(!screen.basic);
    screen.act(home, "toggle", "", None)?;
    assert_eq!(fs::read_to_string(profile.join("switch"))?, "disable");
    // (the list changes while the game runs; a mod's own folder does not)
    let allowed = |screen: &Screen, words: &[&str]| screen.while_playing(&args(words));
    for words in [
        &["order", "demo", "--up"][..],
        &["install", "a/new"],
        &["update", "a/one"],
        &["add", "/mods/new.lsmod"],
        &["import", "/mods/new.zip", "--name=New"],
    ] {
        assert!(allowed(&screen, words), "{words:?}");
    }
    for words in [
        &["add", "/mods/new.lsmod", "--replace"][..],
        &["remove", "demo"],
        &["remove", "mods/stray"],
        &["import", "mods/stray"],
        &["settings", "demo", "--set", "a=1"],
    ] {
        assert!(!allowed(&screen, words), "{words:?}");
    }
    screen.rows[0]["source"] = "https://example.com/mods".into();
    assert!(allowed(&screen, &["remove", "demo"]));
    screen.basic = true;
    assert!(!allowed(&screen, &["order", "demo", "--up"]));
    screen.basic = false;
    if let Err(error) = screen.act(home, "up", "", None) {
        assert_ne!(error.to_string(), busy);
    }
    fs::write(
        profile.join("installed.json"),
        r#"{"ok":true,"result":{"mods":[{"id":"demo","on":false}]}}"#,
    )?;
    screen.act(home, "installed", "", None)?;
    screen.act(home, "toggle", "", None)?;
    assert_eq!(fs::read_to_string(profile.join("switch"))?, "enable");

    fs::write(profile.join("without-mod-tools"), [])?;
    fs::write(profile.join("profile.json"), r#"{"v":1,"mods":[]}"#)?;
    let folder = home.join("fixture-mod");
    fs::create_dir_all(folder.join("romfs"))?;
    super::local::review(&profile, &folder, None)?.apply(&profile)?;
    screen.act(home, "installed", "", None)?;
    assert!(screen.basic);
    assert_eq!(screen.rows[0]["on"], true);
    screen.act(home, "toggle", "", None)?;
    assert_eq!(screen.rows[0]["on"], false);
    screen.act(home, "toggle", "", None)?;
    assert_eq!(screen.rows[0]["on"], true);
    Ok(())
}

#[cfg(unix)]
#[test]
fn romfs_and_two_exefs_mods_produce_one_code_permissions_review() -> anyhow::Result<()> {
    let tmp = fixture();
    let home = tmp.path();
    let profile = home.join("profiles/default");
    let exe = home.join("versions/v3.2.0/Longshot.x86_64");
    fs::write(profile.join("profile.json"), r#"{"v":1,"mods":[]}"#)?;
    fs::write(profile.join("without-mod-tools"), [])?;

    let mixed = home.join("Mixed Mod");
    let code = profile.join("mods/Code Mod");
    let assets = profile.join("mods/Asset Mod");
    for path in [&mixed, &code] {
        fs::create_dir_all(path.join("exefs"))?;
        fs::write(path.join("exefs/code.ips"), b"PATCHEOF")?;
    }
    for path in [&mixed, &assets] {
        fs::create_dir_all(path.join("romfs"))?;
        fs::write(path.join("romfs/asset"), b"fixture asset")?;
    }

    let mut screen = Screen::default();
    screen.act(home, "add", "", Some(mixed))?;
    assert!(screen.review.is_some() && screen.pending_permissions.is_empty());
    screen.act(home, "confirm", "", None)?;
    assert!(screen.review.is_none());
    assert_eq!(screen.pending_permissions.len(), 2);
    let text = super::trust::descriptions(&screen.pending_permissions);
    assert!(text.contains("Code Mod") && text.contains("Mixed Mod"));
    assert!(!text.contains("Asset Mod"));

    fs::write(code.join("exefs/code.ips"), b"changed after review")?;
    assert!(screen.act(home, "confirm", "", None).is_err());
    // (a refusal leaves the question on the screen)
    assert_eq!(screen.pending_permissions.len(), 2);
    assert_eq!(super::trust::pending(home, &exe, &profile)?.len(), 2);
    screen.pending_permissions = super::trust::pending(home, &exe, &profile)?;
    screen.act(home, "confirm", "", None)?;
    assert!(screen.pending_permissions.is_empty());
    assert!(super::trust::pending(home, &exe, &profile)?.is_empty());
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

#[test]
fn a_panicking_worker_leaves_the_screen_available() {
    use super::Screen;
    let screen = std::sync::Mutex::new(Screen::default());
    screen.lock().unwrap().run_job(|state| {
        state.rows.push(json!({"id":"partial"}));
        panic!("synthetic worker panic");
    });
    let mut state = screen.lock().unwrap();
    assert!(state.rows.is_empty());
    assert!(state.message.contains("stopped unexpectedly"));
    state.run_job(|state| {
        state.rows.push(json!({"id":"next"}));
        Ok(())
    });
    assert_eq!(state.rows[0]["id"], "next");
}

#[cfg(unix)]
#[test]
fn hung_mod_tools_release_the_worker() {
    let mut worker = std::process::Command::new("sleep");
    let timeout = std::time::Duration::from_millis(50);
    let start = std::time::Instant::now();
    worker.arg("30");
    let err = super::builder::execute_with_timeout(worker, &[], timeout).unwrap_err();
    assert!(err.to_string().contains("took too long"));
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[cfg(unix)]
#[test]
fn discover_pages_on_and_a_dash_word_is_text_not_an_option() {
    let tmp = fixture();
    let home = tmp.path();
    let profile = home.join("profiles/default");
    let mut screen = Screen::default();
    screen.act(home, "installed", "", None).unwrap();
    screen.act(home, "search", "-foo bar", None).unwrap();
    // (the words come after `--`, so the builder takes "-foo" as a word)
    let sent = fs::read_to_string(profile.join("search-args")).unwrap();
    let sent: Vec<&str> = sent.lines().collect();
    let at = sent.iter().position(|a| *a == "--").unwrap();
    assert_eq!(&sent[at..], ["--", "-foo", "bar"]);
    assert!(sent.contains(&"--fits") && !sent.contains(&"--unsafe"));
    assert_eq!(screen.rows.len(), 2);
    assert_eq!(screen.total, 3);
    screen.act(home, "more", "", None).unwrap();
    assert_eq!(screen.rows.len(), 3);
    assert_eq!(name(&screen.rows[2]), "Three");
    assert!(screen.act(home, "more", "", None).is_err());
}

#[cfg(unix)]
#[test]
fn a_repository_is_added_with_the_key_the_player_saw() {
    let tmp = fixture();
    let home = tmp.path();
    let mut screen = Screen::default();
    screen.act(home, "installed", "", None).unwrap();
    screen
        .act(home, "add-source", "https://example.test/new", None)
        .unwrap();
    let review = screen.review.as_ref().unwrap();
    assert_eq!(review.title, "Add New repo?");
    assert_eq!(review.subject, "New repo");
    assert_eq!(
        review.args,
        args(&[
            "source",
            "add",
            "https://example.test/new",
            "--yes",
            "--accept-key",
            "KEY123"
        ])
    );
    assert!(
        screen
            .act(home, "add-source", "http://insecure.test", None)
            .is_err()
    );
}

#[cfg(unix)]
#[test]
fn repositories_are_put_in_order_and_removing_one_says_what_it_does() {
    let tmp = fixture();
    let home = tmp.path();
    let profile = home.join("profiles/default");
    fs::write(profile.join("two-sources"), "").unwrap();
    let mut screen = Screen::default();
    screen.act(home, "installed", "", None).unwrap();
    screen.act(home, "sources", "", None).unwrap();
    assert_eq!(screen.rows.len(), 2);
    // (the second dragged above the first: every address, in the new order)
    screen.move_source(home, 1, 0).unwrap();
    assert_eq!(
        fs::read_to_string(profile.join("order")).unwrap(),
        "source\norder\nhttps://example.test/b\nhttps://example.test/repo\n"
    );
    assert_eq!(screen.selection, 0);
    // (put down where it was: nothing to send)
    fs::remove_file(profile.join("order")).unwrap();
    screen.move_source(home, 1, 1).unwrap();
    assert!(!profile.join("order").exists());
    // (↑ ↓ are the same move)
    screen.select(0);
    screen.act(home, "down", "", None).unwrap();
    assert!(profile.join("order").exists());

    screen.select(0);
    screen.act(home, "remove-source", "", None).unwrap();
    let review = screen.review.as_ref().unwrap();
    assert_eq!(review.title, "Remove Example repo?");
    assert_eq!(review.go, "Remove repository");
    assert_eq!(review.subtitle, "example.test");
    assert_eq!(
        review.args,
        args(&["source", "remove", "https://example.test/repo"])
    );
    let labels: Vec<&str> = review.parts.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["WHAT HAPPENS", "ADDRESS", ""]);
    assert!(review.parts[0].lines[1].contains("stay installed"));
    assert_eq!(review.parts[1].lines, ["https://example.test/repo"]);
    let mut discover = Screen::default();
    assert!(
        discover.move_source(home, 0, 1).is_err(),
        "only the repositories' list"
    );
}

#[cfg(unix)]
#[test]
fn uninstall_from_discover_reviews_the_removal_of_the_profile_s_mod() {
    let tmp = fixture();
    let home = tmp.path();
    let profile = home.join("profiles/default");
    fs::write(
        profile.join("installed.json"),
        r#"{"ok":true,"result":{"mods":[{"id":"a/one","name":"One","on":true,"in_profile":true}]}}"#,
    )
    .unwrap();
    let mut screen = Screen::default();
    screen.act(home, "installed", "", None).unwrap();
    screen.act(home, "search", "", None).unwrap();
    assert_eq!(field_of(&screen.rows[0]), "a/one");
    screen.act(home, "remove", "", None).unwrap();
    let review = screen.review.as_ref().unwrap();
    assert_eq!(review.args, args(&["remove", "a/one"]));
    assert_eq!(review.subject, "One");
    assert_eq!(review.go, "Remove");
}

#[cfg(unix)]
fn field_of(row: &serde_json::Value) -> &str {
    row["id"].as_str().unwrap_or_default()
}

#[test]
fn a_switch_is_a_change_only_when_it_differs_from_the_page_s_reading() {
    let mut screen = Screen {
        section: Section::Discover,
        rows: vec![json!({"id":"a/one"})],
        profile_mods: vec![
            json!({"id":"demo","on":true}),
            json!({"id":"lib","on":false}),
        ],
        ..Default::default()
    };
    // (a switch made from Discover is read from the profile's mods, not from the search rows)
    screen.note_switch("demo", false);
    screen.note_switch("demo", false);
    screen.note_switch("lib", false);
    screen.note_switch("unknown", true);
    assert_eq!(screen.changed_switch, ["demo"]);
    screen.note_switch("lib", true);
    assert_eq!(screen.changed_switch, ["demo", "lib"]);
}

#[cfg(unix)]
#[test]
fn a_manual_add_reaches_the_profile_only_through_confirm() -> anyhow::Result<()> {
    const CHILD: &str = "LONGSHOT_TEST_MOD_CONFIRM_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // (the child sees no running game, whatever this PC runs)
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "mods::tests::a_manual_add_reaches_the_profile_only_through_confirm",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("LONGSHOT_TEST_PLAYER_PROCESSES", "none")
            .status()?;
        assert!(status.success());
        return Ok(());
    }
    let tmp = fixture();
    let home = tmp.path();
    let added = home.join("profiles/default/added");
    let file = home.join("manual mod.lsmod");
    fs::write(&file, [])?;
    let mut screen = Screen::default();
    screen.act(home, "add", "", Some(file.clone()))?;
    assert!(screen.review.is_some() && !added.exists());
    // (any other action drops the review: nothing was added)
    screen.act(home, "cancel", "", None)?;
    assert!(screen.review.is_none() && !added.exists());
    screen.act(home, "add", "", Some(file.clone()))?;
    screen.act(home, "confirm", "", None)?;
    assert_eq!(fs::read_to_string(&added)?, file.to_str().unwrap());
    assert!(screen.review.is_none());
    Ok(())
}

#[test]
fn clean_drops_invisible_characters_and_cuts_a_long_value() {
    use super::words::{clean, clean_text};
    assert_eq!(clean("na\u{202E}me\u{200B}\r\r\nline"), "name\nline");
    assert_eq!(clean_text("a\r\n\r\nb"), "a\n\nb");
    assert_eq!(clean(&"x".repeat(5000)).chars().count(), 2001);
}

#[cfg(unix)]
fn zip_of(path: &std::path::Path, entries: &[(&str, &[u8])]) {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, bytes) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

#[cfg(unix)]
#[test]
fn an_emulator_mod_is_imported_only_after_its_review() -> anyhow::Result<()> {
    let tmp = fixture();
    let home = tmp.path();
    let profile = home.join("profiles/default");
    let imported = profile.join("imported");
    let downloads = home.join("Downloads");
    fs::create_dir_all(&downloads)?;
    let zip = downloads.join("Faster Text.zip");
    zip_of(
        &zip,
        &[
            (
                "atmosphere/contents/0400486024DEC000/exefs/p.ips",
                b"PATCHEOF",
            ),
            ("atmosphere/contents/0400486024DEC000/romfs/a", b"a"),
            ("atmosphere/contents/0400486024DEC000/cheats/c.txt", b"c"),
        ],
    );
    let mut screen = Screen::default();
    screen.act(home, "add", "", Some(zip.clone()))?;
    let review = screen.review.as_ref().unwrap();
    assert_eq!(review.title, "Import Faster Text?");
    let mut expected = args(&["import"]);
    expected.push(zip.clone().into_os_string());
    expected.push("--name=Faster Text".into());
    assert_eq!(review.args, expected);
    let labels: Vec<_> = review.parts.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(
        labels,
        ["WHAT IT IS", "IT HOLDS", "WHAT HAPPENS", "IT ASKS FOR"]
    );
    for said in [
        "An emulator mod",
        "Faster Text  ·  romfs, exefs",
        "It changes the game's code: the next start builds it.",
        "Its cheats are left out",
        "Nothing is installed until you confirm.",
    ] {
        assert!(review.text.contains(said), "{said}: {}", review.text);
    }
    assert!(!imported.exists());
    screen.act(home, "cancel", "", None)?;
    assert!(screen.review.is_none() && !imported.exists());
    // (changed after the review: refused, nothing written)
    screen.act(home, "add", "", Some(zip.clone()))?;
    zip_of(&zip, &[("romfs/other", b"b")]);
    let error = screen.act(home, "confirm", "", None).unwrap_err();
    assert!(
        error.to_string().contains("changed after you reviewed it"),
        "{error}"
    );
    assert!(!imported.exists());
    // (a name the profile has: refused, as import would write over it)
    fs::create_dir_all(profile.join("mods/local~faster-text"))?;
    let error = screen.act(home, "add", "", Some(zip.clone())).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("already has a mod named Faster Text"),
        "{error}"
    );
    fs::remove_dir(profile.join("mods/local~faster-text"))?;
    screen.act(home, "add", "", Some(zip.clone()))?;
    screen.act(home, "confirm", "", None)?;
    assert!(imported.exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn several_emulator_mods_are_imported_together_and_errors_are_plain() -> anyhow::Result<()> {
    let tmp = fixture();
    let home = tmp.path();
    let downloads = home.join("Downloads");
    for rel in ["Pack/One/RomFS/a", "Pack/Two/romfs/b"] {
        fs::create_dir_all(downloads.join(rel).parent().unwrap())?;
        fs::write(downloads.join(rel), b"x")?;
    }
    let mut screen = Screen::default();
    screen.act(home, "add", "", Some(downloads.join("Pack")))?;
    let review = screen.review.as_ref().unwrap();
    assert_eq!(review.title, "Import 2 mods?");
    let mut expected = args(&["import"]);
    expected.push(downloads.join("Pack").into_os_string());
    assert_eq!(review.args, expected);
    assert!(review.text.contains("Asks for no permission."));
    fs::write(downloads.join("mod.7z"), b"x")?;
    let error = screen
        .act(home, "add", "", Some(downloads.join("mod.7z")))
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "mod.7z is a 7z or RAR archive, which Longshot cannot open. Extract it first, then choose the extracted folder."
    );
    assert!(screen.review.is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn without_mod_tools_zips_unpack_into_the_cache_and_packages_say_why() -> anyhow::Result<()> {
    let tmp = fixture();
    let home = tmp.path();
    let profile = home.join("profiles/default");
    fs::write(profile.join("profile.json"), r#"{"v":1,"mods":[]}"#)?;
    fs::write(profile.join("without-mod-tools"), [])?;
    let zip = home.join("Grass.zip");
    zip_of(&zip, &[("Grass/RomFS/model.bin", b"synthetic")]);
    let installed = profile.join("mods/local~grass");
    let mut screen = Screen::default();
    screen.act(home, "add", "", Some(zip.clone()))?;
    assert!(screen.basic);
    let scratch = screen
        .review
        .as_ref()
        .unwrap()
        .scratch
        .as_ref()
        .unwrap()
        .path()
        .to_owned();
    assert!(scratch.join("Grass/RomFS/model.bin").is_file());
    screen.act(home, "cancel", "", None)?;
    assert!(!scratch.exists() && !installed.exists());
    screen.act(home, "add", "", Some(zip.clone()))?;
    let scratch = screen
        .review
        .as_ref()
        .unwrap()
        .scratch
        .as_ref()
        .unwrap()
        .path()
        .to_owned();
    assert_eq!(screen.review.as_ref().unwrap().title, "Import Grass?");
    screen.act(home, "confirm", "", None)?;
    assert_eq!(fs::read(installed.join("romfs/model.bin"))?, b"synthetic");
    assert!(installed.join("mod.json").is_file());
    assert!(!scratch.exists());
    let package = home.join("demo.lsmod");
    fs::write(&package, b"package")?;
    let error = screen.act(home, "add", "", Some(package)).unwrap_err();
    assert!(error.to_string().contains("has no mod tools"), "{error}");
    fs::create_dir_all(home.join("Manifest"))?;
    fs::write(home.join("Manifest/mod.toml"), b"id = \"a/b\"")?;
    let error = screen
        .act(home, "add", "", Some(home.join("Manifest/mod.toml")))
        .unwrap_err();
    assert!(error.to_string().contains("has no mod tools"), "{error}");
    Ok(())
}

#[test]
fn the_repositories_sheet_names_no_repository_of_its_own() {
    // (the default repository comes from the builder's mod tools, already added and its key pinned, so the game's
    // Mods tab has it too: the launcher suggests none, and no catalog keeps the suggestion's words)
    let ui = include_str!("../../ui/mods.slint");
    for gone in [
        "LongshotMods",
        "Suggested: Longshot example mods",
        "Use this one",
    ] {
        assert!(!ui.contains(gone), "{gone} in ui/mods.slint");
    }
    let de = include_str!("../../assets/lang/de.json");
    assert!(
        !de.contains("Suggested: Longshot example mods"),
        "the suggestion's words in a catalog"
    );
}

#[test]
fn a_list_read_in_the_background_keeps_the_selection_and_what_the_page_said() {
    let row = |id: &str| serde_json::json!({"id": id, "path": id});
    let mut shown = Screen {
        rows: vec![row("a"), row("b")],
        message: "Installed.".into(),
        ..Default::default()
    };
    shown.selection = 1;
    shown.adopt(Screen {
        rows: vec![row("c"), row("a"), row("b")],
        ..Default::default()
    });
    assert_eq!((shown.selection, shown.message.as_str()), (2, "Installed."));
    assert!(shown.plain_installed());
    shown.showing_details = true;
    assert!(!shown.plain_installed());
}
