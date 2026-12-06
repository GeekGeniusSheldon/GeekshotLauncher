use super::{ENTRIES, MOD_MAX, Problem, archive::Output, io_problem, shown};
use rar_reader::{Archive, Error, HostOs, Limits, Unsupported};
use std::{fs::File, io::BufReader};

pub(super) fn unpack(input: File, output: &mut Output<'_>) -> Result<(), Problem> {
    let path = output.source;
    let name = shown(path);
    let mut limits = Limits::default();
    limits.max_entry_size = MOD_MAX;
    limits.max_total_size = MOD_MAX;
    limits.max_entries = ENTRIES as u32;
    // (no ratio limit of its own, in effect: a mod that compresses well is no threat, as the total and each entry are
    // held to MOD_MAX, which is what bounds a bomb)
    limits.max_ratio = MOD_MAX;
    limits.max_volumes = 1;
    limits.sfx_search = 0;
    let failure = |error| match error {
        Error::Unsupported(Unsupported::EncryptedData | Unsupported::EncryptedHeaders) => {
            Problem::Password(name.clone())
        }
        Error::Limit(_) => Problem::TooLarge(name.clone()),
        Error::Io(error) | Error::Output(error) => io_problem(path, &error),
        _ => Problem::UnreadableArchive(name.clone()),
    };
    let mut archive = Archive::with_limits(BufReader::new(input), limits).map_err(failure)?;
    for index in 0..archive.entries().len() {
        let entry = &archive.entries()[index];
        if entry.encrypted {
            return Err(Problem::Password(name));
        }
        if entry.is_link()
            || (entry.host_os == HostOs::Unix
                && !matches!(entry.attributes & 0o170000, 0 | 0o100000 | 0o040000))
        {
            return Err(Problem::Unsafe(name));
        }
        let size = entry.size;
        // (refused before its file is made, not only when the reader reaches the limit)
        if size > MOD_MAX {
            return Err(Problem::TooLarge(name));
        }
        if let Some(mut file) = output.entry(&entry.name, entry.is_dir())?
            && archive.extract(index, &mut file).map_err(failure)? != size
        {
            return Err(Problem::UnreadableArchive(name));
        }
    }
    Ok(())
}
