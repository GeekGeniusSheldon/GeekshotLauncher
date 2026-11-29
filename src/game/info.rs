//! Most builders can describe the game that would launch for this profile. Showing the window
//! only requires a disk lookup; the capability probe updates the picker when it finishes.
use super::{
    process::{Context, executable},
    versions::Version,
};
use crate::{Game, MainWindow};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

struct Probe {
    version: PathBuf,
    profile: PathBuf,
    started: Instant,
    built: Option<bool>,
    game_folder: Option<PathBuf>,
}
thread_local! {static PROBE:RefCell<Option<Probe>>=const { RefCell::new(None) };}

pub fn refresh(ui: &MainWindow, home_dir: &Path, profile: &Path, version: &Version) {
    let disk_build = version.folder.join("builds/default");
    let likely_built = disk_build.is_dir();
    let g = ui.global::<Game>();
    let should_probe = PROBE.with_borrow_mut(|last| {
        if let Some(p) = last
            && p.version == version.folder
            && p.profile == profile
            && p.started.elapsed() < RECENT_PROBE
        {
            g.set_playable(p.built.unwrap_or(likely_built));
            return false;
        }
        *last = Some(Probe {
            version: version.folder.clone(),
            profile: profile.to_owned(),
            started: Instant::now(),
            built: None,
            game_folder: None,
        });
        true
    });
    if !should_probe {
        return;
    }
    g.set_playable(likely_built);
    let weak = ui.as_weak();
    let dir = home_dir.to_owned();
    let version = version.clone();
    let profile = profile.to_owned();
    thread::spawn(move || {
        let result = Context::for_profile(&dir, &profile)
            .and_then(|context| probe(&context, &version.folder));
        let Ok((present, output)) = result else {
            return;
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            PROBE.with_borrow_mut(|last| {
                if let Some(p) = last
                    && p.version == version.folder
                    && p.profile == profile
                {
                    p.built = Some(present);
                    p.game_folder = output.is_dir().then_some(output);
                    let g = ui.global::<Game>();
                    if g.get_current_tag() == version.tag {
                        g.set_playable(present);
                    }
                }
            });
        });
    });
}

fn probe(context: &Context, version: &Path) -> anyhow::Result<(bool, PathBuf)> {
    let found = describe(
        context,
        version,
        PROBE_TIMEOUT,
        &super::process::Cancel::default(),
    )?;
    Ok((found.present, found.folder))
}

/// What `info` says of a version's game folder for a profile.
pub(super) struct Described {
    pub present: bool,
    /// Play's fast check finds it current: play starts the game with no build and no shader preparation.
    pub up_to_date: bool,
    pub folder: PathBuf,
}

/// Home's background check of whether a version is built: it only refines a guess, so it does not wait long.
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
/// A version probed this recently is not probed again.
const RECENT_PROBE: Duration = Duration::from_secs(4);
/// Play's check, which the player waits for: a builder just built or downloaded took 15 s to answer its first
/// call on Windows, so it waits far longer than Home does.
pub(super) const PLAY_TIMEOUT: Duration = Duration::from_secs(30);

/// `info --profile` of the version's builder, ended after `timeout` or when `cancel` is raised, refused for a
/// builder of another protocol (builder_cli::OldBuilder).
pub(super) fn describe(
    context: &Context,
    version: &Path,
    timeout: Duration,
    cancel: &super::process::Cancel,
) -> anyhow::Result<Described> {
    use anyhow::Context as _;
    let exe = version.join(executable());
    let info = super::builder_cli::info(context, &exe, timeout, cancel)?;
    if super::builder_cli::info_protocol(&info) != Some(super::builder_cli::PROTOCOL) {
        return Err(super::builder_cli::OldBuilder {
            protocol: super::builder_cli::info_protocol(&info),
        }
        .into());
    }
    anyhow::ensure!(
        info["capabilities"].is_object(),
        "No builder capability information."
    );
    let reported = Path::new(
        info["build"]["folder"]
            .as_str()
            .context("Missing build folder.")?,
    );
    let output = build_folder(version, reported)?;
    let builds = version.join("builds");
    anyhow::ensure!(
        !super::versions::linked(&builds) && !super::versions::linked(&output),
        "Linked build folder"
    );
    Ok(Described {
        present: info["build"]["present"] == true,
        up_to_date: info["build"]["up_to_date"] == true,
        folder: output,
    })
}

/// The build folder the builder reported, spelled under this version's `builds`. A linked home (`/home` ->
/// `/var/home` on Fedora Atomic) can give the builder a different spelling of the same folder.
fn build_folder(version: &Path, reported: &Path) -> anyhow::Result<PathBuf> {
    use anyhow::Context as _;
    let builds = version.join("builds");
    anyhow::ensure!(
        super::versions::is_build_in(reported, &builds),
        "The builder reported a folder outside this version."
    );
    Ok(builds.join(reported.file_name().context("Missing build folder name.")?))
}

/// The builder resolves code-mod profiles into their own build directory.
pub(super) fn folder(version: &Path, profile: &Path) -> PathBuf {
    PROBE
        .with_borrow(|last| {
            last.as_ref()
                .filter(|p| p.version == version && p.profile == profile)
                .and_then(|p| p.game_folder.clone())
        })
        .unwrap_or_else(|| version.join("builds/default"))
}

pub(super) fn invalidate() {
    PROBE.with_borrow_mut(|p| *p = None);
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_build_reported_under_the_real_home_is_inside_the_linked_version() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let real_home = temp.path().join("var/home");
        let version = real_home.join("player/versions/nightly-920");
        std::fs::create_dir_all(version.join("builds/default"))?;
        std::os::unix::fs::symlink(&real_home, temp.path().join("home"))?;
        let linked = temp.path().join("home/player/versions/nightly-920");

        let folder = build_folder(&linked, &version.join("builds/default"))?;
        assert_eq!(folder, linked.join("builds/default"));
        assert!(
            build_folder(
                &linked,
                &real_home.join("player/versions/other/builds/default")
            )
            .is_err()
        );
        Ok(())
    }
}
