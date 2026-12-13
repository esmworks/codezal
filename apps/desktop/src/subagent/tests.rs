use super::*;
use opencode_kit::model::{Message, Part};
use rune::{KeyEvent, Mods};
use serde_json::json;

/// A Claude Code subagent started in the background, as `claude-agent-acp` 0.115.0 sent it to a client that asks
/// for a subagent's words (`_meta["subagent-transcript"]`), cut to what the window reads.
const CLAUDE: &str = r#"
{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Delegating."},"messageId":"m1"}
{"_meta":{"claudeCode":{"toolName":"Agent"}},"toolCallId":"toolu_agent1","sessionUpdate":"tool_call","rawInput":{},"status":"pending","title":"Task","kind":"think","content":[]}
{"_meta":{"claudeCode":{"toolName":"Agent"}},"toolCallId":"toolu_agent1","sessionUpdate":"tool_call_update","rawInput":{"description":"Count the files","prompt":"Count the files and report","subagent_type":"general-purpose","run_in_background":true},"title":"Count the files"}
{"_meta":{"claudeCode":{"toolResponse":{"isAsync":true,"status":"async_launched","agentId":"a0b5","resolvedModel":"claude-opus-5-5"},"toolName":"Agent"}},"toolCallId":"toolu_agent1","sessionUpdate":"tool_call_update"}
{"_meta":{"claudeCode":{"toolName":"Agent"}},"toolCallId":"toolu_agent1","sessionUpdate":"tool_call_update","status":"completed","rawOutput":[{"type":"text","text":"Async agent launched successfully."}]}
{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Running."},"_meta":{"claudeCode":{"parentToolUseId":"toolu_agent1"}},"messageId":"m2"}
{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"It runs in the background."},"messageId":"m1"}
{"_meta":{"claudeCode":{"toolName":"Bash","parentToolUseId":"toolu_agent1"},"terminal_info":{"terminal_id":"toolu_bash1"}},"toolCallId":"toolu_bash1","sessionUpdate":"tool_call","rawInput":{"command":"ls | wc -l","description":"Count"},"status":"pending","title":"ls | wc -l","kind":"execute","content":[{"type":"terminal","terminalId":"toolu_bash1"}]}
{"_meta":{"terminal_output_delta":{"terminal_id":"toolu_bash1","data":"12"},"claudeCode":{"parentToolUseId":"toolu_agent1"}},"toolCallId":"toolu_bash1","sessionUpdate":"tool_call_update"}
{"_meta":{"claudeCode":{"toolName":"Bash","parentToolUseId":"toolu_agent1"},"terminal_exit":{"terminal_id":"toolu_bash1","exit_code":0,"signal":null}},"toolCallId":"toolu_bash1","sessionUpdate":"tool_call_update","status":"completed"}
{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"There are 12 files."},"_meta":{"claudeCode":{"parentToolUseId":"toolu_agent1"}},"messageId":"m3"}
"#;

fn updates(lines: &str) -> Vec<SessionUpdate> {
    lines
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("an update"))
        .collect()
}

/// A host with chat `s` open, told `lines` as the window is: every chat's updates reach the subagents, the open
/// chat's its fold.
fn told(lines: &str) -> Host {
    let mut s = Host::for_test("/p");
    s.session = Some("s".into());
    s.fold = Fold::new("s");
    s.fold.user("count the files", 0);
    for u in updates(lines) {
        note(&mut s, "s", &u);
        s.fold.apply(&u, 1);
    }
    s
}

fn parts(fold: &Fold) -> Vec<Part> {
    fold.transcript
        .messages
        .iter()
        .flat_map(|m| match m {
            Message::Assistant(a) => a.parts.clone(),
            _ => Vec::new(),
        })
        .collect()
}

