#![cfg_attr(windows, windows_subsystem = "windows")]

mod controller;
mod desktop;
mod diagnostics;
mod folders;
use folders::mod_store;
mod game;
mod home;
mod i18n;
mod logbook;
mod mods;
mod players;
mod preferences;
mod shell;
mod storage;
mod update;
mod window_events;
use anyhow::{Context, Result, ensure};
use slint::{
    CloseRequestResponse, ComponentHandle, Model, Timer, TimerMode, winit_030::WinitWindowAccessor,
};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

slint::include_modules!();

#[derive(Debug, PartialEq)]
enum Start {
    Window(Option<PathBuf>),
    Play {
        folder: Option<PathBuf>,
        profile: Option<PathBuf>,
        launcher_home: Option<PathBuf>,
    },
}

fn arguments(args: &[OsString]) -> Result<Start> {
    let mut play = false;
    let mut folder = None;
    let mut profile = None;
    let mut launcher_home = None;
    let mut args = args.iter().peekable();
    while let Some(arg) = args.next() {
        let mut path = || {
            args.next_if(|p| !p.to_string_lossy().starts_with("--"))
                .map(PathBuf::from)
        };
        if arg == "--play" {
            ensure!(
                !play && folder.is_none(),
                "--launch and --play go one at a time."
            );
            play = true;
            folder = path();
        } else if arg == "--launch" {
            ensure!(
                !play && folder.is_none(),
                "--launch and --play go one at a time."
            );
            folder = Some(path().context("--launch needs a game folder.")?);
        } else if arg == "--profile" {
            ensure!(profile.is_none(), "Specify only one profile.");
            profile = Some(path().context("--profile needs a profile folder.")?);
        } else if arg == "--launcher-home" {
            ensure!(launcher_home.is_none(), "Specify only one launcher home.");
            launcher_home = Some(std::path::absolute(
                path().context("--launcher-home needs a folder.")?,
            )?);
        }
    }
    if play {
        Ok(Start::Play {
            folder,
            profile,
            launcher_home,
        })
    } else {
        ensure!(
            profile.is_none() && launcher_home.is_none(),
            "Shortcut folder options require --play."
        );
        Ok(Start::Window(folder))
    }
}

fn busy(ui: &MainWindow) -> bool {
    ui.get_navigation_locked()
}

fn navigate(ui: &MainWindow, root: &Path, page: Page) {
    if busy(ui) {
        return;
    }
    if ui.get_page() == Page::Build && page != Page::Build {
        ui.global::<Game>().set_play_after_build(false);
    }
    if ui.get_page() != page || ui.global::<Updates>().get_show_notes() {
        ui.global::<Game>().set_show_log(false);
        ui.global::<Updates>().set_show_notes(false);
    }
    let result = match page {
        Page::Saves => players::refresh_saves(ui, root),
        Page::Home | Page::Profiles | Page::ChoosePlayer => players::refresh(ui, root),
        Page::Settings => preferences::refresh(ui, root),
        Page::Logs => logbook::refresh(ui, root),
        Page::Mods => {
            mods::refresh(ui, root);
            Ok(())
        }
        Page::Versions | Page::Build | Page::Launch => Ok(()),
    };
    if matches!(page, Page::Home | Page::Versions) {
        game::refresh(ui, root);
    }
    ui.global::<Shell>().set_popup(Popup::Closed);
    shell::refresh(ui);
    ui.set_page(page);
    if let Err(e) = result {
        ui.set_notice(format!("{e:#}").into());
    }
}

