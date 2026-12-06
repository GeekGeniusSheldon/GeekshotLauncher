use super::{ENTRIES, MOD_MAX, Problem, archive::Output, shown};
use sevenz_rust2::{ArchiveReader, Error, Password};
use std::{
    fs::File,
    io::{self, BufReader, Read},
};

pub(super) fn unpack(input: File, output: &mut Output<'_>) -> Result<(), Problem> {
    let name = shown(output.source);
    let failure = |error| match error {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => Problem::Password(name.clone()),
        Error::UnsupportedCompressionMethod(method) if method == "AES256_SHA256" => {
            Problem::Password(name.clone())
        }
        Error::MaxMemLimited { .. } => Problem::TooLarge(name.clone()),
        Error::Io(ref error, _) => error
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<Problem>())
            .cloned()
            .unwrap_or_else(|| Problem::UnreadableArchive(name.clone())),
        _ => Problem::UnreadableArchive(name.clone()),
    };
    let mut archive =
        ArchiveReader::new_with_memory_limit(BufReader::new(input), Password::empty(), 320 << 10)
            .map_err(failure)?;
    archive.set_thread_count(1);
    let files = &archive.archive().files;
    if files.len() > ENTRIES
        || files
            .iter()
            .fold(0u64, |sum, entry| sum.saturating_add(entry.size))
            > MOD_MAX
    {
        return Err(Problem::TooLarge(name));
    }
    // 7z records Windows reparse points in the low bits and Unix file mode in the high bits.
    for entry in files {
        let attributes = entry.windows_attributes;
        let unix_kind = (attributes >> 16) & 0o170000;
        if entry.is_anti_item
            || (entry.has_windows_attributes
                && (attributes & 0x400 != 0
                    || (attributes & 0x8000 != 0 && !matches!(unix_kind, 0 | 0o100000 | 0o040000))))
        {
            return Err(Problem::Unsafe(name));
        }
    }
    archive
        .for_each_entries(|entry, input| {
            if let Some(mut file) = output
                .entry(&entry.name, entry.is_directory)
                .map_err(io::Error::other)?
                && io::copy(&mut input.take(entry.size + 1), &mut file)? != entry.size
            {
                return Err(io::Error::other(Problem::UnreadableArchive(name.clone())).into());
            }
            Ok(true)
        })
        .map_err(failure)
}
