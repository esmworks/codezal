//! The `question` tool: the model asks the person something only they can decide (an unclear requirement, a choice
//! between approaches) and goes on with the answer, inside the same turn.
//!
//! How the questions reach the person depends on what the client said in `initialize` ([`Asking`]): a client that
//! takes `_codezal/session/question` shows them whole, with descriptions, several choices at once and room for the
//! person's own words. Any other client is asked each question with `session/request_permission`, one option per
//! choice and one to skip it, which every ACP client can show; several choices and own words are not possible
//! there. A client that runs unattended (`codezal exec`) says so, and the model is told at once to decide itself:
//! the tool stays offered, so the tool list and the prompt do not change with the client, and the model learns in
//! one call that no one will answer.
//!
//! The call never asks permission: asking is all it does, and it changes nothing. It runs in every mode, plan
//! mode included, where choosing between approaches before proposing a plan is what it is for.

use std::sync::Arc;

use codezal_protocol::{
    ContentBlock, PermissionOption, PermissionOutcome, Question, QuestionAnswer, QuestionOption,
    QuestionRequest, QuestionResponse, RequestPermissionRequest, ToolCallContent, ToolCallStatus,
    ToolCallUpdate, ToolKind,
};
use codezal_providers::ToolSpec;
use codezal_tools::{Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::session::{Session, ToolCallItem};
use crate::{Asking, Client};

pub const NAME: &str = "question";
const MAX_QUESTIONS: usize = 4;
const MIN_OPTIONS: usize = 2;
const MAX_OPTIONS: usize = 6;
const MAX_HEADER_CHARS: usize = 30;
/// The option id that skips a question asked as a permission request.
const SKIP: &str = "skip";

/// The answer when the client runs unattended.
pub const NOBODY: &str =
    "No one is available to answer questions in this run; decide yourself and state your assumptions.";
/// The answer when the person dismissed the questions.
pub const DECLINED: &str =
    "The person declined to answer. Proceed with your best judgement and state your \
assumptions, or ask in your reply.";
/// The result when the turn is stopped while a question waits.
const CANCELLED: &str = "The user stopped the turn while the question waited for an answer.";
/// Added to an answer taken as a permission request where the question allowed several choices.
const ONE_CHOICE_ONLY: &str = " (only one choice could be taken here)";

/// The tool as the model sees it. Asking needs the session's client, so the session runs it
/// ([`Session::run_question`]); this describes it and gives its title.
pub struct QuestionTool;

#[async_trait::async_trait]
impl Tool for QuestionTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: NAME.into(),
            description: "Ask the user one to four questions, each with two to six choices, and wait for the \
                answers. Use it when a decision is genuinely theirs: an unclear requirement, or a choice between \
                approaches that changes the result. Not for permission to run tools (that is asked for you) and \
                not for anything you can find out yourself by reading or running things. In plan mode it fits \
                before you propose the plan. The user may answer in their own words instead of a choice."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "questions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MAX_QUESTIONS,
                        "items": {
                            "type": "object",
                            "properties": {
                                "question": {"type": "string", "description": "The whole question, ending with a question mark."},
                                "header": {"type": "string", "maxLength": MAX_HEADER_CHARS, "description": "A label of a word or two, such as \"Database\"."},
                                "options": {
                                    "type": "array",
                                    "minItems": MIN_OPTIONS,
                                    "maxItems": MAX_OPTIONS,
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "label": {"type": "string", "description": "The choice, in a few words."},
                                            "description": {"type": "string", "description": "What choosing it means."}
                                        },
                                        "required": ["label"]
                                    }
                                },
                                "multiple": {"type": "boolean", "description": "Whether several choices may be taken; false when left out."}
                            },
                            "required": ["question", "options"]
                        }
                    }
                },
                "required": ["questions"]
            }),
        }
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Other
    }
    fn needs_permission(&self) -> bool {
        false
    }
    fn title(&self, args: &Value) -> String {
        let list = args.get("questions").and_then(Value::as_array);
        let first = list
            .and_then(|l| l.first())
            .and_then(|q| q.get("question"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|q| !q.is_empty());
        let Some(first) = first else {
            return "Question".into();
        };
        let mut title: String = first.chars().take(100).collect();
        if title.len() < first.len() {
            title.push('…');
        }
        match list.map_or(0, Vec::len) {
            n if n > 1 => format!("{title} (+{} more)", n - 1),
            _ => title,
        }
    }
    async fn run(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
        ToolOutput::error("question calls are run by the session")
    }
}

