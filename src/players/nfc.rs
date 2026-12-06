use super::{disk, profiles};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
pub fn folder(home: &Path) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("LONGSHOT_NFC_DIR").filter(|s| !s.is_empty()) {
        let path = PathBuf::from(path);
        if path.is_absolute() {
            return Ok(path);
        }
        return Ok(crate::game::selected_build(home)?.join(path));
    }
    if crate::home::is_portable(home) {
        let legacy = home.join(".local/share/longshot/nfc");
        if cfg!(unix) && disk::is_dir(&legacy) {
            return Ok(legacy);
        }
        let own = home.join("nfc");
        // The stable launcher kept a portable copy's tags in the installed folder: copy them
        // once, so this copy's changes never touch the installed launcher's tags.
        if cfg!(windows)
            && !disk::is_file(&home.join(ADOPTED))
            && let Ok(installed) = profiles::data_root().map(|root| root.join("Longshot/nfc"))
            && disk::is_dir(&installed)
        {
            // One copy at a time. A failed copy must not stop play: it is tried again at the
            // next call, until every tag is there.
            let _one = ADOPTING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !disk::is_file(&home.join(ADOPTED))
                && let Err(error) = adopt(&installed, &own, &home.join(ADOPTED))
            {
                eprintln!("Longshot Launcher: copying the stable launcher's NFC tags: {error:#}");
            }
        }
        return Ok(own);
    }
    Ok(profiles::data_root()?.join(if cfg!(windows) {
        "Longshot/nfc"
    } else {
        "longshot/nfc"
    }))
}
static ADOPTING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A portable copy's mark that the stable launcher's NFC tags were all copied into its own folder.
const ADOPTED: &str = "nfc-from-stable.json";

/// Copies the tags in `from` (the game reads no subfolders) into `to`, beside any already
/// there: a tag of the same name in `to` is kept. Each tag appears whole; once all are there,
/// `done` marks the copy complete, so a copy that failed partway is finished later.
fn adopt(from: &Path, to: &Path, done: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for file in files(from, false)? {
        let Some(name) = file.file_name() else {
            continue;
        };
        let dest = to.join(name);
        if dest.exists() {
            continue;
        }
        let part = to.join(format!(".{}.part", name.to_string_lossy()));
        fs::copy(&file, &part).with_context(|| format!("copying {}", file.display()))?;
        if let Err(error) = crate::fsx::rename_new(&part, &dest) {
            let _ = fs::remove_file(&part);
            if !dest.exists() {
                return Err(error).with_context(|| format!("creating {}", dest.display()));
            }
        }
    }
    fs::write(done, b"{\"v\":1}\n").with_context(|| format!("writing {}", done.display()))
}

