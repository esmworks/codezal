//! The commands the agent runs in the background: their list, the count under the input, and one's output.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use codezal_protocol::Job;

/// The most of a command's output the view reads, from its end.
const TAIL_BYTES: u64 = 256 * 1024;

/// One background command's output, shown in place of the transcript until Esc.
pub struct JobView {
    pub id: String,
    /// The session it was opened in: opening another closes the view.
    pub session: Option<String>,
    /// The output's last lines, control characters removed.
    pub lines: Vec<String>,
    /// Shown while there is nothing to show: that nothing came yet, or why it could not be read.
    pub note: Option<String>,
}

pub fn running(jobs: &[Job]) -> usize {
    jobs.iter().filter(|j| j.ended.is_none()).count()
}

/// What the status line says while commands run in the background; none while none does.
pub fn status_label(jobs: &[Job]) -> Option<String> {
    match running(jobs) {
        0 => None,
        1 => Some("1 background command".into()),
        n => Some(format!("{n} background commands")),
    }
}

/// How a command stands, in a few words: how long it has run and what it wrote, or how it ended.
pub fn state(j: &Job) -> String {
    match &j.ended {
        Some(e) => e.clone(),
        None => format!("running {} · {}", duration(j.seconds), size(j.bytes)),
    }
}

/// The rows of the list: each command, running ones first, the latest first among them.
pub fn rows(jobs: &[Job]) -> Vec<crate::picker::Row> {
    let mut list: Vec<&Job> = jobs.iter().collect();
    list.sort_by_key(|j| (j.ended.is_some(), std::cmp::Reverse(number(&j.id))));
    list.into_iter()
        .map(|j| crate::picker::Row {
            id: j.id.clone(),
            title: format!("{} {}", j.id, first_line(&j.command)),
            detail: state(j),
            group: if j.ended.is_some() {
                "Ended"
            } else {
                "Running"
            }
            .into(),
            current: false,
            deletable: j.ended.is_none(),
        })
        .collect()
}

/// The number in an id such as `bg12`, to order them as they started.
fn number(id: &str) -> u64 {
    id.trim_start_matches(|c: char| !c.is_ascii_digit())
        .parse()
        .unwrap_or(0)
}

/// A command's first line, with a mark when it has more.
pub fn first_line(command: &str) -> String {
    let command = command.trim();
    match command.split_once('\n') {
        Some((first, _)) => format!("{} …", first.trim_end()),
        None => command.to_string(),
    }
}

fn duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// The last lines of the file at `path`, at most its last [`TAIL_BYTES`]. A line cut at the start is left out.
pub fn tail(path: &Path) -> std::io::Result<Vec<String>> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let text = match (start > 0, text.find('\n')) {
        (true, Some(i)) => &text[i + 1..],
        _ => &text[..],
    };
    // A carriage return without a newline redraws its line, as a progress bar does: only its last state shows.
    Ok(text
        .lines()
        .map(|l| crate::markdown::clean(l.rsplit('\r').find(|s| !s.is_empty()).unwrap_or("")))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, ended: Option<&str>) -> Job {
        Job {
            id: id.into(),
            command: "npm run dev\n# and more".into(),
            path: String::new(),
            seconds: 75.0,
            bytes: 2048,
            ended: ended.map(str::to_string),
        }
    }

    #[test]
    fn running_commands_come_first_the_latest_first() {
        let jobs = [
            job("bg1", None),
            job("bg2", Some("exited with code 0")),
            job("bg10", None),
        ];
        let rows = rows(&jobs);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["bg10", "bg1", "bg2"]);
        assert_eq!(rows[0].title, "bg10 npm run dev …");
        assert_eq!(rows[0].detail, "running 1m 15s · 2.0 KB");
        assert!(rows[0].deletable);
        assert_eq!(rows[2].detail, "exited with code 0");
        assert!(!rows[2].deletable);
        assert_eq!(
            status_label(&jobs).as_deref(),
            Some("2 background commands")
        );
        assert_eq!(status_label(&jobs[1..2]), None);
    }

    #[test]
    fn the_tail_leaves_out_a_cut_line_and_keeps_a_progress_bars_last_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out");
        std::fs::write(&path, "one\n\u{1b}[32mtwo\u{1b}[0m\n10%\r50%\r100%\n").unwrap();
        assert_eq!(tail(&path).unwrap(), ["one", "two", "100%"]);

        let long = format!("{}\nlast\n", "x".repeat(TAIL_BYTES as usize));
        std::fs::write(&path, long).unwrap();
        assert_eq!(tail(&path).unwrap(), ["last"]);
    }
}
