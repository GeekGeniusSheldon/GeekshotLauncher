//! A pull request's (or main's) version is built on this PC, by that commit's own builder, with nothing from CI and no
//! nightly. The launcher does the one part no builder can do for itself, getting the first copy of it, with Longshot's own
//! `build-tools` crate (a copy of it in `vendor/build-tools`, made and checked by `scripts/build_tools.py`), which that
//! builder uses too:
//!
//! 1. **The source**: the commit's archive from the forge (or the one a caller made, such as a stack of pull requests'
//!    merge: [`Input::Archive`]), checked and unpacked, its PAX comment naming the commit.
//! 2. **The tools its tools.lock pins**, Rust among them, in the builder's own cache, each checked by SHA-256.
//! 3. **That source's `longshot-builder`**, compiled once, as the release compiles one, and kept by the commit. Its `info`
//!    must say protocol 2.
//! 4. **That builder's own `from-source --self`**: it makes the version folder of itself, with the commit's plan, compile
//!    steps and third-party list.
//!
//! A source with no Rust builder, one older than its tools.lock naming what compiles it, or one that speaks another
//! protocol, is refused, saying why. The caller shows the contributor-code warning and asks for confirmation first;
//! nothing here is sandboxed.
mod exec;

use super::{
    builder_cli::{self, Invoke, PROTOCOL},
    process::{Cancel, Context, executable, run},
};
use crate::home;
use anyhow::{Context as _, Result, anyhow, ensure};
use build_tools::{cache, cargo, install as tools, lock, source};
use std::{
    cell::RefCell,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

/// Where the source comes from.
pub(super) enum Input<'a> {
    /// A commit of Longshot's repository: its archive is downloaded.
    Commit(&'a str),
    /// An archive someone else made (a stack of pull requests, merged), which names `commit` in its PAX comment.
    #[allow(
        dead_code,
        reason = "made by a pull request stack's merge (#271) and by the end-to-end test"
    )]
    Archive { path: &'a Path, commit: &'a str },
}

impl Input<'_> {
    fn commit(&self) -> &str {
        match self {
            Input::Commit(c) | Input::Archive { commit: c, .. } => c,
        }
    }
}

/// Which step stopped (the error card's title says which).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The source could not be got or read.
    Source,
    /// Rust or a build tool could not be got.
    Tools,
    /// The commit's builder did not compile, or would not run.
    Builder,
    /// A commit older than what builds one here.
    Old,
    /// A commit newer than this launcher.
    New,
}

/// A local build that stopped, with the step it stopped at. Its text is the card's: the first line the summary, the
/// rest what the tool said.
#[derive(Debug)]
pub(crate) struct LocalBuildError {
    pub phase: Phase,
    /// The pull request's number; none for main.
    pub pr: Option<u64>,
    /// Its page, to open from the card.
    pub link: String,
    pub text: String,
}

impl std::fmt::Display for LocalBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}
impl std::error::Error for LocalBuildError {}

impl LocalBuildError {
    /// The card's kind (game-model.slint's `problem-kind`, error-card.slint's `ProblemTitle`): worded for a pull
    /// request when it is one, for "this version" otherwise (`version-<kind>`).
    pub(crate) fn problem_kind(&self) -> String {
        let kind = match self.phase {
            Phase::Source => "source",
            Phase::Tools => "tools",
            Phase::Builder => "builder",
            Phase::Old => "old",
            Phase::New => "new",
        };
        if self.pr.is_some() {
            kind.to_owned()
        } else {
            format!("version-{kind}")
        }
    }
}

/// What a step of the build knows of what it builds, for its errors.
struct Of<'a> {
    pr: Option<u64>,
    link: &'a str,
    cancel: &'a Cancel,
}

impl Of<'_> {
    fn fail(&self, phase: Phase, summary: &str, error: &anyhow::Error) -> anyhow::Error {
        // A cancel is not a failure to show.
        if self.cancel.check().is_err() {
            return anyhow::anyhow!("Cancelled.");
        }
        let detail = format!("{error:#}");
        let text = if detail.is_empty() || detail == summary {
            summary.to_owned()
        } else {
            format!("{summary}\n{detail}")
        };
        LocalBuildError {
            phase,
            pr: self.pr,
            link: self.link.to_owned(),
            text,
        }
        .into()
    }
}