fn text_of(fold: &Fold) -> String {
    parts(fold)
        .into_iter()
        .filter_map(|p| match p {
            Part::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn tool_ids(fold: &Fold) -> Vec<String> {
    parts(fold)
        .into_iter()
        .filter_map(|p| match p {
            Part::Tool { id, .. } => Some(id),
            _ => None,
        })
        .collect()
}

#[test]
fn a_claude_subagent_s_work_goes_to_its_page_and_not_to_the_chat() {
    let s = told(CLAUDE);
    assert_eq!(
        tool_ids(&s.fold),
        ["toolu_agent1"],
        "only the call that started it"
    );
    let said = text_of(&s.fold);
    assert!(
        said.contains("Delegating.") && said.contains("background"),
        "{said}"
    );
    assert!(
        !said.contains("Running.") && !said.contains("12 files"),
        "{said}"
    );

    let c = child(&s, "toolu_agent1").expect("its page");
    assert_eq!(c.title, "Count the files");
    assert_eq!(c.agent.as_deref(), Some("general-purpose"));
    assert_eq!(c.model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(c.stands, Stands::Behind, "no end of its own is told");
    assert_eq!(tool_ids(&c.fold), ["toolu_bash1"]);
    assert_eq!(text_of(&c.fold), "Running. There are 12 files.");
    assert!(
        matches!(&c.fold.transcript.messages[0], Message::User { text, .. } if text == "Count the files and report"),
        "what it was asked comes first"
    );
}

#[test]
fn the_row_names_its_page_and_opens_it_once_work_came() {
    let mut s = told(CLAUDE);
    let row = parts(&s.fold).into_iter().find_map(|p| match p {
        Part::Tool { metadata, .. } => metadata["sessionID"].as_str().map(str::to_owned),
        _ => None,
    });
    assert_eq!(row.as_deref(), Some("toolu_agent1"));
    assert_eq!(opens(&s, row.as_deref()), Some("toolu_agent1"));
    show(&mut s, "toolu_agent1");
    assert_eq!(open(&s), Some("toolu_agent1"));
}

#[test]
fn a_reopened_claude_chat_s_row_opens_nothing() {
    // Claude Code's agent replays the call that started a subagent, and nothing of its work.
    let s = told(
        r#"{"_meta":{"claudeCode":{"toolName":"Agent"}},"toolCallId":"toolu_agent1","sessionUpdate":"tool_call","rawInput":{"description":"Count the files","prompt":"Count","subagent_type":"general-purpose"},"status":"completed","title":"Count the files","kind":"think","content":[]}"#,
    );
    assert_eq!(opens(&s, Some("toolu_agent1")), None);
}

#[test]
fn a_codezal_subagent_s_page_is_made_from_its_history() {
    let mut s = told(
        r#"{"_meta":{"codezal":{"subagent":true,"subagentSessionId":"child-1"}},"toolCallId":"call1","sessionUpdate":"tool_call","rawInput":{"description":"Look around","prompt":"Look"},"status":"in_progress","title":"Look around","kind":"think","content":[]}
{"_meta":{"codezal":{"parentToolCallId":"call1"}},"toolCallId":"call1/r1","sessionUpdate":"tool_call","rawInput":{"path":"a.rs"},"status":"completed","title":"Read a.rs","kind":"read","content":[]}"#,
    );
    assert_eq!(tool_ids(&s.fold), ["call1"], "its calls are on its page");
    assert_eq!(
        opens(&s, Some("call1")),
        Some("call1"),
        "its history can be asked for"
    );
    assert_eq!(child(&s, "call1").unwrap().stands, Stands::Runs);
    let history = updates(
        r#"{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"Look"}}
{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Nothing odd here."}}"#,
    );
    history_in(&mut s, "call1", &history);
    let c = child(&s, "call1").unwrap();
    assert_eq!(text_of(&c.fold), "Nothing odd here.");
    assert!(
        tool_ids(&c.fold).is_empty(),
        "the history is the whole work"
    );
}

#[test]
fn escape_on_a_subagent_s_page_leads_back_to_its_chat() {
    let mut s = told(CLAUDE);
    let mut tx = Tx::default();
    let esc = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    assert!(
        !key(&mut s, &esc, &mut tx),
        "no page: the key is the chat's"
    );
    show(&mut s, "toolu_agent1");
    assert!(key(&mut s, &esc, &mut tx));
    assert_eq!(open(&s), None);
}

#[test]
fn a_page_shows_only_beside_its_own_chat() {
    let mut s = told(CLAUDE);
    show(&mut s, "toolu_agent1");
    s.session = Some("other".into());
    assert_eq!(open(&s), None);
}

#[test]
fn a_foreground_subagent_runs_until_its_call_ends() {
    let mut s = Host::for_test("/p");
    s.now_ms = 1_000;
    let u = updates(
        r#"{"_meta":{"claudeCode":{"toolName":"Agent"}},"toolCallId":"a","sessionUpdate":"tool_call","rawInput":{},"status":"pending","title":"Task","kind":"think","content":[]}"#,
    );
    note(&mut s, "s", &u[0]);
    assert_eq!(child(&s, "a").unwrap().stands, Stands::Runs);
    s.now_ms = 4_000;
    let done = SessionUpdate::ToolCallUpdate(codezal_protocol::ToolCallUpdate {
        tool_call_id: "a".into(),
        status: Some(ToolCallStatus::Completed),
        meta: Some(json!({"claudeCode": {"toolName": "Agent"}})),
        ..Default::default()
    });
    note(&mut s, "s", &done);
    let c = child(&s, "a").unwrap();
    assert_eq!(c.stands, Stands::Done);
    assert_eq!(c.ended.map(|e| e - c.started), Some(3_000));
}
