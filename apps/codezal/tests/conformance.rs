//! End-to-end checks of `codezal acp` against a scripted provider (tools/acp-record). They need python3.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Every scenario matches at least one reference agent, and the session files hold no trace of the API key.
#[test]
fn scenarios_match_the_reference_agents_and_keep_secrets_off_disk() {
    run_scenarios(None);
}

/// The same scenarios over the Anthropic Messages API.
#[test]
fn scenarios_match_over_the_anthropic_api() {
    run_scenarios(Some("anthropic"));
}

fn run_scenarios(fake_api: Option<&str>) {
    if !common::python() {
        return;
    }
    let repo = common::repo();
    let rec = repo.join("tools/acp-record");
    let out = tempfile::tempdir().unwrap();
    let status = Command::new("bash")
        .arg(rec.join("run-codezal.sh"))
        .arg(env!("CARGO_BIN_EXE_codezal"))
        .arg(out.path())
        .args([
            "basic",
            "permission-reject",
            "cancel",
            "steering",
            "provider-401",
            "load",
            "resume",
        ])
        .env("KEEP_ISO", "1")
        .env("FAKE_API", fake_api.unwrap_or(""))
        .status()
        .unwrap();
    assert!(status.success());
    let iso = PathBuf::from(
        std::fs::read_to_string(out.path().join(".iso"))
            .unwrap()
            .trim(),
    );
    let home = iso.join("home/.codezal");
    let mut leaked = Vec::new();
    let mut files = 0;
    for entry in std::fs::read_dir(home.join("sessions")).unwrap() {
        let path = entry.unwrap().path();
        files += 1;
        if std::fs::read_to_string(&path).unwrap().contains("test-key") {
            leaked.push(path);
        }
    }
    let _ = std::fs::remove_dir_all(&iso);
    assert!(files > 0, "no session files were written");
    assert!(leaked.is_empty(), "the API key was written to {leaked:?}");

    let cmp = Command::new("python3")
        .arg("-I")
        .arg(rec.join("compare.py"))
        .arg(out.path())
        .arg(repo.join("fixtures/opencode-2.4.3"))
        .arg(repo.join("fixtures/claude-agent-acp-0.114.0"))
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&cmp.stdout);
    assert!(
        cmp.status.success(),
        "{report}\n{}",
        agent_errors(out.path())
    );
    for s in [
        "basic",
        "permission-reject",
        "cancel",
        "steering",
        "provider-401",
        "load",
        "resume",
    ] {
        assert!(
            report.contains(&format!("{s}: ok")),
            "{s} missing from:\n{report}"
        );
    }
}

/// What the agent said went wrong in each scenario: its error responses and the end of its stderr. A failure on
/// a CI machine can then be read from the test output, though the recordings are gone with the run.
fn agent_errors(out: &Path) -> String {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(out)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    paths.sort();
    let mut report = String::new();
    for path in paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if name.ends_with(".jsonl") {
            for line in text.lines().filter(|l| l.contains("\"error\"")).take(5) {
                let line: String = line.chars().take(600).collect();
                report.push_str(&format!("{name}: {line}\n"));
            }
        } else if name.ends_with(".stderr.txt") && !text.trim().is_empty() {
            let lines: Vec<&str> = text.lines().collect();
            let tail = lines[lines.len().saturating_sub(15)..].join("\n");
            report.push_str(&format!("{name}:\n{tail}\n"));
        }
    }
    report
}

/// The agent's output lines, read on a thread of their own so that a wait for one can end. An agent that stops
/// writing then fails the test with what it said last, rather than holding the test, and the CI job, until the job
/// is killed with nothing to show.
struct Output {
    rx: std::sync::mpsc::Receiver<String>,
    seen: Vec<String>,
}

impl Output {
    fn new(from: impl std::io::Read + Send + 'static) -> Output {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(from).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Output {
            rx,
            seen: Vec::new(),
        }
    }

    /// The next line, or none once `deadline` has passed or the output ended.
    fn next_before(&mut self, deadline: Instant) -> Option<String> {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = self.rx.recv_timeout(left).ok()?;
        self.seen.push(line.chars().take(300).collect());
        Some(line)
    }

    /// The last lines read, for a failure's message.
    fn last(&self) -> String {
        self.seen[self.seen.len().saturating_sub(8)..].join("\n")
    }
}