/// What shows the player a step: its text and, when it is known, how far it is.
type Notify<'a> = dyn FnMut(&str, Option<f32>) + 'a;

/// The network, the player's cancel and what they are shown, for build-tools.
struct Host<'a> {
    cancel: &'a Cancel,
    notify: RefCell<&'a mut Notify<'a>>,
    bar: RefCell<Bar>,
}

impl Host<'_> {
    fn step(&self, n: u8, text: &str, f: Option<f32>) {
        let at = self.bar.borrow_mut().at(n, f);
        (self.notify.borrow_mut())(&format!("{text} (step {n} of 4)"), at);
    }
}

impl build_tools::Host for Host<'_> {
    fn get(
        &self,
        url: &str,
        to: &Path,
        most: u64,
        so_far: &dyn Fn(u64),
    ) -> std::result::Result<(), String> {
        let get = || -> Result<()> {
            let mut from = crate::update::open(url)?.into_reader();
            let mut out = fs::File::create(to)?;
            let mut buffer = vec![0u8; 256 << 10];
            let mut done = 0u64;
            loop {
                self.cancel.check()?;
                let n = from
                    .read(&mut buffer)
                    .context("The download was interrupted.")?;
                if n == 0 {
                    return Ok(());
                }
                done += n as u64;
                ensure!(done <= most, "The download is larger than expected.");
                out.write_all(&buffer[..n])?;
                so_far(done);
            }
        };
        get().map_err(|e| format!("{e:#}"))
    }

    fn say(&self, what: &str, done: f64) {
        self.step(2, &format!("{what}…"), Some(done as f32));
    }

    fn go_on(&self) -> std::result::Result<(), String> {
        self.cancel.check().map_err(|e| e.to_string())
    }
}

