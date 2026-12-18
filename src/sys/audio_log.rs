//! Microphone starts and stops, read from macOS's audio log.
//!
//! CoreAudio logs `setPlayState Started  Input {<mic UID>, 0x…}` when a process opens a
//! microphone and `setPlayState Stopped  Input {…}` when it closes it. Probes on macOS 27.2.1
//! showed these lines are the only signal that sees every stop: a process's
//! `IsRunningInput` stays 1 after its first recording. Apple does not document the lines, so
//! a macOS update could change them. Only the plain `Input` state counts: `Input/Output` (a
//! muffle session that logs a start and never a stop) and `Output` (sounds) are ignored.
//!
//! No sound is read here: only the log's text about which process opened which device.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const LOG: &str = "/usr/bin/log";
const PREDICATE: &str = r#"eventMessage CONTAINS "setPlayState""#;
/// A stream that ran this long before it ended counts as working, not as a failure to start.
pub const HEALTHY_RUN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Started,
    Stopped,
}

/// One `setPlayState` line for a microphone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputPlayState {
    /// The process that opened or closed the microphone.
    pub pid: i32,
    pub state: PlayState,
    /// The UID of the microphone, which names the device for the meter.
    pub device_uid: String,
}

/// Reads one compact-style log line. `None` for anything but a plain `Input` start or stop.
///
/// The line looks like `<date> <type> <process>[<pid>:<thread>] [<subsystem>] …
/// setPlayState Started  Input {<mic UID>, 0x…}`.
pub fn parse_line(line: &str) -> Option<InputPlayState> {
    let (head, tail) = line.split_once("setPlayState ")?;
    let pid = process_id(head)?;
    let tail = tail.trim_start();
    let (state, rest) = if let Some(rest) = tail.strip_prefix("Started") {
        (PlayState::Started, rest)
    } else if let Some(rest) = tail.strip_prefix("Stopped") {
        (PlayState::Stopped, rest)
    } else {
        return None;
    };
    // At least one space, then exactly "Input {": "Input/Output {" and "Output {" don't count.
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let braces = rest.trim_start().strip_prefix("Input {")?;
    let inside = &braces[..braces.rfind('}')?];
    let (uid, pointer) = inside.rsplit_once(", ")?;
    if !pointer.starts_with("0x") || uid.is_empty() {
        return None;
    }
    Some(InputPlayState {
        pid,
        state,
        device_uid: uid.to_string(),
    })
}

/// The pid of the first `<name>[<pid>:` in the line's header.
fn process_id(head: &str) -> Option<i32> {
    let mut search = head;
    while let Some(open) = search.find('[') {
        let after = &search[open + 1..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let named = open > 0 && !search[..open].ends_with(char::is_whitespace);
        if named && digits > 0 && after[digits..].starts_with(':') {
            return after[..digits].parse().ok();
        }
        search = after;
    }
    None
}

/// A running `log stream` child process. Dropping it ends the process.
pub struct LogStream {
    child: Child,
}

impl LogStream {
    /// Starts reading the log. `on_line` gets every matching line on a reader thread; `on_end`
    /// runs there once when the stream ends for any reason, with how long it ran.
    pub fn start(
        on_line: impl Fn(InputPlayState) + Send + 'static,
        on_end: impl FnOnce(Duration) + Send + 'static,
    ) -> std::io::Result<Self> {
        let mut child = Command::new(LOG)
            .args(["stream", "--style", "compact", "--predicate", PREDICATE])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("log stream has no output"));
        };
        let started = Instant::now();
        let spawned = std::thread::Builder::new().name("audio-log".into()).spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(event) = parse_line(&line) {
                    on_line(event);
                }
            }
            on_end(started.elapsed());
        });
        if let Err(error) = spawned {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        Ok(Self { child })
    }
}

impl Drop for LogStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STARTED: &str = "2026-12-18 10:01:02.345 Df superwhisper[4321:1a2b3] [com.apple.coreaudio:as_client] AQMEIO_HAL.cpp:1234 setPlayState Started  Input {ExampleMicrophoneUID, 0x6000012345}";

    #[test]
    fn reads_plain_input_starts_and_stops_with_their_process_and_mic() {
        assert_eq!(
            parse_line(STARTED),
            Some(InputPlayState {
                pid: 4321,
                state: PlayState::Started,
                device_uid: "ExampleMicrophoneUID".into(),
            })
        );
        let stopped = STARTED.replace("Started", "Stopped");
        assert_eq!(parse_line(&stopped).map(|e| e.state), Some(PlayState::Stopped));
    }

    #[test]
    fn ignores_input_output_output_and_other_lines() {
        for other in [
            STARTED.replace("Input {", "Input/Output {"),
            STARTED.replace("Input {", "Output {"),
            STARTED.replace("Started", "Paused"),
            STARTED.replace("setPlayState", "setState"),
            STARTED.replace("[4321:", "[x:"),
            STARTED.replace(", 0x6000012345", ""),
            "Filtering the log data using \"eventMessage CONTAINS \\\"setPlayState\\\"\"".into(),
        ] {
            assert_eq!(parse_line(&other), None, "{other}");
        }
    }

    #[test]
    fn keeps_uids_that_contain_commas_braces_and_spaces() {
        let line = STARTED.replace(
            "ExampleMicrophoneUID",
            "AppleUSBAudioEngine:Vendor:Mic, v2:{1}:1",
        );
        assert_eq!(
            parse_line(&line).map(|e| e.device_uid),
            Some("AppleUSBAudioEngine:Vendor:Mic, v2:{1}:1".to_string())
        );
    }

    #[test]
    fn the_pid_comes_from_the_process_not_from_brackets_before_it() {
        let line = STARTED.replace("Df superwhisper", "Df [x] superwhisper");
        assert_eq!(parse_line(&line).map(|e| e.pid), Some(4321));
        let helper = STARTED.replace("superwhisper[4321", "Superwhisper Helper[77");
        // Compact style has no spaces in the process field, but a name with one still parses.
        assert_eq!(parse_line(&helper).map(|e| e.pid), Some(77));
    }
}
