//! The game's language a profile plays in: `game_language` in the profile's settings, the game's own settings file
//! (`settings.ini`, or `settings/settings.toml` for a game that keeps its settings in a folder: [`super::settings_file`]),
//! which the game's Insert menu writes too and an update or a rebuild never does. The game reads it over the build's
//! language.txt (host/nn_applet.c), so the language stays the player's whatever a build was made in. A builder whose game
//! has the `game_language` feature writes no language.txt: it puts the line in the profile's settings at the end of a
//! build when they have none, so every profile it builds has one. A build by an older builder keeps its language in its
//! language.txt, which an older game reads alone.
use super::profiles::with_edit_lock;
use super::settings_file as file;
pub(crate) use super::settings_file::Form;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// A language code as the game spells it, in any case, when the game has it, or a game language's id as a mod of the
/// profile adds it (`crate::game::languages`) (the first word of `text`).
pub(crate) fn code(text: &str) -> Option<String> {
    crate::game::languages::known(text)
}

/// The language the player chose for this profile, as its game (`form`) reads it at its next start: the settings' last
/// `game_language`, when it names a language the game has.
pub(crate) fn chosen(profile: &Path, form: Form) -> Option<String> {
    let c = file::current(profile, form).ok()?;
    file::language(&c.path, c.text.as_deref()?)
        .as_deref()
        .and_then(code)
}

/// The profile's language set to `language`: its settings' `game_language`, the other settings kept as they are. The
/// game reads it at its next start. `idle` says no game plays the profile (a game writes its settings back over a change
/// when it saves them): it is asked under the profile's edit lock, which longshot-builder's play also takes before it
/// starts the game, so no play starts between the check and the write.
pub(crate) fn choose(
    profile: &Path,
    form: Form,
    language: &str,
    idle: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let language = code(language).context("Choose one of the game's languages.")?;
    with_edit_lock(profile, || {
        idle()?;
        write(profile, form, &language)
    })
}

/// What [`seed`] did with a profile's settings.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Seeded {
    /// They have a language already (the player's choice): left as they are.
    Had,
    /// The language was put in the file at the path; that file's text before it (`None`: there was no file), for
    /// [`unseed`].
    Put(PathBuf, Option<String>),
}

/// The profile's language set to `language` when its settings have none, as the builder does at the end of a build: for a
/// build the launcher makes without the builder (a copy of an identical one). A choice there is left as it is. `idle` says
/// no game plays the profile, as [`choose`] asks it: while one does (it would write its settings back over the line) its
/// error is returned, and the settings are as they were. Called with the profile's edit lock held (`with_edit_lock`), kept
/// until what the language was set for is in place or [`unseed`] has put the settings back, so no other edit of the
/// profile, nor the start of its game, comes between.
pub(crate) fn seed(
    profile: &Path,
    form: Form,
    language: &str,
    idle: impl FnOnce() -> Result<()>,
) -> Result<Seeded> {
    let language = code(language).context("Choose one of the game's languages.")?;
    let c = file::current(profile, form)?;
    if c.text
        .as_deref()
        .is_some_and(|text| file::has_language(&c.path, text))
    {
        return Ok(Seeded::Had);
    }
    idle()?;
    let text = file::with_language(&c.path, c.text.as_deref().unwrap_or(""), &language);
    file::write(&c.path, &text)?;
    Ok(Seeded::Put(c.path, c.own))
}

/// A [`seed`] undone: the settings file put back to its text before it (`None`: no file), when what was built for it
/// could not be put in place. Called under the same edit lock as the seed, so nothing written since is lost.
pub(crate) fn unseed(path: &Path, before: Option<String>) -> Result<()> {
    file::restore(path, before)
}

