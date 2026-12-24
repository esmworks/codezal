//! Answering the agent's requests for permission and the model's questions.

use super::*;

/// The answer for the option of this kind. A key for an option the agent did not offer (no "always" for a
/// command it cannot remember) gives none, rather than turning into a refusal; declining always answers.
pub(super) fn permission_answer(
    options: &[PermissionOption],
    kind: &str,
) -> Option<PermissionOutcome> {
    match options.iter().find(|o| o.kind == kind) {
        Some(o) => Some(PermissionOutcome::Selected {
            option_id: o.option_id.clone(),
        }),
        None if kind == "reject_once" => Some(PermissionOutcome::Cancelled),
        None => None,
    }
}

/// Exposed for the view.
impl Permission {
    /// What is asked, as a question about the kind of call: a subagent's says so, since its call is not on screen
    /// as a call of its own.
    pub fn question(&self) -> String {
        let call = &self.request.tool_call;
        let question = match call.kind {
            Some(ToolKind::Execute) => "Run this command?",
            Some(ToolKind::Edit | ToolKind::Move) => "Make this change?",
            Some(ToolKind::Delete) => "Delete this?",
            Some(ToolKind::Read | ToolKind::Search) => "Read this?",
            Some(ToolKind::Fetch) => "Fetch this?",
            _ => "Allow this?",
        };
        if parent_call(call.meta.as_ref()).is_some() {
            format!("A subagent asks: {question}")
        } else {
            question.to_string()
        }
    }

    /// What the question is about, whole: a command with all of its lines, as the call's title keeps only its
    /// first; otherwise the call's title, with how much an edit changes.
    pub fn subject(&self) -> String {
        let call = &self.request.tool_call;
        let command = call
            .raw_input
            .as_ref()
            .and_then(|i| i.get("command"))
            .and_then(Value::as_str)
            .filter(|_| call.kind == Some(ToolKind::Execute));
        match command {
            Some(c) => c.trim().to_string(),
            None => self.title().trim_end_matches(" (subagent)").to_string(),
        }
    }

    /// The answers, in the order they are listed and numbered, each with the kind of option it gives: yes, yes
    /// and remember it, no, no and remember it. Those the agent did not offer are left out, but "no" always
    /// answers.
    pub fn choices(&self) -> Vec<(String, &'static str)> {
        let named = |kind: &'static str, head: &str| {
            self.option(kind).map(|o| {
                let name = o.name.trim();
                let mut lower = name.chars();
                let name = match lower.next() {
                    Some(c) => c.to_lowercase().chain(lower).collect::<String>(),
                    None => String::new(),
                };
                (format!("{head}, {name}"), kind)
            })
        };
        [
            Some(("Yes".to_string(), "allow_once")),
            named("allow_always", "Yes"),
            Some(("No".to_string(), "reject_once")),
            named("reject_always", "No"),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn title(&self) -> String {
        let call = &self.request.tool_call;
        let title = call
            .title
            .clone()
            .unwrap_or_else(|| call.tool_call_id.clone());
        // How much an edit changes, as its lines are shown on the call above.
        let title = match update_diff(call).map(|c| c.counts()) {
            Some(counts) if !counts.is_empty() => format!("{title} ({counts})"),
            _ => title,
        };
        // A subagent's question: say so, since its call is not on screen as a call of its own.
        if parent_call(call.meta.as_ref()).is_some() {
            format!("{title} (subagent)")
        } else {
            title
        }
    }

    /// Why the agent asks, when it says: auto mode gives the reason its reviewer did not let the call run.
    pub fn reason(&self) -> Option<String> {
        self.request
            .tool_call
            .meta
            .as_ref()?
            .pointer("/codezal/askReason")?
            .as_str()
            .map(str::to_string)
            .filter(|r| !r.trim().is_empty())
    }

    pub fn option(&self, kind: &str) -> Option<&PermissionOption> {
        self.request.options.iter().find(|o| o.kind == kind)
    }
}

impl App {
    /// Moves the answer chosen with ↑ and ↓, staying within the list.
    pub(super) fn move_permission(&mut self, step: isize) {
        if let Some(p) = &mut self.permission {
            let last = p.choices().len().saturating_sub(1);
            p.selected = p.selected.saturating_add_signed(step).min(last);
        }
    }

    /// Gives the answer numbered `n`, or with `None` the one chosen with ↑ and ↓.
    pub(super) fn choose_permission(&mut self, n: Option<usize>) {
        let Some(p) = &self.permission else {
            return;
        };
        let kind = p
            .choices()
            .get(n.unwrap_or(p.selected))
            .map(|(_, kind)| *kind);
        if let Some(kind) = kind {
            self.answer_permission(kind);
        }
    }

