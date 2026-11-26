//! The Linux application-menu entry belongs to the launcher. Longshot's game
//! shortcut is a separate desktop entry with a different filename.
use crate::home;
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub struct Menu {
    entry: PathBuf,
    icon: PathBuf,
}

impl Menu {
    pub fn locate() -> Option<Self> {
        let data = home::system_data_folder().ok()?;
        Some(Self::in_directory(&data))
    }

    pub(crate) fn in_directory(data: &Path) -> Self {
        Self {
            entry: data.join("applications/longshot-launcher.desktop"),
            icon: data.join("icons/hicolor/512x512/apps/longshot-launcher.png"),
        }
    }

    pub fn installed_target(&self) -> Option<PathBuf> {
        let text = fs::read_to_string(&self.entry).ok()?;
        text.lines()
            .find_map(|line| line.strip_prefix("TryExec="))
            .map(PathBuf::from)
    }

    #[cfg(not(windows))]
    pub(crate) fn register_install(&self, program: &Path, prior_targets: &[&Path]) -> Result<()> {
        if self.entry.try_exists()? {
            let target = self.installed_target();
            ensure!(
                target
                    .as_deref()
                    .is_some_and(|p| p == program || prior_targets.contains(&p)),
                "The applications-menu entry points elsewhere. Remove or rename {} before installing.",
                home::display(&self.entry)
            );
        }
        self.install(program)
    }

    pub(crate) fn install(&self, appimage: &Path) -> Result<()> {
        let quoted = quote_desktop(appimage)?;
        let image = appimage.to_str().context("Invalid AppImage path")?;
        let icon = self.icon.to_str().context("Invalid icon path")?;
        ensure!(!icon.contains(['\n', '\r']), "Invalid icon path");
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Longshot Launcher\nComment=Install Longshot's builder, build the game from your own copy, and play\nExec={quoted}\nTryExec={image}\nIcon={icon}\nTerminal=false\nCategories=Game;\nStartupWMClass=longshot-launcher\n"
        );
        write(&self.icon, include_bytes!("../assets/longshot.png"), false)?;
        write(&self.entry, entry.as_bytes(), true)
    }

    fn remove(&self) -> Result<()> {
        for path in [&self.entry, &self.icon] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }
}

pub(crate) fn write(path: &Path, bytes: &[u8], _executable: bool) -> Result<()> {
    let dir = path.parent().context("No parent directory")?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(if _executable {
                0o744
            } else {
                0o644
            }))?;
    }
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub fn change(remove: bool) -> Result<()> {
    let menu = Menu::locate().context("Applications directory not found")?;
    if remove {
        menu.remove()
    } else {
        menu.install(
            &home::variable("APPIMAGE").context("Only the AppImage can be added to the menu.")?,
        )
    }
}

fn quote_desktop(path: &Path) -> Result<String> {
    let value = path
        .to_str()
        .context("The launcher path cannot be written in a desktop entry")?;
    ensure!(
        !value.contains(['\n', '\r']),
        "The launcher path contains a line break"
    );
    let mut quoted = String::from("\"");
    for c in value.chars() {
        match c {
            '"' | '$' | '`' => {
                quoted.push_str(r"\\");
                quoted.push(c);
            }
            '\\' => quoted.push_str(r"\\\\"),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    Ok(quoted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_launcher_entry_can_move_without_touching_the_game_shortcut() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let menu = Menu::in_directory(tmp.path());
        let game = tmp.path().join("applications/longshot.desktop");
        fs::create_dir_all(game.parent().unwrap())?;
        fs::write(&game, "game shortcut")?;
        let old = tmp.path().join("old.AppImage");
        let moved = tmp.path().join("new 100%.AppImage");
        menu.install(&old)?;
        assert_eq!(menu.installed_target(), Some(old));
        menu.install(&moved)?;
        assert_eq!(menu.installed_target(), Some(moved));
        assert!(fs::read_to_string(&menu.entry)?.contains("100%%.AppImage"));
        menu.remove()?;
        assert_eq!(fs::read_to_string(game)?, "game shortcut");
        assert!(!menu.icon.exists());
        Ok(())
    }
}