fn window(root: PathBuf, folder: Option<PathBuf>) -> Result<()> {
    let Some(instance) = home::acquire(&root)? else {
        let signal = root.join("launcher.show");
        if let Some(folder) = folder {
            // Resolve a relative argument in the caller's working directory.
            let folder = std::path::absolute(folder)?;
            home::write_json(&signal, &serde_json::to_value(folder)?)?;
        } else if let Err(error) = fs::File::create_new(&signal)
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        return Ok(());
    };
    diagnostics::start(&root, false);
    let ui = MainWindow::new()?;
    slint::set_xdg_app_id("longshot-launcher")?;
    if let Err(error) = update::recover_after_lock() {
        ui.set_notice(format!("{error:#}").into());
    }
    if let Err(error) = game::registry::prepare(&root, home::is_portable(&root)) {
        ui.set_notice(format!("{error:#}").into());
    }
    preferences::bind(&ui, &root)?;
    if let Err(e) = players::bind(&ui, root.clone()) {
        ui.set_notice(format!("{e:#}").into());
    }
    let choose_profile = ui.global::<Players>().get_profiles().row_count() != 1;
    let pending_folder = std::rc::Rc::new(std::cell::RefCell::new(folder));
    if choose_profile {
        ui.set_page(Page::ChoosePlayer);
    } else if let Some(folder) = pending_folder.take()
        && let Err(e) = game::select_folder(&root, &folder)
    {
        ui.set_notice(format!("{e:#}").into());
    }
    game::bind(&ui, root.clone());
    update::bind(&ui, root.clone());
    window_events::bind(&ui, root.clone());
    mods::bind(&ui, &root);
    logbook::bind(&ui, &root);
    shell::bind(&ui);
    let poke = root.join("launcher.show");
    let weak = ui.as_weak();
    let nav_root = root.clone();
    let chooser_folder = pending_folder.clone();
    ui.on_navigate(move |page| {
        if let Some(ui) = weak.upgrade() {
            let leaving_chooser = ui.get_page() == Page::ChoosePlayer && page == Page::Home;
            if leaving_chooser
                && let Some(folder) = chooser_folder.take()
                && let Err(error) = game::select_folder(&nav_root, &folder)
            {
                ui.set_notice(format!("{error:#}").into());
            }
            navigate(&ui, &nav_root, page);
            if leaving_chooser && let Err(error) = game::first_run(&ui, &nav_root) {
                ui.set_notice(format!("{error:#}").into());
            }
        }
    });
    let weak = ui.as_weak();
    ui.global::<Preferences>().on_navigate(move |page| {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_navigate(page);
        }
    });
    let weak = ui.as_weak();
    ui.global::<Game>().on_show_launch(move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<Shell>().set_popup(Popup::Closed);
            ui.set_page(Page::Launch);
        }
    });
    let weak = ui.as_weak();
    ui.global::<Game>().on_show_wizard(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_page(Page::Build);
        }
    });
    let weak = ui.as_weak();
    ui.global::<Game>().on_show_storage(move || {
        if let Some(ui) = weak.upgrade()
            && !busy(&ui)
        {
            ui.global::<Preferences>()
                .set_section(SettingsGroup::Storage);
            ui.invoke_navigate(Page::Settings);
        }
    });
    if !choose_profile {
        game::first_run(&ui, &root)?;
    }
    let weak = ui.as_weak();
    ui.global::<Game>().on_show_home(move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_navigate(Page::Home);
        }
    });
    let weak = ui.as_weak();
    ui.global::<Players>().on_show_home(move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_navigate(Page::Home);
        }
    });
    let weak = ui.as_weak();
    ui.on_go_back(move || {
        if let Some(ui) = weak.upgrade() {
            if ui.global::<Shell>().get_popup() != Popup::Closed {
                ui.global::<Shell>().set_popup(Popup::Closed);
                return;
            }
            if ui.global::<Updates>().get_channel_prompt() {
                ui.global::<Updates>().set_channel_prompt(false);
                return;
            }
            let players = ui.global::<Players>();
            let game = ui.global::<Game>();
            if !players.get_prompt().is_empty() {
                players.invoke_cancel();
                return;
            }
            match ui.get_page() {
                Page::ChoosePlayer => {}
                Page::Mods if mods::back(&ui) => (),
                Page::Saves if players.get_save_details_open() => {
                    players.set_save_details_open(false)
                }
                Page::Build if game.get_folders_open() => game.set_folders_open(false),
                Page::Build | Page::Launch if game.get_show_log() => game.set_show_log(false),
                Page::Build | Page::Versions if game.get_show_notes() => game.set_show_notes(false),
                Page::Build if game.get_step() == GameStep::Welcome => game.invoke_skip_setup(),
                Page::Build if game.get_busy() => {
                    if game.get_step() == GameStep::Building {
                        game.invoke_confirm_stop();
                    } else {
                        ui.set_notice(
                            "Use Cancel on the build screen to stop this operation.".into(),
                        );
                    }
                }
                Page::Build if !game.get_license().is_empty() => game.set_license("".into()),
                Page::Build if game.get_step() == GameStep::Settings => {
                    game.set_step(GameStep::Files);
                    game.set_status("".into());
                }
                Page::Settings | Page::Home if ui.global::<Updates>().get_show_notes() => {
                    ui.global::<Updates>().set_show_notes(false);
                }
                Page::Logs => ui.invoke_navigate(Page::Settings),
                _ => ui.invoke_navigate(Page::Home),
            }
        }
    });
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() && busy(&ui) {
            let game = ui.global::<Game>();
            if game.get_busy() && game.get_step() == GameStep::Building {
                ui.set_close_after_stop(true);
                ui.set_asking_to_stop(true);
            } else {
                ui.set_notice("An operation is in progress. Let it finish or cancel it before closing the launcher.".into());
            }
            CloseRequestResponse::KeepWindowShown
        } else {
            CloseRequestResponse::HideWindow
        }
    });
    let weak = ui.as_weak();
    ui.global::<Game>().on_confirm_stop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_close_after_stop(false);
            ui.set_asking_to_stop(true);
        }
    });
    let weak = ui.as_weak();
    ui.on_stop_confirmed(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_asking_to_stop(false);
            ui.global::<Game>().invoke_cancel();
        }
    });
    let weak = ui.as_weak();
    ui.on_request_exit(move || {
        if let Some(ui) = weak.upgrade() {
            let _ = ui
                .window()
                .dispatch_event_with_result(slint::platform::WindowEvent::CloseRequested);
        }
    });
    let weak = ui.as_weak();
    let notifications = Timer::default();
    let claimed = root.join("launcher.show.claimed");
    let signal_root = root.clone();
    notifications.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        if let Some(ui) = weak.upgrade()
            && !ui.global::<Game>().get_busy()
            && (ui.get_asking_to_stop() || ui.get_close_after_stop())
        {
            let close = ui.get_close_after_stop() && !ui.get_asking_to_stop();
            ui.set_asking_to_stop(false);
            ui.set_close_after_stop(false);
            if close {
                ui.invoke_request_exit();
            }
        }
        if let Some(ui) = weak.upgrade() {
            // Claim the complete request before reading so a later click stays queued.
            if fs::rename(&poke, &claimed).is_ok() {
                if let Ok(bytes) = fs::read(&claimed)
                    && let Ok(folder) = serde_json::from_slice::<PathBuf>(&bytes)
                {
                    pending_folder.replace(Some(folder));
                }
                let _ = fs::remove_file(&claimed);
                ui.window().set_minimized(false);
                ui.window().with_winit_window(|w| w.focus_window());
            }
            if ui.get_page() != Page::ChoosePlayer
                && !busy(&ui)
                && !ui.get_modal_open()
                && let Some(folder) = pending_folder.take()
            {
                match game::select_folder(&signal_root, &folder) {
                    Ok(()) => ui.invoke_navigate(Page::Home),
                    Err(error) => ui.set_notice(format!("{error:#}").into()),
                }
            }
        }
    });
    let _controller = controller::listen(&ui);
    let tv = controller::tv_mode();
    ui.set_tv_mode(tv);
    ui.window().set_fullscreen(tv);
    if ui.get_page() == Page::Home {
        let weak = ui.as_weak();
        Timer::single_shot(Duration::ZERO, move || {
            if let Some(ui) = weak.upgrade() {
                ui.invoke_focus_home();
            }
        });
    }
    ui.run()?;
    drop(ui);
    diagnostics::event("Launcher closed");
    drop(instance);
    update::restart_if_needed()
}

