//! The game's language a profile plays in: `game_language=` in the profile's settings.ini, the game's own settings file
//! (Longshot's host/options_path.c), which the game's Insert menu writes too and an update or a rebuild never does. The
//! game reads it over the build's language.txt (host/nn_applet.c), so the language stays the player's whatever a build was
//! made in. A builder whose game has the `game_language` feature writes no language.txt: it puts the line in the profile's
//! settings at the end of a build when they have none, so every profile it builds has one. A build by an older builder
//! keeps its language in its language.txt, which an older game reads alone.
use super::profiles::with_edit_lock;
use anyhow::{Context, Result};
use std::{fs, io::ErrorKind, io::Write, path::Path};

/// The game's settings file in a profile (launcher_profile::SETTINGS in Longshot's builder).
const SETTINGS: &str = "settings.ini";
const KEY: &str = "game_language=";

/// A language code as the game spells it, in any case, when the game has it, or a game language's id as a mod of the
/// profile adds it (`crate::game::languages`) (the first word of `text`).
pub(crate) fn code(text: &str) -> Option<String> {
    crate::game::languages::known(text)
}

/// The language the player chose for this profile, as the game reads it: the settings' last `game_language=` line, when it
/// names a language the game has.
pub(crate) fn chosen(profile: &Path) -> Option<String> {
    let text = fs::read_to_string(profile.join(SETTINGS)).ok()?;
    text.lines()
        .filter_map(|line| line.strip_prefix(KEY))
        .next_back()
        .and_then(code)
}

/// The profile's language set to `language`: its settings' `game_language=`, the other settings kept as they are. The game
/// reads it at its next start. `idle` says no game plays the profile (a game writes its settings back over a change when it
/// saves them): it is asked under the profile's edit lock, which longshot-builder's play also takes before it starts the
/// game, so no play starts between the check and the write.
pub(crate) fn choose(
    profile: &Path,
    language: &str,
    idle: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let language = code(language).context("Choose one of the game's languages.")?;
    with_edit_lock(profile, || {
        idle()?;
        write(profile, &language)
    })
}

/// What [`seed`] did with a profile's settings.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Seeded {
    /// They have a language already (the player's choice): left as they are.
    Had,
    /// The language was put there; the settings' text before it (`None`: there was no file), for [`unseed`].
    Put(Option<String>),
}

/// The profile's language set to `language` when its settings have none, as the builder does at the end of a build: for a
/// build the launcher makes without the builder (a copy of an identical one). A choice there is left as it is. `idle` says
/// no game plays the profile, as [`choose`] asks it: while one does (it would write its settings back over the line) its
/// error is returned, and the settings are as they were. Called with the profile's edit lock held (`with_edit_lock`), kept
/// until what the language was set for is in place or [`unseed`] has put the settings back, so no other edit of the
/// profile, nor the start of its game, comes between.
pub(crate) fn seed(
    profile: &Path,
    language: &str,
    idle: impl FnOnce() -> Result<()>,
) -> Result<Seeded> {
    let language = code(language).context("Choose one of the game's languages.")?;
    let path = profile.join(SETTINGS);
    let before = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    if before
        .as_deref()
        .is_some_and(|text| text.lines().any(|line| line.starts_with(KEY)))
    {
        return Ok(Seeded::Had);
    }
    idle()?;
    write(profile, &language)?;
    Ok(Seeded::Put(before))
}

/// A [`seed`] undone: the profile's settings put back to their text before it (`None`: no file), when what was built for it
/// could not be put in place. Called under the same edit lock as the seed, so nothing written since is lost.
pub(crate) fn unseed(profile: &Path, before: Option<String>) -> Result<()> {
    let path = profile.join(SETTINGS);
    match before {
        Some(text) => crate::fsx::atomic_write(&path, None, true, |file| {
            Ok(file.write_all(text.as_bytes())?)
        }),
        None => match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        },
    }
}

