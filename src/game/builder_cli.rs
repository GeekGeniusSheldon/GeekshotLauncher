//! The builder's command line, in one place. A new build, a rebuild and an update in
//! place all run the same `build` in the version's own folder; an update first
//! puts the new tools there with `fetch`. A later builder protocol changes these flags here.
use super::process::Context;
use anyhow::Result;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// What a `build` needs to know.
pub(super) struct Build<'a> {
    pub game: &'a Path,
    pub language: &'a str,
    pub upscalers: &'a [&'static str],
    pub prepare_shaders: bool,
    pub jobs: u32,
}

/// `build`, run by the builder in the version folder it belongs to. It builds the game
/// there, or brings the game already there up to date, keeping the player's files.
pub(super) fn build(ctx: &Context, exe: &Path, args: &Build) -> Result<Command> {
    let mut cmd = ctx.command(exe, false)?;
    cmd.arg("build")
        .arg("--profile")
        .arg(&ctx.profile)
        .arg("--game")
        .arg(args.game)
        .arg("--language")
        .arg(args.language);
    ctx.configure(&mut cmd)?;
    cmd.arg("--upscaler").arg(if args.upscalers.is_empty() {
        "none".to_string()
    } else {
        args.upscalers.join(",")
    });
    // The player accepted these vendors' terms before choosing their upscalers.
    let licenses: Vec<_> = args
        .upscalers
        .iter()
        .filter_map(|module| super::licenses::vendor(module))
        .collect();
    if !licenses.is_empty() {
        cmd.arg("--accept-licenses").arg(licenses.join(","));
    }
    if !args.prepare_shaders {
        cmd.arg("--no-prepare-shaders");
    }
    cmd.arg("--jobs").arg(args.jobs.to_string());
    if ctx.statistics() {
        cmd.arg("--send-build-statistics");
    }
    Ok(cmd)
}

/// `fetch`: an installed builder downloads and verifies another release's tools into `out`.
pub(super) fn fetch(
    ctx: &Context,
    exe: &Path,
    tag: &str,
    out: &Path,
    from: &[PathBuf],
) -> Result<Command> {
    let mut cmd = ctx.command(exe, false)?;
    cmd.arg("fetch").arg(tag).arg("--out").arg(out);
    for folder in from {
        cmd.arg("--from").arg(folder);
    }
    cmd.args(["--output", "json"]);
    Ok(cmd)
}

/// The language a version's game was built in, so a rebuild or update keeps it.
pub(super) fn built_language(folder: &Path) -> Option<String> {
    let build = folder.join("builds/default");
    [
        build.join("config/language.txt"),
        build.join("language.txt"),
    ]
    .iter()
    .filter(|path| crate::players::is_file(path))
    .find_map(|path| std::fs::read_to_string(path).ok())
    .map(|text| text.trim().to_owned())
    .filter(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rebuild_keeps_the_language_its_game_was_built_in() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let build = temp.path().join("builds/default");
        assert_eq!(built_language(temp.path()), None);
        std::fs::create_dir_all(build.join("config"))?;
        std::fs::write(build.join("language.txt"), "de\n")?;
        assert_eq!(built_language(temp.path()).as_deref(), Some("de"));
        std::fs::write(build.join("config/language.txt"), "fr\n")?;
        assert_eq!(built_language(temp.path()).as_deref(), Some("fr"));
        Ok(())
    }
}
