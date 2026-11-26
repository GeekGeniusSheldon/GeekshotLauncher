//! The builder's versioned CLI is the sole interface to the mod store.
use crate::{game, players};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
pub(super) fn field<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or("")
}

pub(super) fn names(list: &Value) -> Vec<&str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

pub(super) fn name(row: &Value) -> &str {
    ["name", "id", "url"]
        .iter()
        .find_map(|key| row[key].as_str().filter(|s| !s.is_empty()))
        .unwrap_or("")
}

#[derive(Debug)]
pub(super) struct MissingTools;

impl std::fmt::Display for MissingTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This game version has no mod tools. Select a version with mod tools to import or manage mods.")
    }
}

impl std::error::Error for MissingTools {}

fn answer(output: Output) -> Result<(Value, String)> {
    let raw = String::from_utf8_lossy(&output.stdout);
    for line in raw.lines().rev() {
        let Ok(doc) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if doc["type"] == "error" {
            if doc["code"] == "mod_tooling_missing" {
                return Err(MissingTools.into());
            }
            bail!(
                "{}",
                doc["text"].as_str().unwrap_or("The mod command failed.")
            );
        }
        match doc["ok"].as_bool() {
            Some(true) if output.status.success() => {
                return Ok((doc["result"].clone(), names(&doc["notes"]).join("\n")));
            }
            Some(false) => bail!(
                "{}",
                doc["error"]["text"]
                    .as_str()
                    .or(doc["error"]["code"].as_str())
                    .unwrap_or("The mod command failed.")
            ),
            _ => (),
        }
    }
    let error = String::from_utf8_lossy(&output.stderr);
    bail!(
        "{}",
        if error.trim().is_empty() {
            "This game version did not return a mod result."
        } else {
            error.trim()
        }
    )
}

pub(super) fn args(items: &[&str]) -> Vec<OsString> {
    items.iter().map(OsString::from).collect()
}

/// Bound both output streams. Drain stderr concurrently so progress messages cannot stall stdout.
pub(super) fn run(
    home: &Path,
    words: &[OsString],
    expected: Option<&(PathBuf, PathBuf)>,
) -> Result<(Value, String)> {
    let command = game::mod_command(home)?;
    if let Some((profile, program)) = expected {
        let mut common = command.get_args();
        let active = common
            .find(|v| *v == "--profile")
            .and_then(|_| common.next());
        ensure!(
            command.get_program() == program.as_os_str() && active == Some(profile.as_os_str()),
            "The active game or profile changed. Reopen Mods before continuing."
        );
    }
    execute(command, words)
}

pub(super) fn execute(mut command: Command, words: &[OsString]) -> Result<(Value, String)> {
    let mut child = command
        .args(words)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not start the mod tools")?;
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    std::thread::scope(|scope| {
        let errors = scope.spawn(move || -> std::io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            stderr.by_ref().take(16 * 1024).read_to_end(&mut bytes)?;
            std::io::copy(&mut stderr, &mut std::io::sink())?;
            Ok(bytes)
        });
        const MAX_RESULT: u64 = 16 * 1024 * 1024;
        let mut bytes = Vec::new();
        let result = stdout.take(MAX_RESULT + 1).read_to_end(&mut bytes);
        if result.is_err() || bytes.len() > MAX_RESULT as usize {
            let _ = child.kill();
            let _ = child.wait();
            result?;
            bail!("The mod tools returned more than 16 MiB in one response.");
        }
        let status = child.wait()?;
        let stderr = errors
            .join()
            .map_err(|_| anyhow::anyhow!("Could not read the mod tools’ error message."))??;
        answer(Output {
            status,
            stdout: bytes,
            stderr,
        })
    })
}

/// The builder computes reachability across all profiles before removing store entries.
pub fn store_gc(home: &Path, dry_run: bool) -> Result<Value> {
    if !dry_run {
        players::ensure_idle()?;
    }
    let words = if dry_run {
        args(&["gc", "--dry-run"])
    } else {
        args(&["gc"])
    };
    run(home, &words, None).map(|(result, _)| result)
}

pub(super) fn word(value: &str) -> Result<&str> {
    ensure!(
        !value.trim().is_empty() && !value.starts_with('-') && !value.contains('\0'),
        "The builder needs a valid name or address."
    );
    Ok(value)
}

pub(super) fn sourced(command: &str, row: &Value) -> Result<Vec<OsString>> {
    let mut words = args(&[command, word(field(row, "id"))?]);
    if let Some(source) = row["source"].as_str().filter(|u| !u.is_empty()) {
        words.extend(args(&["--source", word(source)?]));
    }
    Ok(words)
}
