//! Observe the builder's play command without owning the game's lifetime.
use super::{
    process::{Output, builder_output},
    versions::Session,
};
use crate::{
    Game, MainWindow,
    logbook::{BuildLog, Transcript},
};
use serde_json::Value;
use slint::ComponentHandle;
use std::{
    io,
    path::Path,
    process::ExitStatus,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub(super) fn play(
    window: &MainWindow,
    home: &Path,
    work: &super::jobs::SharedWork,
    folder: &Path,
    profile: &Path,
) -> anyhow::Result<()> {
    let g = window.global::<Game>();
    if g.get_playing() {
        return Ok(());
    }
    g.set_show_log(false);
    g.set_log_rows(Default::default());
    g.set_log_tail(false);
    g.set_log_filter("".into());
    g.set_launch_log_available(false);
    g.set_launch_phase("launching".into());
    g.set_launch_fraction(-1.);
    g.set_launch_eta("".into());
    g.set_launch_step("".into());
    g.set_last_build_seconds(-1);
    g.invoke_show_launch();
    let mut session =
        super::versions::start_for(home, folder, profile, super::versions::LaunchMode::Window)
            .inspect_err(|_| {
                g.invoke_show_home();
                crate::diagnostics::event("Game launch failed");
            })?;
    g.set_status("".into());
    window.global::<crate::Shell>().set_crash_message("".into());
    if let Some((profile, folder, elapsed)) = work.lock().unwrap().finished_build.take()
        && profile == session.profile
        && folder == session.folder
    {
        g.set_last_build_seconds(elapsed.as_secs().min(i32::MAX as u64) as i32);
    }
    g.set_playing(true);
    let weak = window.as_weak();
    let home = home.to_owned();
    thread::spawn(move || {
        let result = wait(&mut session, &weak, &home);
        let _ = weak
            .upgrade_in_event_loop(move |ui| finished(&ui, &home, session.steam_opener, result));
    });
    Ok(())
}

fn finished(ui: &MainWindow, home: &Path, steam_opener: bool, result: io::Result<ExitStatus>) {
    let g = ui.global::<Game>();
    g.set_playing(false);
    if ui.get_page() == crate::Page::Launch {
        g.set_show_log(false);
        if steam_opener && result.as_ref().is_ok_and(|s| s.success()) {
            g.set_launch_phase("steam".into());
        } else {
            g.invoke_show_home();
        }
    }
    if !steam_opener {
        let _ = crate::players::refresh_saves(ui, home);
    }
    let note = match result {
        Ok(status) if steam_opener => {
            if status.success() {
                ""
            } else {
                "Steam could not open the game shortcut."
            }
        }
        Ok(status) => match status.code() {
            Some(120) => "Choose your game files and build this version for the current profile.",
            Some(121) => "Longshot could not build or start the game.",
            Some(123) => "This profile is already playing or building.",
            Some(0 | 130 | 143 | -1073741510) => "",
            _ if !status.success() => {
                ui.global::<crate::Shell>()
                    .set_crash_message(format!("Longshot exited with {status}.").into());
                crate::diagnostics::event("Game process ended unexpectedly");
                ""
            }
            _ => "",
        },
        Err(_) => "Longshot's exit status could not be read.",
    };
    if !note.is_empty() {
        crate::diagnostics::event("Game ended with an error");
        g.set_status(note.into());
    }
}

#[derive(Default)]
struct Rebuild {
    started: Option<Instant>,
    step: String,
    fraction: Option<f64>,
    eta: Option<Instant>,
    transcript: Option<Transcript>,
}

impl Rebuild {
    fn observe(&mut self, event: &Value, now: Instant) {
        match event["type"].as_str() {
            Some("stage" | "progress") => {
                let start = *self.started.get_or_insert(now);
                if let Some(text) = event["text"].as_str().filter(|s| !s.is_empty()) {
                    self.step = text.to_owned();
                } else if event["type"] == "stage" || self.step.is_empty() {
                    self.step = event["stage"].as_str().unwrap_or_default().to_owned();
                }
                if let Some(f) = event["overall"].as_f64().filter(|f| *f > 0. && *f < 1.) {
                    self.fraction = Some(f);
                    let elapsed = now.duration_since(start).as_secs_f64();
                    if elapsed >= 1. {
                        self.eta = deadline(now, elapsed * (1. - f) / f);
                    }
                }
            }
            Some("eta") if self.started.is_some() => {
                self.eta = event["seconds"].as_f64().and_then(|s| deadline(now, s));
            }
            Some("done") => *self = Self::default(),
            _ => {}
        }
    }
}

fn deadline(now: Instant, seconds: f64) -> Option<Instant> {
    now.checked_add(Duration::try_from_secs_f64(seconds).ok()?)
}

fn running(system: &mut System, builder: Pid, folder: &Path) -> bool {
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_exe(UpdateKind::OnlyIfNotSet),
    );
    system.processes().values().any(|p| {
        let Some(exe) = p.exe() else { return false };
        if !exe.starts_with(folder)
            || !exe
                .file_stem()
                .is_some_and(|s| s.eq_ignore_ascii_case("longshot"))
        {
            return false;
        }
        let mut parent = p.parent();
        while let Some(pid) = parent {
            if pid == builder {
                return true;
            }
            parent = system.process(pid).and_then(|p| p.parent());
        }
        false
    })
}

