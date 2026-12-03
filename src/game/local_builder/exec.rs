//! A tool of the local build (cargo, the C compilers under it) run to its end: at a low priority, in a process group
//! (a Windows job) the launcher can stop whole, its lines read as they come and the end of what it said kept for the
//! error card.
use super::super::process::Cancel;
use anyhow::{Context as _, Result};
use std::{
    collections::VecDeque,
    io::BufReader,
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    time::Duration,
};

/// How a tool ended and the end of what it said (both streams, in the order they came).
pub(super) struct Ended {
    pub status: ExitStatus,
    pub tail: String,
}

/// Lines of what a tool said that the error card keeps.
const TAIL: usize = 40;

/// Run `command` until it ends; `stdout` sees each line of its standard output (cargo's JSON messages). Standard
/// error lines are kept for the tail. A raised `cancel` stops it and everything it started.
pub(super) fn run(command: Command, cancel: &Cancel, stdout: impl FnMut(&str)) -> Result<Ended> {
    run_counted(command, cancel, stdout, |_, _| {})
}

/// [`run`], with cargo's own count told to `counted` as it grows: the units done and how many there are. The command
/// asks for it with [`count`].
pub(super) fn run_counted(
    mut command: Command,
    cancel: &Cancel,
    mut stdout: impl FnMut(&str),
    mut counted: impl FnMut(usize, usize),
) -> Result<Ended> {
    cancel.check()?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        // SAFETY: nice(2) is async-signal-safe and only lowers the forked child's priority.
        unsafe {
            command.pre_exec(|| {
                libc::nice(10);
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    let (job, mut child) = {
        // (ChildJob starts it with no console window, in a job of its own: the whole tree stops with it)
        super::super::process::ChildJob::spawn(&mut command, true).with_context(|| {
            format!(
                "Could not start {}.",
                command.get_program().to_string_lossy()
            )
        })?
    };
    #[cfg(not(windows))]
    let mut child = command.spawn().with_context(|| {
        format!(
            "Could not start {}.",
            command.get_program().to_string_lossy()
        )
    })?;
    let (send, receive) = mpsc::sync_channel::<(bool, String)>(256);
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        let send = send.clone();
        readers.push(std::thread::spawn(move || lines(out, true, &send)));
    }
    if let Some(err) = child.stderr.take() {
        let send = send.clone();
        readers.push(std::thread::spawn(move || lines(err, false, &send)));
    }
    drop(send);
    let mut tail: VecDeque<String> = VecDeque::new();
    loop {
        if cancel.check().is_err() {
            #[cfg(windows)]
            let _ = job.terminate();
            #[cfg(not(windows))]
            super::super::process::kill_tree(&mut child);
            let _ = child.wait();
            // (the readers end when the pipes close; one that does not is left to end with them)
            cancel.check()?;
        }
        match receive.recv_timeout(Duration::from_millis(100)) {
            Ok((true, line)) => stdout(&line),
            Ok((false, line)) => match units(&line) {
                Some((done, all)) => counted(done, all),
                None => keep(&mut tail, line),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = child.wait()?;
    for reader in readers {
        let _ = reader.join();
    }
    Ok(Ended {
        status,
        tail: tail.into_iter().collect::<Vec<_>>().join("\n"),
    })
}

/// Has cargo print its progress line though nobody's terminal reads it, for [`run_counted`].
pub(super) fn count(command: &mut Command) {
    command
        .env("CARGO_TERM_PROGRESS_WHEN", "always")
        .env("CARGO_TERM_PROGRESS_WIDTH", "100");
}

/// The units done and all of them in a progress line of cargo's: `Building [=====>   ] 12/345: serde, libc`.
fn units(line: &str) -> Option<(usize, usize)> {
    let (_, after) = line.split_once("Building [")?.1.split_once("] ")?;
    let (done, all) = after.split([':', ' ']).next()?.split_once('/')?;
    Some((done.parse().ok()?, all.trim().parse().ok()?)).filter(|(done, all)| done <= all)
}

fn keep(tail: &mut VecDeque<String>, line: String) {
    if line.trim().is_empty() {
        return;
    }
    if tail.len() == TAIL {
        tail.pop_front();
    }
    tail.push_back(line);
}

fn lines(stream: impl std::io::Read, out: bool, send: &mpsc::SyncSender<(bool, String)>) {
    let mut reader = BufReader::new(stream);
    let mut buffer = Vec::new();
    // (a progress line ends in a return alone, on standard error)
    let mut byte = [0u8; 1];
    loop {
        let ended = !std::io::Read::read(&mut reader, &mut byte).is_ok_and(|n| n > 0);
        let cut = ended || byte[0] == b'\n' || (!out && byte[0] == b'\r');
        if !cut {
            buffer.push(byte[0]);
            continue;
        }
        if !buffer.is_empty() || !ended {
            let text = String::from_utf8_lossy(&buffer)
                .trim_end_matches('\r')
                .to_owned();
            buffer.clear();
            if send.send((out, text)).is_err() {
                return;
            }
        }
        if ended {
            return;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_tool_s_lines_and_tail_are_read() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo out1; echo err1 >&2; echo out2; exit 3"]);
        let mut seen = Vec::new();
        let ended = run(command, &Cancel::default(), |l| seen.push(l.to_owned())).unwrap();
        assert_eq!(ended.status.code(), Some(3));
        assert_eq!(seen, ["out1", "out2"]);
        assert_eq!(ended.tail, "err1");
    }

    #[test]
    fn cargo_s_count_is_told_and_is_not_in_the_tail() {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            r"printf '    Building [=>   ] 1/3: libc\r    Building [==> ] 2/3: a, b(build)\rwarning: w\n    Building [===] 3/3\r' >&2",
        ]);
        let mut seen = Vec::new();
        let ended = run_counted(
            command,
            &Cancel::default(),
            |_| {},
            |done, all| seen.push((done, all)),
        )
        .unwrap();
        assert_eq!(seen, [(1, 3), (2, 3), (3, 3)]);
        assert_eq!(ended.tail, "warning: w");
        assert_eq!(units("error: [1/2] no"), None);
        assert_eq!(units("    Building [=> ] 9/3: x"), None);
    }

    #[test]
    fn cancel_stops_the_tool_and_what_it_started() {
        let cancel = Cancel::default();
        let stopper = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            stopper.request();
        });
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30 & sleep 30"]);
        let started = std::time::Instant::now();
        let error = run(command, &cancel, |_| {}).err().unwrap();
        assert!(error.to_string().contains("Cancelled"));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
