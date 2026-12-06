use super::{MOD_MAX, Picked, Problem, folder, inside, io_problem, junk, rar, sevenz, shown};
use rar_reader::sanitize_path;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    path::{Path, PathBuf},
};

pub(in crate::mods) enum StagedArchive {
    Rar,
    SevenZ,
}

impl StagedArchive {
    pub(in crate::mods) fn for_path(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        if path.is_dir() {
            return None;
        }
        match extension.to_ascii_lowercase().as_str() {
            "rar" => Some(Self::Rar),
            "7z" => Some(Self::SevenZ),
            _ => None,
        }
    }

    /// Stage a single archive as a folder for the ordinary mod import review.
    pub(in crate::mods) fn unpack(
        self,
        path: &Path,
        profile: &Path,
        scratch: &Path,
    ) -> Result<Picked, Problem> {
        if inside(path, profile) {
            return Err(Problem::InProfile(shown(path)));
        }
        let metadata = fs::metadata(path).map_err(|error| io_problem(path, &error))?;
        if !metadata.is_file() {
            return Err(Problem::Unsafe(shown(path)));
        }
        if metadata.len() > MOD_MAX {
            return Err(Problem::TooLarge(shown(path)));
        }
        let input = File::open(path).map_err(|error| io_problem(path, &error))?;
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let leaf = sanitize_path(&stem)
            .ok()
            .filter(|leaf| {
                leaf == stem.as_ref()
                    && !leaf.contains('/')
                    && !matches!(leaf.to_ascii_lowercase().as_str(), "romfs" | "exefs")
            })
            .unwrap_or_else(|| "mod".to_owned());
        let payload = scratch.join(leaf);
        fs::create_dir(&payload).map_err(|error| io_problem(path, &error))?;
        let mut output = Output {
            source: path,
            payload,
            seen: BTreeSet::new(),
        };
        match self {
            Self::Rar => rar::unpack(input, &mut output)?,
            Self::SevenZ => sevenz::unpack(input, &mut output)?,
        }
        folder(&output.payload)
    }
}

/// Both archive readers write only checked paths into the same private staging directory.
pub(super) struct Output<'a> {
    pub(super) source: &'a Path,
    payload: PathBuf,
    seen: BTreeSet<String>,
}

impl Output<'_> {
    pub(super) fn entry(&mut self, name: &str, directory: bool) -> Result<Option<File>, Problem> {
        let relative = sanitize_path(name).map_err(|_| Problem::Unsafe(shown(self.source)))?;
        if junk(&relative) {
            return Ok(None);
        }
        if !self.seen.insert(relative.to_lowercase()) {
            return Err(Problem::Unsafe(shown(self.source)));
        }
        let target = self.payload.join(relative);
        if directory {
            fs::create_dir_all(target).map_err(|error| io_problem(self.source, &error))?;
            return Ok(None);
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| io_problem(self.source, &error))?;
        }
        File::create_new(target)
            .map(Some)
            .map_err(|error| io_problem(self.source, &error))
    }
}

#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;