fn review_shortcut_grant(root: &Path, grant: &mods::trust::Grant) -> Result<bool> {
    let window = ShortcutTrustWindow::new().with_context(|| {
        format!(
            "Open Longshot Launcher to review permissions for {} before playing.",
            grant.name()
        )
    })?;
    let settings = home::settings(root)?;
    let language = settings["uiLanguage"]
        .as_str()
        .and_then(i18n::pick)
        .unwrap_or_else(i18n::system);
    let locale = window.global::<Locale>();
    locale.set_language(language.into());
    locale.on_lookup(|lang, key| i18n::lookup(&lang, &key).into());
    window
        .global::<Mods>()
        .on_review_paragraphs(mods::review_paragraphs);
    window.set_importing(grant.is_import());
    window.set_details(grant.description().into());
    let weak = window.as_weak();
    let mut cursor = None;
    window.window().on_winit_window_event(move |_, event| {
        if let Some(visible) = window_events::focus_visibility(event, &mut cursor)
            && let Some(window) = weak.upgrade()
        {
            window.global::<Ink>().set_focus_visible(visible);
        }
        slint::winit_030::EventResult::Propagate
    });
    let allowed = std::rc::Rc::new(std::cell::Cell::new(false));
    let response = allowed.clone();
    let weak = window.as_weak();
    window.on_answer(move |allow| {
        response.set(allow);
        if let Some(window) = weak.upgrade() {
            let _ = window.hide();
        }
    });
    window
        .run()
        .context("A graphical session is required to review mod permissions.")?;
    Ok(allowed.get())
}