/// After a build in `language` for this profile, its choice kept in step: a profile that has one takes the build's (the
/// update's or rebuild's Game language is the same setting). A profile with none is left to the build's language.txt, so a
/// game from before game_language= sees no settings file it did not write. Called with the profile's edit lock held, and
/// only for a build of the profile's own version. While a game plays the profile (`idle` fails) its choice is left as it
/// is: the game would write it back. Whether the choice changed.
pub(crate) fn follow_build(
    profile: &Path,
    language: &str,
    idle: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let (Some(old), Some(new)) = (chosen(profile), code(language)) else {
        return Ok(false);
    };
    // (a mod's language, which no build is in: a build in the game's language it is built on keeps it)
    if old == new || crate::game::languages::base_of(&old).as_deref() == Some(new.as_str()) {
        return Ok(false);
    }
    if let Err(error) = idle() {
        eprintln!("The profile's game language stays {old}: {error:#}");
        return Ok(false);
    }
    write(profile, &new)?;
    Ok(true)
}

fn write(profile: &Path, language: &str) -> Result<()> {
    let path = profile.join(SETTINGS);
    let old = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut text: String = old
        .lines()
        .filter(|line| !line.starts_with(KEY))
        .map(|line| format!("{line}\n"))
        .collect();
    text.push_str(&format!("{KEY}{language}\n"));
    crate::fsx::atomic_write(&path, None, true, |file| {
        Ok(file.write_all(text.as_bytes())?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_keeps_its_game_language_in_its_settings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let settings = profile.join(SETTINGS);
        assert_eq!(chosen(profile), None);
        let idle = || Ok(());
        // (no settings yet: a build's language stays the build's)
        assert!(!follow_build(profile, "zh-Hans", idle)?);
        assert!(!settings.exists());
        choose(profile, "zh-hans", idle)?;
        assert_eq!(fs::read_to_string(&settings)?, "game_language=zh-Hans\n");
        assert_eq!(chosen(profile).as_deref(), Some("zh-Hans"));
        // (the game's own lines kept, the old choice replaced, once)
        fs::write(&settings, "fps=60\r\ngame_language=ja\nvsync=1")?;
        assert_eq!(chosen(profile).as_deref(), Some("ja"));
        choose(profile, "zh-Hant", idle)?;
        assert_eq!(
            fs::read_to_string(&settings)?,
            "fps=60\nvsync=1\ngame_language=zh-Hant\n"
        );
        // (a game playing the profile: nothing written, by the Profiles row or a build)
        let playing = || anyhow::bail!("Close the game first.");
        assert!(choose(profile, "ja", playing).is_err());
        assert!(!follow_build(profile, "ja", playing)?);
        assert_eq!(chosen(profile).as_deref(), Some("zh-Hant"));
        // (an update in another language: the choice follows it)
        assert!(follow_build(profile, "zh-Hans", idle)?);
        assert_eq!(chosen(profile).as_deref(), Some("zh-Hans"));
        // (a seed only where there is no line: a choice, and even a line the game does not know, is the player's)
        assert_eq!(seed(profile, "ja", idle)?, Seeded::Had);
        assert_eq!(chosen(profile).as_deref(), Some("zh-Hans"));
        let fresh = tempfile::tempdir()?;
        // (a game playing the profile: an error, and its settings as they were)
        assert!(seed(fresh.path(), "fr", playing).is_err());
        assert!(!fresh.path().join(SETTINGS).exists());
        // (put, then undone: no file again; and over a file of the game's own lines, which come back as they were)
        assert_eq!(seed(fresh.path(), "fr", idle)?, Seeded::Put(None));
        unseed(fresh.path(), None)?;
        assert!(!fresh.path().join(SETTINGS).exists());
        fs::write(fresh.path().join(SETTINGS), "fps=60\n")?;
        let Seeded::Put(before) = seed(fresh.path(), "fr", idle)? else {
            panic!("seeded")
        };
        assert_eq!(chosen(fresh.path()).as_deref(), Some("fr"));
        unseed(fresh.path(), before)?;
        assert_eq!(fs::read_to_string(fresh.path().join(SETTINGS))?, "fps=60\n");
        assert_eq!(
            seed(fresh.path(), "fr", idle)?,
            Seeded::Put(Some("fps=60\n".into()))
        );
        assert_eq!(
            fs::read_to_string(fresh.path().join(SETTINGS))?,
            "fps=60\ngame_language=fr\n"
        );
        // (a line the game does not know is no choice)
        fs::write(&settings, "game_language=Chinese\n")?;
        assert_eq!(chosen(profile), None);
        assert!(choose(profile, "Chinese", idle).is_err());
        Ok(())
    }
}