/// The questions of a call, checked and tidied, or what is wrong with them in words the model can act on.
pub fn parse(args: &Value) -> Result<Vec<Question>, String> {
    let list = args
        .get("questions")
        .ok_or_else(|| format!("`questions` is missing: give 1 to {MAX_QUESTIONS} questions"))?;
    // Some models send the array as a JSON string.
    let decoded;
    let list = match list {
        Value::String(s) => {
            decoded = serde_json::from_str::<Value>(s)
                .map_err(|_| "`questions` must be an array of question objects".to_string())?;
            &decoded
        }
        other => other,
    };
    let list = list
        .as_array()
        .ok_or("`questions` must be an array of question objects")?;
    if list.is_empty() || list.len() > MAX_QUESTIONS {
        return Err(format!(
            "give 1 to {MAX_QUESTIONS} questions at once; there are {}",
            list.len()
        ));
    }
    list.iter()
        .enumerate()
        .map(|(i, q)| {
            let at = format!("questions[{i}]");
            let q: Question =
                serde_json::from_value(q.clone()).map_err(|e| format!("{at}: {e}"))?;
            tidy(q).map_err(|e| format!("{at}.{e}"))
        })
        .collect()
}

fn tidy(q: Question) -> Result<Question, String> {
    let question = q.question.trim().to_string();
    if question.is_empty() {
        return Err("question is empty".into());
    }
    let header = q
        .header
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    if let Some(h) = &header {
        let n = h.chars().count();
        if n > MAX_HEADER_CHARS {
            return Err(format!(
                "header is {n} characters; keep it to {MAX_HEADER_CHARS} or fewer"
            ));
        }
    }
    let n = q.options.len();
    if !(MIN_OPTIONS..=MAX_OPTIONS).contains(&n) {
        return Err(format!(
            "options must have {MIN_OPTIONS} to {MAX_OPTIONS} choices; there are {n} (the user can always \
             answer in their own words, so no \"Other\" choice is needed)"
        ));
    }
    let mut options: Vec<QuestionOption> = Vec::with_capacity(n);
    for (j, o) in q.options.into_iter().enumerate() {
        let label = o.label.trim().to_string();
        if label.is_empty() {
            return Err(format!("options[{j}].label is empty"));
        }
        if options.iter().any(|p| p.label == label) {
            return Err(format!("options[{j}].label `{label}` is given twice"));
        }
        let description = o
            .description
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty());
        options.push(QuestionOption { label, description });
    }
    Ok(Question {
        question,
        header,
        options,
        multiple: q.multiple,
    })
}

/// What the model is told: a line per question with what was chosen or said, or that the person declined when no
/// question got an answer. `one_choice_only` marks the questions allowing several choices that were asked where
/// only one could be taken.
pub fn result_text(
    questions: &[Question],
    answers: &[Option<QuestionAnswer>],
    one_choice_only: bool,
) -> String {
    let answered = |a: &&QuestionAnswer| {
        !a.selected.is_empty() || a.text.as_deref().is_some_and(|t| !t.trim().is_empty())
    };
    if !answers.iter().flatten().any(|a| answered(&a)) {
        return DECLINED.into();
    }
    questions
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let answer = answers.get(i).and_then(Option::as_ref).filter(answered);
            let said = match answer {
                None => "(no answer)".to_string(),
                Some(a) => {
                    let mut parts = Vec::new();
                    if !a.selected.is_empty() {
                        parts.push(a.selected.join(", "));
                    }
                    if let Some(t) = a.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                        parts.push(format!("\"{t}\" (in their own words)"));
                    }
                    parts.join("; ")
                }
            };
            let note = if one_choice_only && q.multiple && answer.is_some() {
                ONE_CHOICE_ONLY
            } else {
                ""
            };
            format!("\"{}\" → {said}{note}", q.question)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The options of a question asked as a permission request: one per choice, `q0`, `q1`… in order, then a skip.
pub fn permission_options(q: &Question) -> Vec<PermissionOption> {
    q.options
        .iter()
        .enumerate()
        .map(|(i, o)| PermissionOption {
            option_id: format!("q{i}"),
            name: o.label.clone(),
            kind: "allow_once".into(),
        })
        .chain(std::iter::once(PermissionOption {
            option_id: SKIP.into(),
            name: "Skip".into(),
            kind: "reject_once".into(),
        }))
        .collect()
}

/// The answer a permission request's outcome gives: the choice its option stands for, or none when the question
/// was skipped or dismissed.
pub fn permission_answer(q: &Question, outcome: &PermissionOutcome) -> Option<QuestionAnswer> {
    let PermissionOutcome::Selected { option_id } = outcome else {
        return None;
    };
    let i: usize = option_id.strip_prefix('q')?.parse().ok()?;
    let label = q.options.get(i)?.label.clone();
    Some(QuestionAnswer {
        selected: vec![label],
        text: None,
    })
}

