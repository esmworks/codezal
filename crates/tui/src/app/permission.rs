//! Answering the agent's requests for permission.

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

    pub fn option(&self, kind: &str) -> Option<&PermissionOption> {
        self.request.options.iter().find(|o| o.kind == kind)
    }
}

impl App {
    pub(super) fn answer_permission(&mut self, kind: &str) {
        let Some(outcome) = self
            .permission
            .as_ref()
            .and_then(|p| permission_answer(&p.request.options, kind))
        else {
            return;
        };
        if let Some(p) = self.permission.take() {
            let _ = p.reply.send(RequestPermissionResponse { outcome });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(id: &str, kind: &str) -> PermissionOption {
        PermissionOption {
            option_id: id.into(),
            name: id.into(),
            kind: kind.into(),
        }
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