/// After a build in `language` for this profile, its choice kept in step: a profile that has one takes the build's (the
/// update's or rebuild's Game language is the same setting). A profile with none is left to the build's language.txt, so a
/// game from before game_language= sees no settings file it did not write. Called with the profile's edit lock held, and
/// only for a build of the profile's own version (`form`, its game's). While a game plays the profile (`idle` fails) its
/// choice is left as it is: the game would write it back. Whether the choice changed.
pub(crate) fn follow_build(
    profile: &Path,
    form: Form,
    language: &str,
    idle: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let (Some(old), Some(new)) = (chosen(profile, form), code(language)) else {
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
    write(profile, form, &new)?;
    Ok(true)
}

fn write(profile: &Path, form: Form, language: &str) -> Result<()> {
    let c = file::current(profile, form)?;
    let text = file::with_language(&c.path, c.text.as_deref().unwrap_or(""), language);
    file::write(&c.path, &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SETTINGS: &str = "settings.ini";

    #[test]
    fn the_profile_keeps_its_game_language_in_its_settings() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let settings = profile.join(SETTINGS);
        let ini = Form::Ini;
        assert_eq!(chosen(profile, ini), None);
        let idle = || Ok(());
        // (no settings yet: a build's language stays the build's)
        assert!(!follow_build(profile, ini, "zh-Hans", idle)?);
        assert!(!settings.exists());
        choose(profile, ini, "zh-hans", idle)?;
        assert_eq!(fs::read_to_string(&settings)?, "game_language=zh-Hans\n");
        assert_eq!(chosen(profile, ini).as_deref(), Some("zh-Hans"));
        // (the game's own lines kept, the old choice replaced, once)
        fs::write(&settings, "fps=60\r\ngame_language=ja\nvsync=1")?;
        assert_eq!(chosen(profile, ini).as_deref(), Some("ja"));
        choose(profile, ini, "zh-Hant", idle)?;
        assert_eq!(
            fs::read_to_string(&settings)?,
            "fps=60\nvsync=1\ngame_language=zh-Hant\n"
        );
        // (a game playing the profile: nothing written, by the Profiles row or a build)
        let playing = || anyhow::bail!("Close the game first.");
        assert!(choose(profile, ini, "ja", playing).is_err());
        assert!(!follow_build(profile, ini, "ja", playing)?);
        assert_eq!(chosen(profile, ini).as_deref(), Some("zh-Hant"));
        // (an update in another language: the choice follows it)
        assert!(follow_build(profile, ini, "zh-Hans", idle)?);
        assert_eq!(chosen(profile, ini).as_deref(), Some("zh-Hans"));
        // (a seed only where there is no line: a choice, and even a line the game does not know, is the player's)
        assert_eq!(seed(profile, ini, "ja", idle)?, Seeded::Had);
        assert_eq!(chosen(profile, ini).as_deref(), Some("zh-Hans"));
        let fresh = tempfile::tempdir()?;
        let fresh_settings = fresh.path().join(SETTINGS);
        // (a game playing the profile: an error, and its settings as they were)
        assert!(seed(fresh.path(), ini, "fr", playing).is_err());
        assert!(!fresh_settings.exists());
        // (put, then undone: no file again; and over a file of the game's own lines, which come back as they were)
        assert_eq!(
            seed(fresh.path(), ini, "fr", idle)?,
            Seeded::Put(fresh_settings.clone(), None)
        );
        unseed(&fresh_settings, None)?;
        assert!(!fresh_settings.exists());
        fs::write(&fresh_settings, "fps=60\n")?;
        let Seeded::Put(path, before) = seed(fresh.path(), ini, "fr", idle)? else {
            panic!("seeded")
        };
        assert_eq!(chosen(fresh.path(), ini).as_deref(), Some("fr"));
        unseed(&path, before)?;
        assert_eq!(fs::read_to_string(&fresh_settings)?, "fps=60\n");
        assert_eq!(
            seed(fresh.path(), ini, "fr", idle)?,
            Seeded::Put(fresh_settings.clone(), Some("fps=60\n".into()))
        );
        assert_eq!(
            fs::read_to_string(&fresh_settings)?,
            "fps=60\ngame_language=fr\n"
        );
        // (a line the game does not know is no choice)
        fs::write(&settings, "game_language=Chinese\n")?;
        assert_eq!(chosen(profile, ini), None);
        assert!(choose(profile, ini, "Chinese", idle).is_err());
        Ok(())
    }

    #[test]
    fn a_settings_folder_game_s_language_is_in_the_file_it_reads_next() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let profile = temp.path();
        let form = Form::Toml;
        let idle = || Ok(());
        let (top, old, toml) = (
            profile.join(SETTINGS),
            profile.join("settings/settings.ini"),
            profile.join("settings/settings.toml"),
        );
        // (before its first start: the profile's settings.ini from before, as the builder copies it into the folder, with
        // the choice; the old one left for an older game)
        fs::write(&top, "vsync=1\ngame_language=ja\n")?;
        assert_eq!(chosen(profile, form).as_deref(), Some("ja"));
        choose(profile, form, "fr", idle)?;
        assert_eq!(fs::read_to_string(&old)?, "vsync=1\ngame_language=fr\n");
        assert_eq!(fs::read_to_string(&top)?, "vsync=1\ngame_language=ja\n");
        assert!(!toml.exists());
        assert_eq!(chosen(profile, form).as_deref(), Some("fr"));
        assert_eq!(chosen(profile, Form::Ini).as_deref(), Some("ja"));
        // (once the game wrote settings.toml: only that, in its table, the rest as the game wrote it)
        let written = "# The game writes this file.\n\n[\"system/graphics\"]\nvsync = \"on\"\n\n[\"system/interface\"]\ngame_language = \"fr\"\n\n[lines]\npad_a = \"1,2\"\n";
        fs::write(&toml, written)?;
        choose(profile, form, "zh-hant", idle)?;
        assert_eq!(
            fs::read_to_string(&toml)?,
            written.replace("\"fr\"", "\"zh-Hant\"")
        );
        assert_eq!(fs::read_to_string(&old)?, "vsync=1\ngame_language=fr\n");
        assert!(follow_build(profile, form, "ko", idle)?);
        assert_eq!(chosen(profile, form).as_deref(), Some("ko"));
        assert_eq!(seed(profile, form, "ja", idle)?, Seeded::Had);
        // (a seed into a settings.toml with none, undone byte for byte)
        let bare = "[\"system/graphics\"]\nvsync = \"on\"\n";
        fs::write(&toml, bare)?;
        let Seeded::Put(path, before) = seed(profile, form, "ja", idle)? else {
            panic!("seeded")
        };
        assert_eq!(path, toml);
        assert_eq!(chosen(profile, form).as_deref(), Some("ja"));
        unseed(&path, before)?;
        assert_eq!(fs::read_to_string(&toml)?, bare);
        // (a seed into a new profile: the folder's old file made, then removed again)
        let fresh = tempfile::tempdir()?;
        let Seeded::Put(path, before) = seed(fresh.path(), form, "de", idle)? else {
            panic!("seeded")
        };
        assert_eq!(path, fresh.path().join("settings/settings.ini"));
        assert_eq!(fs::read_to_string(&path)?, "game_language=de\n");
        unseed(&path, before)?;
        assert!(!path.exists());
        Ok(())
    }
}