/// The call as a permission request shows it: the question as its title and the choices' descriptions as its
/// content, for a client that shows only the option names on its buttons.
fn permission_request(
    session_id: &str,
    call_id: &str,
    q: &Question,
    args: &Value,
) -> RequestPermissionRequest {
    let title = match &q.header {
        Some(h) => format!("{h}: {}", q.question),
        None => q.question.clone(),
    };
    let described: Vec<String> = q
        .options
        .iter()
        .filter_map(|o| Some(format!("{}: {}", o.label, o.description.as_ref()?)))
        .collect();
    RequestPermissionRequest {
        session_id: session_id.into(),
        tool_call: ToolCallUpdate {
            tool_call_id: call_id.into(),
            title: Some(title),
            kind: Some(ToolKind::Other),
            status: Some(ToolCallStatus::Pending),
            content: (!described.is_empty()).then(|| {
                vec![ToolCallContent::Content {
                    content: ContentBlock::text(described.join("\n")),
                }]
            }),
            raw_input: Some(args.clone()),
            ..Default::default()
        },
        options: permission_options(q),
    }
}

impl Session {
    /// Runs a `question` call that [`Session::prepare`] let through: puts the questions to the person the way the
    /// client allows and gives back their answers.
    pub(crate) async fn run_question(
        &self,
        client: &Arc<dyn Client>,
        c: &ToolCallItem,
        args: &Value,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let questions = match parse(args) {
            Ok(q) => q,
            Err(e) => return ToolOutput::error(format!("invalid arguments: {e}")),
        };
        match client.asking() {
            Asking::Nobody => return ToolOutput::ok(NOBODY),
            Asking::Permission => {}
            Asking::Questions => {
                let req = QuestionRequest {
                    session_id: self.id.clone(),
                    tool_call_id: c.call_id.clone(),
                    questions: questions.clone(),
                    meta: None,
                };
                let resp = tokio::select! {
                    r = client.question(req) => r,
                    _ = cancel.cancelled() => return ToolOutput::error(CANCELLED),
                };
                match resp {
                    Ok(QuestionResponse::Answered { answers }) => {
                        let answers: Vec<Option<QuestionAnswer>> =
                            answers.into_iter().map(Some).collect();
                        return ToolOutput::ok(result_text(&questions, &answers, false));
                    }
                    Ok(QuestionResponse::Cancelled) if cancel.is_cancelled() => {
                        return ToolOutput::error(CANCELLED)
                    }
                    Ok(QuestionResponse::Cancelled) => return ToolOutput::ok(DECLINED),
                    // A client that claimed the method but does not take it is asked the other way.
                    Err(e) => tracing::warn!("asking with {NAME} failed, asking each question as a permission request: {e}"),
                }
            }
        }
        let mut answers: Vec<Option<QuestionAnswer>> = Vec::with_capacity(questions.len());
        for q in &questions {
            let req = permission_request(&self.id, &c.call_id, q, args);
            let resp = tokio::select! {
                r = client.request_permission(req) => r,
                _ = cancel.cancelled() => return ToolOutput::error(CANCELLED),
            };
            match resp {
                Ok(r) => match r.outcome {
                    PermissionOutcome::Cancelled if cancel.is_cancelled() => {
                        return ToolOutput::error(CANCELLED)
                    }
                    // Dismissed: the rest are not asked either.
                    PermissionOutcome::Cancelled => break,
                    outcome => answers.push(permission_answer(q, &outcome)),
                },
                Err(e) => {
                    tracing::warn!("a question could not be asked: {e}");
                    break;
                }
            }
        }
        ToolOutput::ok(result_text(&questions, &answers, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(text: &str, labels: &[&str], multiple: bool) -> Question {
        Question {
            question: text.into(),
            header: None,
            options: labels
                .iter()
                .map(|l| QuestionOption {
                    label: (*l).into(),
                    description: None,
                })
                .collect(),
            multiple,
        }
    }

    #[test]
    fn questions_are_checked_with_errors_that_say_where() {
        let ok = json!({"questions": [{"question": " Which? ", "header": " DB ", "options": [
            {"label": "a", "description": " first "}, {"label": "b", "description": ""}]}]});
        let q = parse(&ok).unwrap();
        assert_eq!(q[0].question, "Which?");
        assert_eq!(q[0].header.as_deref(), Some("DB"));
        assert_eq!(q[0].options[0].description.as_deref(), Some("first"));
        assert_eq!(q[0].options[1].description, None);
        assert!(!q[0].multiple);
        // The array sent as a string is read too.
        let as_string = json!({"questions": ok["questions"].to_string()});
        assert_eq!(parse(&as_string).unwrap(), q);

        let err = |v: Value| parse(&v).unwrap_err();
        assert!(err(json!({})).contains("`questions` is missing"));
        assert!(err(json!({"questions": {}})).contains("must be an array"));
        assert!(err(json!({"questions": []})).contains("1 to 4"));
        let one = json!({"question": "q?", "options": [{"label": "a"}, {"label": "b"}]});
        assert!(err(json!({"questions": vec![one.clone(); 5]})).contains("there are 5"));
        assert!(err(
            json!({"questions": [one.clone(), {"question": "q?", "options": [{"label": "a"}]}]})
        )
        .starts_with("questions[1].options must have 2 to 6"));
        assert!(
            err(json!({"questions": [{"question": "  ", "options": one["options"]}]}))
                .contains("questions[0].question is empty")
        );
        assert!(err(json!({"questions": [{"question": "q?", "header": "x".repeat(31), "options": one["options"]}]}))
            .contains("header is 31 characters"));
        assert!(err(
            json!({"questions": [{"question": "q?", "options": [{"label": "a"}, {"label": " a"}]}]})
        )
        .contains("options[1].label `a` is given twice"));
        assert!(err(
            json!({"questions": [{"question": "q?", "options": [{"label": "a"}, {"label": ""}]}]})
        )
        .contains("options[1].label is empty"));
        assert!(err(json!({"questions": [{"question": "q?"}]})).contains("missing field `options`"));
        let seven: Vec<Value> = (0..7).map(|i| json!({"label": i.to_string()})).collect();
        assert!(
            err(json!({"questions": [{"question": "q?", "options": seven}]}))
                .contains("there are 7")
        );
    }

    #[test]
    fn answers_become_a_line_per_question() {
        let qs = [
            question("Which database?", &["Postgres", "SQLite"], false),
            question("Which extras?", &["Auth", "Search", "Admin"], true),
            question("Anything else?", &["No", "Yes"], false),
        ];
        let answers = [
            Some(QuestionAnswer {
                selected: vec!["SQLite".into()],
                text: None,
            }),
            Some(QuestionAnswer {
                selected: vec!["Auth".into(), "Admin".into()],
                text: Some(" only basic ".into()),
            }),
            Some(QuestionAnswer {
                selected: vec![],
                text: Some("  ".into()),
            }),
        ];
        assert_eq!(
            result_text(&qs, &answers, false),
            "\"Which database?\" → SQLite\n\
             \"Which extras?\" → Auth, Admin; \"only basic\" (in their own words)\n\
             \"Anything else?\" → (no answer)"
        );
        let typed = [Some(QuestionAnswer {
            selected: vec![],
            text: Some("use both".into()),
        })];
        assert_eq!(
            result_text(&qs[..1], &typed, false),
            "\"Which database?\" → \"use both\" (in their own words)"
        );
        assert_eq!(result_text(&qs, &[None, None], false), DECLINED);
        assert_eq!(result_text(&qs, &[], false), DECLINED);
    }

    #[test]
    fn a_permission_answer_is_the_choice_its_option_stands_for() {
        let q = question("Which?", &["Postgres", "SQLite"], true);
        let options = permission_options(&q);
        let ids: Vec<(&str, &str, &str)> = options
            .iter()
            .map(|o| (o.option_id.as_str(), o.name.as_str(), o.kind.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("q0", "Postgres", "allow_once"),
                ("q1", "SQLite", "allow_once"),
                ("skip", "Skip", "reject_once")
            ]
        );
        let picked = |id: &str| {
            permission_answer(
                &q,
                &PermissionOutcome::Selected {
                    option_id: id.into(),
                },
            )
        };
        assert_eq!(picked("q1").unwrap().selected, ["SQLite"]);
        assert_eq!(picked("skip"), None);
        assert_eq!(picked("q9"), None);
        assert_eq!(picked("allow"), None);
        assert_eq!(permission_answer(&q, &PermissionOutcome::Cancelled), None);
        // Several choices were allowed but only one could be taken: the model is told.
        let answers = [picked("q1")];
        assert_eq!(
            result_text(std::slice::from_ref(&q), &answers, true),
            "\"Which?\" → SQLite (only one choice could be taken here)"
        );
    }

    #[test]
    fn the_title_is_the_first_question() {
        let t = QuestionTool;
        assert_eq!(t.title(&json!({})), "Question");
        assert_eq!(
            t.title(&json!({"questions": [{"question": "Which?"}, {"question": "And?"}]})),
            "Which? (+1 more)"
        );
        assert!(t
            .title(&json!({"questions": [{"question": "é".repeat(150)}]}))
            .ends_with('…'));
    }
}