/// Build the version `tag` of the source `input` into `folder`: its program's path. `pr` and `link` only word an
/// error. `notify` is told what is happening, as the other steps of an install are.
#[allow(
    clippy::too_many_arguments,
    reason = "one build's places and callbacks, each its own"
)]
pub(super) fn install(
    ctx: &Context,
    input: &Input<'_>,
    tag: &str,
    pr: Option<u64>,
    link: &str,
    folder: &Path,
    cancel: &Cancel,
    notify: &mut dyn FnMut(&str, Option<f32>),
) -> Result<PathBuf> {
    let of = Of { pr, link, cancel };
    let commit = input.commit().to_ascii_lowercase();
    ensure!(source::is_commit(&commit), "Invalid commit ID.");
    // (everything is the builder's own place for it: its `from-source` finds it ready)
    let at = ctx.cache.join("from-source");
    fs::create_dir_all(&at).with_context(|| format!("Could not create {}.", at.display()))?;
    let _lease = lease(&at.join("launcher.lock"), cancel, notify)
        .map_err(|e| of.fail(Phase::Builder, BUSY, &e))?;
    // (the folder is the builder's: its own lock is held while it is changed here, and let go for that builder's run)
    let building = lease(&at.join(cache::LOCK), cancel, notify)
        .map_err(|e| of.fail(Phase::Builder, BUSY, &e))?;
    let host = Host {
        cancel,
        notify: RefCell::new(notify),
        bar: RefCell::default(),
    };
    let began = std::time::Instant::now();
    let mut lap = std::time::Instant::now();
    let mut took = |what: &str| {
        eprintln!("local build: {what}: {:.1} s", lap.elapsed().as_secs_f64());
        lap = std::time::Instant::now();
    };

    // ---- 1: the source ----
    host.step(1, "Getting this version's source…", None);
    let src = at.join("src");
    let (archive, sha256) = place(&at, &src, input, &commit, &host)
        .map_err(|e| of.fail(Phase::Source, "This version's source could not be got.", &e))?;
    took("the source");
    let protocol = protocol(&src);
    if protocol > PROTOCOL {
        return Err(of.fail(
            Phase::New,
            "This commit is newer than this launcher: update the launcher to build it.",
            &anyhow!("This commit's builder speaks protocol {protocol}; this launcher speaks protocol {PROTOCOL}."),
        ));
    }
    let old = if protocol < PROTOCOL {
        Some(format!(
            "its builder speaks protocol {protocol}; this launcher speaks protocol {PROTOCOL}"
        ))
    } else {
        source::too_old(&src)
    };
    if let Some(why) = old {
        return Err(of.fail(
            Phase::Old,
            "This commit is too old to build: update it, or pick a newer one.",
            &anyhow!("Commit {}: {why}.", &commit[..8]),
        ));
    }
    let lock = lock::load(&src.join("tools.lock")).map_err(|e| {
        of.fail(
            Phase::New,
            "This launcher can't read what this commit pins: update the launcher, or pick another commit.",
            &anyhow!(e),
        )
    })?;

    // ---- 2: the tools ----
    host.step(2, "Preparing the toolchain this commit pins…", None);
    let (toolchain, in_use, got) = provision(&at, &lock, &host).map_err(|e| {
        of.fail(
            Phase::Tools,
            "The toolchain this commit pins could not be got.",
            &e,
        )
    })?;
    took(&format!("the toolchain ({} MB downloaded)", got >> 20));
    // (never what this build uses; the target folder goes when the cap asks, before it is compiled into)
    let mut keep: Vec<&Path> = in_use.iter().map(PathBuf::as_path).collect();
    let builder = at.join("builders").join(&commit);
    keep.extend([&*src, &*archive, &*toolchain.home, &*builder]);
    host.step(2, "Making room in the build's cache…", None);
    trim(&at, cache::CAP, &keep, true);

    // ---- 3: that source's own builder ----
    host.step(3, "Compiling this commit's own builder…", None);
    fetch(&toolchain, &at, &src, &commit, &sha256, &host).map_err(|e| {
        of.fail(
            Phase::Tools,
            "The crates this commit pins could not be got.",
            &e,
        )
    })?;
    let builder = compile(&toolchain, &at, &src, &commit, &sha256, &host).map_err(|e| {
        of.fail(
            Phase::Builder,
            "This commit's builder did not compile on this PC.",
            &e,
        )
    })?;
    took("the commit's builder");
    cancel.check()?;
    let info = builder_cli::info(ctx, &builder, Duration::from_secs(60), cancel)
        .map_err(|e| of.fail(Phase::Builder, "This commit's builder would not run.", &e))?;
    if builder_cli::info_protocol(&info) != Some(PROTOCOL) {
        return Err(of.fail(
            Phase::Old,
            "This commit is too old to build: update it, or pick a newer one.",
            &anyhow!(
                "Its builder says protocol {:?}.",
                builder_cli::info_protocol(&info)
            ),
        ));
    }

    // ---- 4: the version, by that builder ----
    drop(building);
    host.step(4, "Building with this commit's builder…", None);
    let command = builder_cli::invoke(
        ctx,
        &builder,
        Invoke::FromSource {
            archive: &archive,
            commit: &commit,
            out: folder,
            name: tag,
        },
    )?;
    let _stay_awake = super::awake::BuildInhibitor::acquire();
    let done = run(command, "from_source", cancel, &mut |t, f| {
        host.step(4, t, f)
    })
    .and_then(|ended| ended.require("Building the version from source"))
    .and_then(|done| {
        ensure!(
            done["commit"]
                .as_str()
                .is_some_and(|c| c.eq_ignore_ascii_case(&commit)),
            "The source build did not produce the selected version."
        );
        took("from-source");
        eprintln!(
            "local build: all of it: {:.1} s",
            began.elapsed().as_secs_f64()
        );
        finish(folder, &done)
    });
    if done.is_err() {
        // (so the folder is as it was: what the builder put there under its own names)
        for name in ["Longshot", "Longshot.new", "Longshot.exe.new"] {
            let _ = fs::remove_file(folder.join(name));
        }
    }
    // (the cap again, now that the build has added its target folder and its pack's work: the cache stays under it
    // between builds, not only before one compiles; skipped while another build holds the folder)
    trim(&at, cache::CAP, &keep, false);
    done
}

/// The build's cache folder `at` kept to `cap` ([`cache::prune`]), never what `keep` names. Holding the builder's lock
/// already (`held`, before the compile), or taking it only when it is free: true when it pruned.
fn trim(at: &Path, cap: u64, keep: &[&Path], held: bool) -> bool {
    let lease = if held {
        None
    } else {
        let Ok(file) = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(at.join(cache::LOCK))
        else {
            return false;
        };
        if file.try_lock().is_err() {
            eprintln!("local build: the cache is in use: not trimmed now");
            return false;
        }
        Some(home::FileLease(file))
    };
    for (path, bytes) in cache::prune(at, cap, keep) {
        eprintln!(
            "local build: {} let go ({} MB)",
            path.display(),
            bytes >> 20
        );
    }
    drop(lease);
    true
}