/// Closing the first-run chooser leaves the downloaded launcher untouched.
fn choose_install(dest: &Path) -> Result<Option<bool>> {
    let window = SetupWindow::new()?;
    let settings = home::resolve()
        .and_then(|root| home::settings(&root))
        .unwrap_or_default();
    let language = settings["uiLanguage"]
        .as_str()
        .and_then(i18n::pick)
        .unwrap_or_else(i18n::system);
    let locale = window.global::<Locale>();
    locale.set_language(language.into());
    locale.on_lookup(|lang, key| i18n::lookup(&lang, &key).into());
    let parent = dest.parent().context("Missing installation folder")?;
    window.set_description(
        i18n::lookup(
            language,
            "Install for your account in {0} and open Longshot from your applications menu.",
        )
        .replace("{0}", &home::display(parent))
        .into(),
    );
    let choice = std::rc::Rc::new(std::cell::Cell::new(None));
    let answer = |install| {
        let choice = choice.clone();
        let weak = window.as_weak();
        move || {
            choice.set(Some(install));
            if let Some(window) = weak.upgrade() {
                let _ = window.hide();
            }
        }
    };
    let weak = window.as_weak();
    window.on_cancel(move || {
        if let Some(window) = weak.upgrade() {
            let _ = window.hide();
        }
    });
    window.on_confirmed(answer(true));
    window.on_secondary(answer(false));
    window.run()?;
    Ok(choice.get())
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if game::handle_nvidia_cache_argument(&args)? || update::startup(&args)? {
        return Ok(());
    }
    match arguments(&args)? {
        Start::Window(folder) => window(home::resolve()?, folder),
        Start::Play {
            folder,
            profile,
            launcher_home,
        } => {
            let root = match launcher_home {
                Some(root) => root,
                None => home::resolve()?,
            };
            diagnostics::start(&root, true);
            if let Some(_guard) = home::acquire(&root)? {
                game::registry::prepare(&root, home::is_portable(&root))?;
                players::initialize(&root)?;
                players::migrate_stable(&root)?;
            }
            let child = game::play(&root, folder.as_deref(), profile.as_deref(), |grant| {
                review_shortcut_grant(&root, grant)
            })?;
            if profile.is_some()
                && let Some(mut child) = child
            {
                let status = child.wait().context("Waiting for the game")?;
                ensure!(status.success(), "Longshot stopped with {status}.");
            }
            Ok(())
        }
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            diagnostics::event("Launcher stopped after an error");
            eprintln!("Longshot Launcher: {e:#}");
            if std::env::args_os().len() == 1 {
                let _ = rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("Longshot Launcher")
                    .set_description(format!("{e:#}"))
                    .show();
            }
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod cli_tests {
    use super::*;
    fn parse(args: &[&str]) -> Result<Start> {
        arguments(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }
    #[test]
    fn handles_shortcuts_and_unknown_options() {
        assert_eq!(
            parse(&["--extra", "--play", "A folder"]).unwrap(),
            Start::Play {
                folder: Some("A folder".into()),
                profile: None,
                launcher_home: None,
            }
        );
        assert_eq!(
            parse(&["--play"]).unwrap(),
            Start::Play {
                folder: None,
                profile: None,
                launcher_home: None,
            }
        );
        assert_eq!(
            parse(&["--profile", "Player Two", "--play", "Version One"]).unwrap(),
            Start::Play {
                folder: Some("Version One".into()),
                profile: Some("Player Two".into()),
                launcher_home: None,
            }
        );
        assert!(
            matches!(parse(&["--play", "--launcher-home", "Control"]), Ok(Start::Play { launcher_home: Some(path), .. }) if path.is_absolute())
        );
        assert!(parse(&["--launcher-home", "Control"]).is_err());
        assert!(parse(&["--play", "--profile"]).is_err());
        assert!(parse(&["--profile", "unused"]).is_err());
        assert!(parse(&["--launch", "--play"]).is_err());
        assert!(parse(&["--launch", "dir", "--play"]).is_err());
    }
}