pub fn candidate(p: &Path) -> bool {
    !p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
        .starts_with("key_")
        && p.extension()
            .and_then(|s| s.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("bin") || e.eq_ignore_ascii_case("nfc"))
}
pub fn files(dir: &Path, recursive: bool) -> Result<Vec<PathBuf>> {
    let mut files = vec![];
    let mut dirs = vec![dir.to_owned()];
    while let Some(d) = dirs.pop() {
        if !disk::is_dir(&d) {
            continue;
        }
        for entry in fs::read_dir(d)? {
            let p = entry?.path();
            if recursive && disk::is_dir(&p) {
                dirs.push(p);
            } else if disk::is_file(&p) && candidate(&p) {
                files.push(p);
            }
        }
    }
    files.sort();
    Ok(files)
}
pub fn bytes(p: &Path) -> Result<Vec<u8>> {
    disk::require_file(p)?;
    ensure!(candidate(p), "Select a .bin or .nfc tag dump.");
    let mut bytes = vec![];
    File::open(p)?.take((1 << 20) + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 1 << 20,
        "The file exceeds the NFC dump size limit."
    );
    Ok(bytes)
}
pub fn identify(p: &Path, bytes: &[u8]) -> Result<String> {
    let mut tag = [0u8; 540];
    if p.extension().is_some_and(|s| s.eq_ignore_ascii_case("bin")) {
        ensure!(
            matches!(bytes.len(), 532 | 540 | 572),
            "A raw NFC dump has 532, 540 or 572 bytes."
        );
        let n = tag.len().min(bytes.len());
        tag[..n].copy_from_slice(&bytes[..n]);
    } else {
        let text = String::from_utf8_lossy(bytes);
        ensure!(
            text.starts_with("Filetype:"),
            "This is not a Flipper NFC file."
        );
        let mut pages = [false; 135];
        for line in text.lines() {
            let Some((page, rest)) = line
                .trim()
                .strip_prefix("Page ")
                .and_then(|line| line.split_once(':'))
            else {
                continue;
            };
            let Some(page) = page.parse::<usize>().ok().filter(|n| *n < 135) else {
                continue;
            };
            let Ok(values) = rest
                .split_whitespace()
                .map(|v| u8::from_str_radix(v, 16))
                .collect::<Result<Vec<_>, _>>()
            else {
                continue;
            };
            if values.len() == 4 {
                tag[page * 4..page * 4 + 4].copy_from_slice(&values);
                pages[page] = true;
            }
        }
        ensure!(
            pages.iter().filter(|b| **b).count() >= 130,
            "The tag dump needs at least 130 valid pages."
        );
    }
    ensure!(
        tag[12..16] == [0xf1, 0x10, 0xff, 0xee] && tag[0x5b] == 2,
        "The file is not an NTAG215 figure dump."
    );
    Ok(tag[0x54..0x5c].iter().map(|b| format!("{b:02X}")).collect())
}
pub fn add(dir: &Path, src: &Path) -> Result<()> {
    let data = bytes(src)?;
    identify(src, &data)?;
    fs::create_dir_all(dir)?;
    let mut part = tempfile::NamedTempFile::new_in(dir)?;
    part.write_all(&data)?;
    part.as_file().sync_all()?;
    for n in 1..10000 {
        let name = if n == 1 {
            src.file_name()
                .context("The tag file has no name.")?
                .to_owned()
        } else {
            format!(
                "{} ({n}).{}",
                src.file_stem().unwrap_or_default().to_string_lossy(),
                src.extension().unwrap().to_string_lossy()
            )
            .into()
        };
        let to = dir.join(name);
        if fs::symlink_metadata(&to).is_ok() {
            if bytes(&to).is_ok_and(|b| b == data) {
                return Ok(());
            }
            continue;
        }
        match part.persist_noclobber(&to) {
            Ok(_) => return Ok(()),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                part = e.file;
            }
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("The NFC folder has no free name for this tag.")
}

pub struct SelectedTag {
    path: PathBuf,
    hash: [u8; 32],
}

impl SelectedTag {
    pub fn capture(dir: &Path, name: &str) -> Result<Self> {
        ensure!(
            Path::new(name).file_name().is_some_and(|s| s == name),
            "Invalid tag name."
        );
        let path = dir.join(name);
        Ok(Self {
            hash: digest(&path)?,
            path,
        })
    }
}

fn digest(path: &Path) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    Ok(Sha256::digest(bytes(path)?).into())
}

pub fn delete(dir: &Path, tags: &[SelectedTag]) -> Result<()> {
    let hold = tempfile::tempdir_in(dir)?;
    let mut moved = Vec::new();
    for tag in tags {
        let held = hold
            .path()
            .join(tag.path.file_name().context("Invalid tag path.")?);
        let result = fs::rename(&tag.path, &held)
            .map_err(anyhow::Error::from)
            .and_then(|_| {
                moved.push((tag.path.clone(), held.clone()));
                ensure!(
                    digest(&held)? == tag.hash,
                    "The tag changed before deletion. Choose it again."
                );
                Ok(())
            });
        if let Err(e) = result {
            // A new file at the same path must also survive a failed delete.
            let mut retained = false;
            for (original, held) in moved {
                if fs::hard_link(&held, original).is_err() {
                    retained = true;
                }
            }
            if retained {
                anyhow::bail!(
                    "{e}. Your files are preserved in {}.",
                    crate::home::display(&hold.keep())
                );
            }
            return Err(e);
        }
    }
    hold.close()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portable_copy_takes_its_own_copy_of_the_installed_tags() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let installed = tmp.path().join("installed/nfc");
        fs::create_dir_all(installed.join("amiibo"))?;
        fs::write(installed.join("link.bin"), b"tag")?;
        fs::write(installed.join("zelda.nfc"), b"stable's")?;
        fs::write(
            installed.join("amiibo/nested.bin"),
            b"the game reads no subfolders",
        )?;
        fs::write(installed.join("notes.txt"), b"not a tag")?;
        let own = tmp.path().join("portable/nfc");
        let done = tmp.path().join("portable/nfc-from-stable.json");
        // A tag the portable copy already has keeps its own contents.
        fs::create_dir_all(&own)?;
        fs::write(own.join("zelda.nfc"), b"portable's")?;
        adopt(&installed, &own, &done)?;
        assert_eq!(fs::read(own.join("link.bin"))?, b"tag");
        assert_eq!(fs::read(own.join("zelda.nfc"))?, b"portable's");
        assert!(!own.join("notes.txt").exists() && !own.join("amiibo").exists());
        assert!(done.is_file());
        assert!(
            fs::read_dir(&own)?.all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".part"))
        );
        fs::remove_file(own.join("link.bin"))?;
        assert_eq!(fs::read(installed.join("link.bin"))?, b"tag");
        Ok(())
    }
}