/// One bar for all four steps: each has its usual share of the time, and the bar never goes back. A step that can't
/// tell how far it is holds it; before anything is known it only moves (`None`).
#[derive(Default)]
struct Bar(f32);

impl Bar {
    /// Where each step ends: the source, the toolchain and the shaders, the builder, the version.
    const ENDS: [f32; 5] = [0.0, 0.03, 0.15, 0.5, 1.0];

    fn at(&mut self, step: u8, fraction: Option<f32>) -> Option<f32> {
        let step = usize::from(step).clamp(1, 4);
        let (from, to) = (Self::ENDS[step - 1], Self::ENDS[step]);
        self.0 = self
            .0
            .max(from + (to - from) * fraction.unwrap_or(0.0).clamp(0.0, 1.0));
        (self.0 > 0.0).then_some(self.0)
    }
}

/// A build that could not begin: another one has the folder, or it could not be written.
const BUSY: &str = "The build's folder could not be used.";

/// One local build per cache: a second launcher, or a second profile, waits for the first.
fn lease(
    path: &Path,
    cancel: &Cancel,
    notify: &mut dyn FnMut(&str, Option<f32>),
) -> Result<home::FileLease> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    loop {
        cancel.check()?;
        match file.try_lock() {
            Ok(()) => return Ok(home::FileLease(file)),
            Err(fs::TryLockError::WouldBlock) => {
                notify("Waiting for another build of a pull request…", None);
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

/// The commit's source in `src`, unpacked from its archive: the archive's path and SHA-256.
fn place(
    at: &Path,
    src: &Path,
    input: &Input<'_>,
    commit: &str,
    host: &Host<'_>,
) -> Result<(PathBuf, String)> {
    let archive = match input {
        Input::Archive { path, .. } => path.to_path_buf(),
        Input::Commit(_) => {
            let to = at.join("archives").join(format!("{commit}.tar.gz"));
            if !to.is_file() {
                host.step(1, "Downloading this version's source…", None);
                let url =
                    source::archive_url(source::REPOSITORY, commit).map_err(anyhow::Error::msg)?;
                fs::create_dir_all(at.join("archives"))?;
                let part = to.with_extension("part");
                build_tools::Host::get(host, &url, &part, source::MAX_ARCHIVE, &|_| {})
                    .map_err(|e| anyhow!("{url} could not be downloaded. {e}"))?;
                fs::rename(&part, &to)?;
            }
            cache::mark_used(&to);
            to
        }
    };
    let (sha256, _) = build_tools::archive::sha256_file(&archive)
        .map_err(|e| anyhow!("The source archive could not be read. {e}"))?;
    host.step(1, "Unpacking this version's source…", None);
    source::place(&archive, &sha256, Some(commit), src, host).map_err(|e| {
        // (one that is not the commit's is not kept for the next try; a build that was stopped keeps it)
        if matches!(input, Input::Commit(_)) && host.cancel.check().is_ok() {
            let _ = fs::remove_file(&archive);
        }
        anyhow!(e)
    })?;
    Ok((archive, sha256))
}

/// The tools the source's tools.lock pins for this system, installed: the toolchain they make, their folders, and the
/// bytes downloaded now.
fn provision(
    at: &Path,
    all: &[lock::Tool],
    host: &Host<'_>,
) -> Result<(cargo::Toolchain, Vec<PathBuf>, u64)> {
    let mine: Vec<&lock::Tool> = all
        .iter()
        .filter(|t| t.system == build_tools::SYSTEM)
        .collect();
    let got = tools::ensure(&at.join("tools"), &mine, host).map_err(anyhow::Error::msg)?;
    let toolchain = cargo::Toolchain::of(&got, at).map_err(anyhow::Error::msg)?;
    Ok((toolchain, got.dirs.into_values().collect(), got.downloaded))
}

/// The crates the source's Cargo.lock pins, in the build's own cargo home (nothing to do for a builder kept).
fn fetch(
    toolchain: &cargo::Toolchain,
    at: &Path,
    src: &Path,
    commit: &str,
    archive: &str,
    host: &Host<'_>,
) -> Result<()> {
    if cargo::kept(at, commit, archive, &toolchain.key).is_some() {
        return Ok(());
    }
    host.step(3, "Downloading the builder's crates…", None);
    let ended = exec::run(toolchain.fetch(src), host.cancel, |_| {})?;
    ensure!(
        ended.status.success(),
        "The crates the source's Cargo.lock pins could not be downloaded from crates.io ({}). The end of what cargo \
         said:\n{}",
        ended.status,
        ended.tail
    );
    Ok(())
}

/// The source's builder, compiled (or kept from the commit's earlier compile).
fn compile(
    toolchain: &cargo::Toolchain,
    at: &Path,
    src: &Path,
    commit: &str,
    archive: &str,
    host: &Host<'_>,
) -> Result<PathBuf> {
    if let Some(exe) = cargo::kept(at, commit, archive, &toolchain.key) {
        host.step(3, "This commit's builder is compiled already.", Some(1.0));
        return Ok(exe);
    }
    let target = at.join("target");
    fs::create_dir_all(&target)?;
    cache::mark_used(&target);
    let (mut command, program) = toolchain.builder(src, jobs(), &target);
    exec::count(&mut command);
    host.step(3, "Compiling the builder…", Some(0.0));
    let ended = exec::run_counted(
        command,
        host.cancel,
        |_| {},
        |done, all| {
            host.step(
                3,
                &format!("Compiling the builder ({done}/{all} crates)…"),
                Some((done as f32 / all.max(1) as f32).min(0.99)),
            );
        },
    )?;
    ensure!(
        ended.status.success() && program.is_file(),
        "The source's longshot-builder did not compile on this PC: a fault of the source, or of this PC's build ({}). \
         The end of what cargo said:\n{}",
        ended.status,
        ended.tail
    );
    cargo::keep(at, commit, archive, &toolchain.key, &program).map_err(anyhow::Error::msg)
}

/// Jobs for cargo: the CPUs, as many as the memory free holds.
fn jobs() -> usize {
    let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
    let Ok(mut system) = sysinfo::System::new() else {
        return cpus;
    };
    system.refresh_memory();
    let held = (system.available_memory() >> 20) / cargo::COMPILER_MB;
    cpus.min((held as usize).max(1))
}

/// The protocol the source's builder speaks (`pub const PROTOCOL: u32 = <n>;` of its info.rs); 0 when it says none.
fn protocol(src: &Path) -> u64 {
    fs::read_to_string(src.join("builder/crates/longshot-builder/src/info.rs"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                l.trim()
                    .strip_prefix("pub const PROTOCOL: u32 = ")?
                    .strip_suffix(';')?
                    .trim()
                    .parse()
                    .ok()
            })
        })
        .unwrap_or(0)
}

/// The version's program as the launcher names it: the builder makes `Longshot` on Linux, where the launcher runs
/// `Longshot.x86_64`.
fn finish(folder: &Path, done: &serde_json::Value) -> Result<PathBuf> {
    let exe = folder.join(executable());
    if exe.is_file() {
        return Ok(exe);
    }
    let made = done["program"]
        .as_str()
        .map(PathBuf::from)
        .filter(|p| p.parent() == Some(folder) || p.parent().is_none());
    let made = made.unwrap_or_else(|| {
        folder.join(if cfg!(windows) {
            "Longshot.exe"
        } else {
            "Longshot"
        })
    });
    ensure!(
        made.is_file(),
        "The source build made no program in {}.",
        folder.display()
    );
    fs::rename(&made, &exe)
        .with_context(|| format!("Could not name the program {}.", executable()))?;
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_is_trimmed_after_a_build_only_when_no_build_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("from-source");
        for (folder, bytes) in [
            ("target", 3000),
            ("builders/aaaa", 2000),
            ("builders/bbbb", 1000),
        ] {
            fs::create_dir_all(at.join(folder)).unwrap();
            fs::write(at.join(folder).join("x"), vec![0u8; bytes]).unwrap();
        }
        let kept = at.join("builders/bbbb");
        // (another build holds the folder: nothing goes)
        let other = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(at.join(cache::LOCK))
            .unwrap();
        other.lock().unwrap();
        assert!(!trim(&at, 1500, &[&kept], false));
        assert!(at.join("target").is_dir() && at.join("builders/aaaa").is_dir());
        other.unlock().unwrap();
        // (free: under the cap again, what this build uses kept)
        assert!(trim(&at, 1500, &[&kept], false));
        assert!(!at.join("target").exists() && !at.join("builders/aaaa").exists());
        assert!(kept.join("x").is_file());
    }

    #[test]
    fn the_bar_of_a_local_build_only_moves_on() {
        let mut bar = Bar::default();
        assert_eq!(bar.at(1, None), None, "nothing known yet");
        let half = bar.at(1, Some(0.5)).unwrap();
        assert_eq!(bar.at(1, None), Some(half), "held");
        assert_eq!(bar.at(2, Some(0.0)), Some(0.03));
        assert_eq!(bar.at(2, Some(1.0)), Some(0.15));
        assert_eq!(
            bar.at(2, Some(0.2)),
            Some(0.15),
            "a step's second part does not go back"
        );
        assert_eq!(bar.at(3, Some(0.0)), Some(0.15));
        assert_eq!(bar.at(4, None), Some(0.5), "a step skipped");
        assert_eq!(bar.at(4, Some(1.0)), Some(1.0));
    }

    #[test]
    fn a_problem_is_worded_for_a_pull_request_or_for_this_version() {
        let error = |phase, pr| LocalBuildError {
            phase,
            pr,
            link: String::new(),
            text: "x".into(),
        };
        assert_eq!(error(Phase::Source, Some(7)).problem_kind(), "source");
        assert_eq!(
            error(Phase::Builder, None).problem_kind(),
            "version-builder"
        );
        assert_eq!(error(Phase::Old, None).problem_kind(), "version-old");
        assert_eq!(error(Phase::Tools, Some(1)).problem_kind(), "tools");
        assert_eq!(error(Phase::New, Some(1)).problem_kind(), "new");
    }

    #[test]
    fn a_failure_keeps_its_summary_first_and_its_log_after() {
        let cancel = Cancel::default();
        let of = Of {
            pr: Some(3),
            link: "https://x",
            cancel: &cancel,
        };
        let e = of.fail(
            Phase::Builder,
            "Did not compile.",
            &anyhow::anyhow!("cargo said\nerror[E0432]"),
        );
        let e = e.downcast_ref::<LocalBuildError>().unwrap();
        assert_eq!(e.text, "Did not compile.\ncargo said\nerror[E0432]");
        assert_eq!(e.link, "https://x");
        cancel.request();
        let cancelled = of.fail(
            Phase::Source,
            "x",
            &anyhow::anyhow!("the download stopped: Cancelled."),
        );
        assert!(
            cancelled.downcast_ref::<LocalBuildError>().is_none(),
            "a cancel is not shown"
        );
    }

    #[test]
    fn the_program_is_named_as_the_launcher_runs_it() {
        let d = tempfile::tempdir().unwrap();
        let made = d.path().join(if cfg!(windows) {
            "Longshot.exe"
        } else {
            "Longshot"
        });
        fs::write(&made, b"program").unwrap();
        let done = serde_json::json!({"program": made.display().to_string()});
        let exe = finish(d.path(), &done).unwrap();
        assert_eq!(exe, d.path().join(executable()));
        assert_eq!(fs::read(&exe).unwrap(), b"program");
        assert!(finish(&d.path().join("none"), &done).is_err());
    }

    #[test]
    fn the_protocol_is_read_from_the_source() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(protocol(d.path()), 0);
        let info = d.path().join("builder/crates/longshot-builder/src/info.rs");
        fs::create_dir_all(info.parent().unwrap()).unwrap();
        fs::write(&info, "//! x\npub const PROTOCOL: u32 = 2;\n").unwrap();
        assert_eq!(protocol(d.path()), 2);
    }

    #[test]
    fn a_second_build_waits_for_the_first_until_it_ends_or_is_stopped() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("launcher.lock");
        let cancel = Cancel::default();
        let first = lease(&path, &cancel, &mut |_, _| {}).unwrap();
        let mut waited = 0;
        let stopped = lease(&path, &cancel, &mut |_, _| {
            waited += 1;
            cancel.request();
        });
        assert!(stopped.is_err() && waited == 1);
        drop(first);
        lease(&path, &Cancel::default(), &mut |_, _| {}).unwrap();
    }

    /// A commit's archive that is not that commit's is refused, and not kept for the next try; one a caller made is left.
    #[test]
    fn a_source_is_taken_only_when_its_archive_names_its_commit() {
        let d = tempfile::tempdir().unwrap();
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let mut gz = Vec::new();
        {
            let enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::fast());
            let mut b = tar::Builder::new(enc);
            let body = format!("comment={commit}\n");
            let record = format!("{} {body}", body.len() + 3);
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::XGlobalHeader);
            h.set_size(record.len() as u64);
            h.set_path("pax_global_header").unwrap();
            h.set_cksum();
            b.append(&h, record.as_bytes()).unwrap();
            let mut h = tar::Header::new_gnu();
            h.set_size(2);
            h.set_mode(0o644);
            h.set_path("longshot/Cargo.toml").unwrap();
            h.set_cksum();
            b.append(&h, &b"[]"[..]).unwrap();
            b.into_inner().unwrap().finish().unwrap();
        }
        let cancel = Cancel::default();
        let mut notify = |_: &str, _: Option<f32>| {};
        let host = Host {
            cancel: &cancel,
            notify: RefCell::new(&mut notify),
            bar: RefCell::default(),
        };
        let src = d.path().join("src");
        let given = d.path().join("stack.tar.gz");
        fs::write(&given, &gz).unwrap();
        let archive = |commit| Input::Archive {
            path: &given,
            commit,
        };
        assert_eq!(
            place(d.path(), &src, &archive(commit), commit, &host)
                .unwrap()
                .0,
            given
        );
        assert_eq!(fs::read(src.join("Cargo.toml")).unwrap(), b"[]");
        let other = "f".repeat(40);
        assert!(place(d.path(), &src, &archive(&other), &other, &host).is_err());
        assert!(given.is_file());
        let kept = d.path().join("archives").join(format!("{other}.tar.gz"));
        fs::create_dir_all(kept.parent().unwrap()).unwrap();
        fs::write(&kept, &gz).unwrap();
        assert!(place(d.path(), &src, &Input::Commit(&other), &other, &host).is_err());
        assert!(!kept.exists());
        assert_eq!(
            source::too_old(&src).as_deref(),
            Some("Cargo.lock is not in it"),
            "the refusal's reason"
        );
    }

    /// The whole build on this PC, for a real commit's archive: `LONGSHOT_LB_E2E_ARCHIVE=<file.tar.gz>
    /// LONGSHOT_LB_E2E_COMMIT=<40 hex> LONGSHOT_LB_E2E_CACHE=<folder> cargo test e2e_source_build -- --ignored --nocapture`:
    /// the source, its tools, its builder's compile and that builder's own `from-source`, to a finished version whose
    /// `info` answers. Each step's time is printed; run again, the warm ones are. An archive of tools.lock's that is not
    /// in the store yet is taken from `<cache>/longshot-builder/from-source/tools/downloads/<sha256><.tar.zst>`, where the
    /// installer keeps a download it was stopped after.
    #[test]
    #[ignore = "downloads and compiles for minutes: LONGSHOT_LB_E2E_ARCHIVE, _COMMIT and _CACHE"]
    fn e2e_source_build() {
        let var = |n: &str| std::env::var(format!("LONGSHOT_LB_E2E_{n}")).ok();
        let (Some(archive), Some(commit), Some(cache)) =
            (var("ARCHIVE"), var("COMMIT"), var("CACHE"))
        else {
            return;
        };
        let cache = PathBuf::from(cache);
        let home = cache.join("home");
        let profile = home.join("profiles").join("default");
        fs::create_dir_all(&profile).unwrap();
        let ctx = Context {
            home: home.clone(),
            cache: cache.join("longshot-builder"),
            profile,
            settings: serde_json::json!({}),
        };
        let folder = cache.join("version");
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let cancel = Cancel::default();
        let started = std::time::Instant::now();
        let mut last = String::new();
        let exe = install(
            &ctx,
            &Input::Archive {
                path: Path::new(&archive),
                commit: &commit,
            },
            "pr-1-e2e",
            Some(1),
            "https://example.invalid/",
            &folder,
            &cancel,
            &mut |text, _| {
                if text != last {
                    eprintln!("[{:>6.1} s] {text}", started.elapsed().as_secs_f64());
                    last = text.to_owned();
                }
            },
        )
        .unwrap_or_else(|e| panic!("{e:#}"));
        let info = builder_cli::info(&ctx, &exe, Duration::from_secs(60), &cancel).unwrap();
        assert_eq!(builder_cli::info_protocol(&info), Some(PROTOCOL), "{info}");
        eprintln!(
            "[{:>6.1} s] {} answers: {info}",
            started.elapsed().as_secs_f64(),
            exe.display()
        );
    }
}
