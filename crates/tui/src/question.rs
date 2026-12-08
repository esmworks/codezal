//! The model's questions (`_codezal/session/question`), put to the person one after another: each choice on a
//! numbered row with what it means, a last row to answer in their own words, Space to take several choices where
//! the question allows it, Enter to answer and Esc to dismiss them all.

use codezal_protocol::{Question, QuestionAnswer, QuestionResponse};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// What the person has answered so far and where they are.
pub struct Form {
    pub questions: Vec<Question>,
    /// The question on screen.
    pub at: usize,
    answers: Vec<QuestionAnswer>,
    /// The row the cursor is on: a choice, or the own-answer row after the last one.
    pub selected: usize,
    /// The choices taken so far, for a question allowing several.
    pub chosen: Vec<bool>,
    /// Whether keys go to the own-answer field.
    pub typing: bool,
    pub text: String,
}

/// What a key did.
#[derive(Debug, PartialEq)]
pub enum Step {
    Stay,
    Done(QuestionResponse),
}

impl Form {
    pub fn new(questions: Vec<Question>) -> Form {
        let mut f = Form {
            questions,
            at: 0,
            answers: Vec::new(),
            selected: 0,
            chosen: Vec::new(),
            typing: false,
            text: String::new(),
        };
        f.reset();
        f
    }

    pub fn question(&self) -> Option<&Question> {
        self.questions.get(self.at)
    }

    /// The own-answer row's place, after the choices.
    pub fn own_row(&self) -> usize {
        self.question().map_or(0, |q| q.options.len())
    }

    fn reset(&mut self) {
        self.selected = 0;
        self.chosen = vec![false; self.own_row()];
        self.typing = false;
        self.text.clear();
    }

    fn multiple(&self) -> bool {
        self.question().is_some_and(|q| q.multiple)
    }

    /// Records the answer to the question on screen and goes on to the next, or ends.
    fn answer(&mut self, answer: QuestionAnswer) -> Step {
        self.answers.push(answer);
        self.at += 1;
        if self.at >= self.questions.len() {
            return Step::Done(QuestionResponse::Answered {
                answers: std::mem::take(&mut self.answers),
            });
        }
        self.reset();
        Step::Stay
    }

    fn chosen_labels(&self) -> Vec<String> {
        let Some(q) = self.question() else {
            return Vec::new();
        };
        q.options
            .iter()
            .zip(&self.chosen)
            .filter(|(_, c)| **c)
            .map(|(o, _)| o.label.clone())
            .collect()
    }

    fn toggle(&mut self, i: usize) {
        if let Some(mark) = self.chosen.get_mut(i) {
            *mark = !*mark;
        }
    }

    /// Takes choice `i`: answers a question with one choice, or toggles it in one with several.
    fn pick(&mut self, i: usize) -> Step {
        let Some(label) = self
            .question()
            .and_then(|q| q.options.get(i))
            .map(|o| o.label.clone())
        else {
            return Step::Stay;
        };
        self.selected = i;
        if self.multiple() {
            self.toggle(i);
            return Step::Stay;
        }
        self.answer(QuestionAnswer {
            selected: vec![label],
            text: None,
        })
    }

    /// Text pasted: into the own-answer field, on one line.
    pub fn paste(&mut self, text: &str) {
        self.selected = self.own_row();
        self.typing = true;
        self.text
            .push_str(&text.lines().collect::<Vec<_>>().join(" "));
    }

    pub fn key(&mut self, key: KeyEvent) -> Step {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let rows = self.own_row() + 1;
        if self.typing {
            match key.code {
                KeyCode::Enter if !self.text.trim().is_empty() => {
                    let selected = if self.multiple() {
                        self.chosen_labels()
                    } else {
                        Vec::new()
                    };
                    let text = Some(self.text.trim().to_string());
                    return self.answer(QuestionAnswer { selected, text });
                }
                KeyCode::Esc => self.typing = false,
                KeyCode::Up => {
                    self.typing = false;
                    self.selected = self.own_row().saturating_sub(1);
                }
                KeyCode::Backspace => {
                    if self.text.pop().is_none() {
                        self.typing = false;
                    }
                }
                KeyCode::Char('u') if ctrl => self.text.clear(),
                KeyCode::Char(c) if !ctrl => self.text.push(c),
                _ => {}
            }
            return Step::Stay;
        }
        match key.code {
            KeyCode::Esc => return Step::Done(QuestionResponse::Cancelled),
            KeyCode::Up => self.selected = self.selected.checked_sub(1).unwrap_or(rows - 1),
            KeyCode::Down => self.selected = (self.selected + 1) % rows,
            KeyCode::Enter | KeyCode::Char(' ') if self.selected == self.own_row() => {
                self.typing = true
            }
            KeyCode::Char(' ') if self.multiple() => {
                self.toggle(self.selected);
            }
            KeyCode::Enter if self.multiple() => {
                // Nothing marked: the row under the cursor is the answer.
                if !self.chosen.contains(&true) {
                    if let Some(mark) = self.chosen.get_mut(self.selected) {
                        *mark = true;
                    }
                }
                let selected = self.chosen_labels();
                return self.answer(QuestionAnswer {
                    selected,
                    text: None,
                });
            }
            KeyCode::Enter => return self.pick(self.selected),
            KeyCode::Char(c) if !ctrl && c.is_ascii_digit() && c != '0' => {
                let i = c as usize - '1' as usize;
                return self.pick(i);
            }
            // Typing anything else starts an answer in the person's own words.
            KeyCode::Char(c) if !ctrl && !c.is_whitespace() => {
                self.selected = self.own_row();
                self.typing = true;
                self.text.push(c);
            }
            _ => {}
        }
        Step::Stay
    }

