//! What other ACP agents send must read as Codezal's client types, or a front end driving one of them would drop
//! its updates and refuse its permission questions without a word. The lines come from the recordings under
//! `fixtures/`, taken from those agents.
// A test crate: a panic here is a failed test, which is what it should be.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use codezal_protocol::{RequestPermissionRequest, SessionNotification};
use serde_json::Value;

fn agent_lines() -> Vec<(String, Value)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    let mut out = Vec::new();
    for dir in std::fs::read_dir(&root).expect("fixtures") {
        let dir = dir.unwrap().path();
        if !dir.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(&dir).unwrap() {
            let file = file.unwrap().path();
            if file.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            for (n, line) in text.lines().enumerate() {
                let v: Value = serde_json::from_str(line).unwrap();
                if v["dir"] == "agent->client" {
                    out.push((format!("{}:{}", file.display(), n + 1), v["msg"].clone()));
                }
            }
        }
    }
    out
}

#[test]
fn every_recorded_session_update_and_permission_question_reads() {
    let lines = agent_lines();
    let (mut updates, mut questions) = (0, 0);
    let mut failures = Vec::new();
    for (at, msg) in &lines {
        match msg["method"].as_str() {
            Some("session/update") => {
                updates += 1;
                if let Err(e) = serde_json::from_value::<SessionNotification>(msg["params"].clone())
                {
                    failures.push(format!("{at}: session/update: {e}"));
                }
            }
            Some("session/request_permission") => {
                questions += 1;
                if let Err(e) =
                    serde_json::from_value::<RequestPermissionRequest>(msg["params"].clone())
                {
                    failures.push(format!("{at}: request_permission: {e}"));
                }
            }
            _ => {}
        }
    }
    assert!(
        updates > 50 && questions > 0,
        "{updates} updates, {questions} questions"
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