fn wait(
    session: &mut Session,
    window: &slint::Weak<MainWindow>,
    home: &Path,
) -> io::Result<ExitStatus> {
    let Some(output) = builder_output(&mut session.child) else {
        return session.child.wait();
    };
    let transcript = Transcript::start(home, BuildLog::Launch)
        .inspect_err(|e| eprintln!("Could not open the local launch log: {e}"))
        .ok();
    let available = transcript.is_some();
    let _ = window
        .upgrade_in_event_loop(move |ui| ui.global::<Game>().set_launch_log_available(available));
    let state = Arc::new(Mutex::new(Rebuild {
        transcript,
        ..Default::default()
    }));
    let reader_state = state.clone();
    let notices = window.clone();
    thread::spawn(move || {
        for line in output {
            let Output::Line { text, stderr } = line else {
                continue;
            };
            let mut state = reader_state.lock().unwrap();
            if let Some(log) = &mut state.transcript
                && let Err(e) = log.line(if stderr { "stderr" } else { "stdout" }, &text)
            {
                eprintln!("Could not write the local launch log: {e}");
                state.transcript = None;
            }
            if !stderr
                && text.starts_with('{')
                && let Ok(event) = serde_json::from_str(&text)
            {
                state.observe(&event, Instant::now());
                if event["type"] == "warning" && event["code"] == "mod_needs_import" {
                    let _ = notices.upgrade_in_event_loop(|ui| {
                        ui.set_notice("Some mods still need importing. After closing the game, open Mods and choose the extracted mod folder.".into());
                    });
                }
            }
        }
    });

    let mut system = System::new().ok();
    let mut last_scan = None;
    let mut previous = None;
    let builds = session.folder.join("builds");
    loop {
        if let Some(exit) = session.child.try_wait()? {
            return Ok(exit);
        }
        let now = Instant::now();
        let mut snapshot = state.lock().unwrap();
        if let Some(log) = &mut snapshot.transcript
            && let Err(e) = log.flush()
        {
            eprintln!("Could not flush the local launch log: {e}");
            snapshot.transcript = None;
        }
        let rebuilding = snapshot.started.is_some();
        let fraction = snapshot.fraction.map_or(-1., |f| f.min(0.99) as f32);
        let eta = snapshot
            .eta
            .map(|until| until.saturating_duration_since(now).as_secs())
            .filter(|s| *s > 0);
        let step = snapshot.step.clone();
        drop(snapshot);
        if !rebuilding && last_scan.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1))
        {
            last_scan = Some(now);
            if let Some(system) = &mut system
                && running(system, Pid::from_u32(session.child.id()), &builds)
            {
                let _ = window.upgrade_in_event_loop(|ui| {
                    ui.global::<Game>().set_launch_phase("running".into())
                });
                state.lock().unwrap().transcript = None;
                return session.child.wait();
            }
        }
        let view = (rebuilding, fraction, eta, step);
        if previous.as_ref() != Some(&view) {
            let step = view.3.clone();
            previous = Some(view);
            let _ = window.upgrade_in_event_loop(move |ui| {
                let g = ui.global::<Game>();
                g.set_launch_phase(
                    if rebuilding {
                        "rebuilding"
                    } else {
                        "launching"
                    }
                    .into(),
                );
                g.set_launch_step(step.into());
                g.set_launch_fraction(fraction);
                g.set_launch_eta(
                    eta.map(|s| format!("About {} remaining", super::forecast::duration(s as f64)))
                        .unwrap_or_default()
                        .into(),
                );
            });
        }
        thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rebuild_time_follows_builder_events() {
        let now = Instant::now();
        let mut state = Rebuild::default();
        state.observe(
            &json!({"type":"stage","stage":"compile","text":"Compiling"}),
            now,
        );
        state.observe(
            &json!({"type":"progress","overall":0.25}),
            now + Duration::from_secs(2),
        );
        assert_eq!(state.step, "Compiling");
        assert_eq!(state.fraction, Some(0.25));
        assert_eq!(state.eta, Some(now + Duration::from_secs(8)));
        state.observe(
            &json!({"type":"stage","stage":"shaders","text":"Preparing shaders"}),
            now + Duration::from_secs(5),
        );
        assert_eq!(state.step, "Preparing shaders");
        state.observe(&json!({"type":"done"}), now + Duration::from_secs(7));
        assert!(state.step.is_empty());
        assert!(state.started.is_none());
        assert!(state.eta.is_none());
    }
}