    /// The keys the question on screen takes, for its last line.
    pub fn hints(&self) -> String {
        if self.typing {
            return "Enter answer · Esc back to the choices".into();
        }
        let n = self.own_row();
        if self.multiple() {
            format!("↑↓ move · Space or 1-{n} mark · Enter answer · Esc dismiss")
        } else {
            format!("↑↓ choose · Enter or 1-{n} answer · type your own · Esc dismiss")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codezal_protocol::QuestionOption;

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

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn typed(f: &mut Form, text: &str) {
        for c in text.chars() {
            assert_eq!(f.key(key(KeyCode::Char(c))), Step::Stay);
        }
    }

    fn answer(selected: &[&str], text: Option<&str>) -> QuestionAnswer {
        QuestionAnswer {
            selected: selected.iter().map(|s| s.to_string()).collect(),
            text: text.map(str::to_string),
        }
    }

    #[test]
    fn questions_are_answered_one_after_another() {
        let mut f = Form::new(vec![
            question("Which?", &["a", "b", "c"], false),
            question("Extras?", &["x", "y", "z"], true),
            question("Name?", &["n1", "n2"], false),
        ]);
        // A number answers a question with one choice at once.
        assert_eq!(f.key(key(KeyCode::Char('2'))), Step::Stay);
        assert_eq!(f.at, 1);
        // Several: marked with Space and numbers, answered with Enter.
        f.key(key(KeyCode::Char(' ')));
        f.key(key(KeyCode::Char('3')));
        f.key(key(KeyCode::Char('3')));
        f.key(key(KeyCode::Char('2')));
        assert_eq!(f.chosen, [true, true, false]);
        assert_eq!(f.key(key(KeyCode::Enter)), Step::Stay);
        assert_eq!(f.at, 2);
        // The last row is the person's own answer; Esc there goes back to the choices, not away.
        f.key(key(KeyCode::Up));
        assert_eq!(f.selected, f.own_row());
        f.key(key(KeyCode::Enter));
        assert!(f.typing);
        typed(&mut f, "mine");
        f.key(key(KeyCode::Esc));
        assert!(!f.typing);
        f.key(key(KeyCode::Enter));
        f.key(key(KeyCode::Backspace));
        typed(&mut f, "d!");
        assert_eq!(
            f.key(key(KeyCode::Enter)),
            Step::Done(QuestionResponse::Answered {
                answers: vec![
                    answer(&["b"], None),
                    answer(&["x", "y"], None),
                    answer(&[], Some("mind!")),
                ]
            })
        );
    }

    #[test]
    fn typing_starts_an_own_answer_and_an_empty_one_is_not_sent() {
        let mut f = Form::new(vec![question("Which?", &["a", "b"], false)]);
        typed(&mut f, "neither");
        assert!(f.typing && f.selected == 2);
        let ctrl_u = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        f.key(ctrl_u);
        assert_eq!(f.key(key(KeyCode::Enter)), Step::Stay);
        f.paste("both\nof them");
        assert_eq!(
            f.key(key(KeyCode::Enter)),
            Step::Done(QuestionResponse::Answered {
                answers: vec![answer(&[], Some("both of them"))]
            })
        );
    }

    #[test]
    fn enter_with_nothing_marked_takes_the_row_under_the_cursor_and_esc_dismisses() {
        let mut f = Form::new(vec![question("Extras?", &["x", "y"], true)]);
        f.key(key(KeyCode::Down));
        assert_eq!(
            f.key(key(KeyCode::Enter)),
            Step::Done(QuestionResponse::Answered {
                answers: vec![answer(&["y"], None)]
            })
        );
        let mut f = Form::new(vec![question("Which?", &["a", "b"], false)]);
        f.key(key(KeyCode::Char('9')));
        assert_eq!(f.at, 0);
        assert_eq!(
            f.key(key(KeyCode::Esc)),
            Step::Done(QuestionResponse::Cancelled)
        );
    }
}