    pub(super) fn answer_permission(&mut self, kind: &str) {
        let Some(outcome) = self
            .permission
            .as_ref()
            .and_then(|p| permission_answer(&p.request.options, kind))
        else {
            return;
        };
        if let Some(p) = self.permission.take() {
            let _ = p.reply.send(RequestPermissionResponse::from(outcome));
        }
    }
}

impl Asked {
    /// Whether a subagent asks, whose call is not on screen as a call of its own.
    pub fn asked_by_subagent(&self) -> bool {
        parent_call(self.request.meta.as_ref()).is_some()
    }
}

impl App {
    /// A key for the model's questions: the form takes it, and once it is answered or dismissed the answer goes.
    pub(super) fn on_question_key(&mut self, key: KeyEvent) {
        let Some(q) = &mut self.question else {
            return;
        };
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            // The cancel goes out before the dismissal, so the agent ends the turn rather than telling the model
            // the person declined and going on.
            self.stop();
            self.answer_question(QuestionResponse::Cancelled);
            return;
        }
        if let crate::question::Step::Done(answer) = q.form.key(key) {
            self.answer_question(answer);
        }
    }

    pub(super) fn answer_question(&mut self, answer: QuestionResponse) {
        if let Some(q) = self.question.take() {
            let _ = q.reply.send(answer);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn option(id: &str, kind: &str) -> PermissionOption {
        PermissionOption {
            option_id: id.into(),
            name: id.into(),
            kind: kind.into(),
        }
    }

    /// A question about a call of `kind` with these options, as the agent sends it.
    pub(crate) fn asking(
        kind: ToolKind,
        title: &str,
        input: Value,
        options: Vec<PermissionOption>,
    ) -> Permission {
        Permission {
            request: RequestPermissionRequest {
                session_id: "s".into(),
                tool_call: codezal_protocol::ToolCallUpdate {
                    tool_call_id: "c".into(),
                    title: Some(title.into()),
                    kind: Some(kind),
                    raw_input: Some(input),
                    ..Default::default()
                },
                options,
            },
            reply: oneshot::channel().0,
            selected: 0,
        }
    }

    #[test]
    fn a_question_names_what_it_asks_and_numbers_plain_answers() {
        let p = asking(
            ToolKind::Execute,
            "cd /x && make",
            json!({"command": "cd /x && make\nmake install"}),
            vec![
                option("allow", "allow_once"),
                PermissionOption {
                    option_id: "allow-always".into(),
                    name: "Always allow `make *`".into(),
                    kind: "allow_always".into(),
                },
                option("reject", "reject_once"),
                PermissionOption {
                    option_id: "reject-always".into(),
                    name: "Never allow `make *`".into(),
                    kind: "reject_always".into(),
                },
            ],
        );
        assert_eq!(p.question(), "Run this command?");
        // The whole command, though the call's title keeps only its first line.
        assert_eq!(p.subject(), "cd /x && make\nmake install");
        let labels: Vec<String> = p.choices().into_iter().map(|(l, _)| l).collect();
        assert_eq!(
            labels,
            [
                "Yes",
                "Yes, always allow `make *`",
                "No",
                "No, never allow `make *`"
            ]
        );
        // Without the options to remember, two answers; "no" is there even when the agent left it out.
        let p = asking(
            ToolKind::Edit,
            "Edit a.rs",
            json!({}),
            vec![option("allow", "allow_once")],
        );
        assert_eq!(p.question(), "Make this change?");
        assert_eq!(p.subject(), "Edit a.rs");
        let kinds: Vec<&str> = p.choices().into_iter().map(|(_, k)| k).collect();
        assert_eq!(kinds, ["allow_once", "reject_once"]);
    }

    #[test]
    fn a_key_for_an_option_not_offered_does_nothing() {
        let without_always = [
            option("allow", "allow_once"),
            option("reject", "reject_once"),
        ];
        assert_eq!(permission_answer(&without_always, "allow_always"), None);
        assert_eq!(
            permission_answer(&without_always, "allow_once"),
            Some(PermissionOutcome::Selected {
                option_id: "allow".into()
            })
        );
        let only_allow = [option("allow", "allow_once")];
        assert_eq!(
            permission_answer(&only_allow, "reject_once"),
            Some(PermissionOutcome::Cancelled)
        );
    }
}