fn processes_matching(needle: &str) -> Vec<String> {
    let out = Command::new("ps")
        .args(["-axo", "pid=,command="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains(needle) && !l.contains("ps -axo"))
        .map(str::to_string)
        .collect()
}

/// Killing codezal with SIGKILL, when none of its own cleanup runs, still ends the command it started.
#[test]
fn killing_codezal_kills_its_running_command() {
    if !common::python() {
        return;
    }
    let rec = common::repo().join("tools/acp-record");
    let iso = tempfile::tempdir().unwrap();
    let mut fake = Command::new("python3")
        .arg("-I")
        .arg(rec.join("fake_provider.py"))
        .arg("0")
        .env("TMPDIR", iso.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut port = String::new();
    BufReader::new(fake.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let port = port.trim().to_string();

    let work = iso.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut agent = Command::new(env!("CARGO_BIN_EXE_codezal"))
        .arg("acp")
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", iso.path())
        .env("CODEZAL_HOME", iso.path().join(".codezal"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = agent.stdin.take().unwrap();
    let mut out = Output::new(agent.stdout.take().unwrap());
    let mut send = |v: serde_json::Value| {
        stdin.write_all(format!("{v}\n").as_bytes()).unwrap();
        stdin.flush().unwrap();
    };
    send(
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
    );
    send(
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"providers/set","params":{
        "providerId":"fake","apiType":"openai","baseUrl":format!("http://127.0.0.1:{port}/v1"),
        "headers":{"Authorization":"Bearer test-key"},"_meta":{"model":"fake-model"}}}),
    );
    let mut session = None;
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut running = false;
    while let Some(line) = out.next_before(deadline) {
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        // Requests run side by side in the agent, so the session waits for the provider to be set, as a client
        // waits; otherwise a slow machine can start the turn with no model.
        if v["id"] == 2 && v.get("method").is_none() {
            send(
                serde_json::json!({"jsonrpc":"2.0","id":3,"method":"session/new","params":{"cwd":work,"mcpServers":[]}}),
            );
        }
        if v["id"] == 3 {
            let sid = v["result"]["sessionId"].as_str().unwrap().to_string();
            send(
                serde_json::json!({"jsonrpc":"2.0","id":4,"method":"session/prompt","params":{
                "sessionId":sid,"prompt":[{"type":"text","text":"run the sleeper shell command"}]}}),
            );
            session = Some(sid);
        }
        if v["params"]["update"]["status"] == "in_progress" {
            running = true;
            break;
        }
    }
    if !(session.is_some() && running) {
        let _ = agent.kill();
        let _ = fake.kill();
        panic!(
            "the command never started; the agent said last:\n{}",
            out.last()
        );
    }
    // Give the shell a moment to start sleep.
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !processes_matching("sleep 307").is_empty(),
        "the command is not running"
    );
    agent.kill().unwrap();
    let _ = agent.wait();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut left = processes_matching("sleep 307");
    while !left.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        left = processes_matching("sleep 307");
    }
    let _ = fake.kill();
    let _ = fake.wait();
    assert!(
        left.is_empty(),
        "left running after codezal was killed: {left:?}"
    );
}

/// A cancel written right behind its prompt still stops the turn: the turn is reserved in message order.
#[test]
fn cancel_sent_with_the_prompt_stops_the_turn() {
    if !common::python() {
        return;
    }
    let rec = common::repo().join("tools/acp-record");
    let iso = tempfile::tempdir().unwrap();
    let mut fake = Command::new("python3")
        .arg("-I")
        .arg(rec.join("fake_provider.py"))
        .arg("0")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut port = String::new();
    BufReader::new(fake.stdout.take().unwrap())
        .read_line(&mut port)
        .unwrap();
    let work = iso.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut agent = Command::new(env!("CARGO_BIN_EXE_codezal"))
        .arg("acp")
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", iso.path())
        .env("CODEZAL_HOME", iso.path().join(".codezal"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = agent.stdin.take().unwrap();
    let mut out = Output::new(agent.stdout.take().unwrap());
    let mut read_response = |id: i64| -> Result<serde_json::Value, String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let Some(line) = out.next_before(deadline) else {
                return Err(format!(
                    "no answer to request {id}; the agent said last:\n{}",
                    out.last()
                ));
            };
            let v: serde_json::Value = serde_json::from_str(&line).unwrap();
            if v["id"] == id && v.get("method").is_none() {
                return Ok(v);
            }
        }
    };
    // Requests run side by side in the agent, so each waits for the one before, as a client waits; otherwise a
    // slow machine can start the turn before the provider is set.
    for (id, request) in [
        (
            1,
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1}}),
        ),
        (
            2,
            serde_json::json!({"jsonrpc":"2.0","id":2,"method":"providers/set","params":{
            "providerId":"fake","apiType":"openai","baseUrl":format!("http://127.0.0.1:{}/v1", port.trim()),
            "headers":{"Authorization":"Bearer test-key"},"_meta":{"model":"fake-model"}}}),
        ),
    ] {
        stdin.write_all(format!("{request}\n").as_bytes()).unwrap();
        stdin.flush().unwrap();
        read_response(id).unwrap();
    }
    stdin
        .write_all(
            format!(
                "{}\n",
                serde_json::json!({"jsonrpc":"2.0","id":3,"method":"session/new","params":{"cwd":work,"mcpServers":[]}})
            )
            .as_bytes(),
        )
        .unwrap();
    stdin.flush().unwrap();
    let sid = read_response(3).unwrap()["result"]["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    let both = format!(
        "{}\n{}\n",
        serde_json::json!({"jsonrpc":"2.0","id":4,"method":"session/prompt","params":{
            "sessionId":sid,"prompt":[{"type":"text","text":"slow answer please"}]}}),
        serde_json::json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":sid}}),
    );
    stdin.write_all(both.as_bytes()).unwrap();
    stdin.flush().unwrap();
    let started = Instant::now();
    let resp = read_response(4);
    let took = started.elapsed();
    drop(stdin);
    // Killed rather than waited for: an agent that does not end would hold the test.
    let _ = agent.kill();
    let _ = agent.wait();
    let _ = fake.kill();
    let _ = fake.wait();
    let resp = resp.unwrap();
    assert_eq!(resp["result"]["stopReason"], "cancelled", "{resp}");
    assert!(
        took < Duration::from_secs(5),
        "the turn was not stopped promptly: {took:?}"
    );
}
