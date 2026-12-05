//! What is on screen, from the bottom up: one page, the pickers opened over it, and a permission request over
//! everything. Keys, paste, the wheel and drawing all ask `App::top` which of them is on top, so they cannot
//! disagree about it.

use super::*;

/// What fills the screen under the pickers. Only one at a time: opening one replaces the other.
pub enum Page {
    Transcript,
    /// A subagent's work.
    Subagent(SubView),
    /// A background command's output.
    Job(crate::jobs::JobView),
}

/// The layer that takes keys, paste and the wheel, and is drawn over the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Top {
    /// A permission request: the agent waits on it, so it comes before a picker, which waits under it.
    Permission,
    /// The model's questions, which the agent waits on too.
    Question,
    Picker,
    Transcript,
    Subagent,
    Job,
}

/// The layer on top, given whether a permission request, the model's questions and a picker are open, and the
/// page.
pub(super) fn top(permission: bool, question: bool, picker: bool, page: &Page) -> Top {
    if permission {
        Top::Permission
    } else if question {
        Top::Question
    } else if picker {
        Top::Picker
    } else {
        match page {
            Page::Transcript => Top::Transcript,
            Page::Subagent(_) => Top::Subagent,
            Page::Job(_) => Top::Job,
        }
    }
}

impl App {
    pub fn top(&self) -> Top {
        top(
            self.permission.is_some(),
            self.question.is_some(),
            !self.picker.is_empty(),
            &self.page,
        )
    }

    pub fn sub_view(&self) -> Option<&SubView> {
        match &self.page {
            Page::Subagent(v) => Some(v),
            _ => None,
        }
    }

    pub fn job_view(&self) -> Option<&crate::jobs::JobView> {
        match &self.page {
            Page::Job(v) => Some(v),
            _ => None,
        }
    }

    /// Goes back to the transcript from a subagent's work; any other page stays.
    pub(super) fn close_sub_view(&mut self) {
        if matches!(self.page, Page::Subagent(_)) {
            self.page = Page::Transcript;
        }
    }

    /// Goes back to the transcript from a background command's output; any other page stays.
    pub(super) fn close_job_view(&mut self) {
        if matches!(self.page, Page::Job(_)) {
            self.page = Page::Transcript;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> Page {
        Page::Job(crate::jobs::JobView {
            id: "j".into(),
            session: None,
            lines: Vec::new(),
            note: None,
        })
    }

    #[test]
    fn a_permission_request_is_on_top_of_a_picker_and_any_page() {
        for page in [Page::Transcript, job()] {
            assert_eq!(top(true, true, true, &page), Top::Permission);
            assert_eq!(top(true, false, false, &page), Top::Permission);
        }
    }

    #[test]
    fn the_models_questions_are_on_top_of_a_picker_and_any_page() {
        for page in [Page::Transcript, job()] {
            assert_eq!(top(false, true, true, &page), Top::Question);
            assert_eq!(top(false, true, false, &page), Top::Question);
        }
    }

    #[test]
    fn a_picker_is_on_top_of_the_page_it_was_opened_over() {
        assert_eq!(top(false, false, true, &Page::Transcript), Top::Picker);
        assert_eq!(top(false, false, true, &job()), Top::Picker);
    }

    #[test]
    fn with_nothing_over_it_the_page_is_on_top() {
        assert_eq!(top(false, false, false, &Page::Transcript), Top::Transcript);
        assert_eq!(top(false, false, false, &job()), Top::Job);
    }
}
