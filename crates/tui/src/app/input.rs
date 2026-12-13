//! Keys, the mouse, pasting, and the input line with its menus.

use super::*;

/// Where the cursor goes on ↑ in a message of several lines (the same column of the line above, or its end), or
/// `None` on the first line. Positions count characters.
pub(super) fn line_above(input: &str, cursor: usize) -> Option<usize> {
    let before: String = input.chars().take(cursor).collect();
    let line_start = before.rfind('\n')?;
    let col = before[line_start + 1..].chars().count();
    let prev_start = before[..line_start].rfind('\n').map_or(0, |i| i + 1);
    let prev_len = before[prev_start..line_start].chars().count();
    Some(before[..prev_start].chars().count() + col.min(prev_len))
}

/// Where the cursor goes on ↓ in a message of several lines, or `None` on the last line.
pub(super) fn line_below(input: &str, cursor: usize) -> Option<usize> {
    let chars: Vec<char> = input.chars().collect();
    let cursor = cursor.min(chars.len());
    let after: String = chars.iter().skip(cursor).collect();
    let line_end = after.find('\n')?;
    let before: String = chars.iter().take(cursor).collect();
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count());
    let next_len = after
        .get(line_end + 1..)
        .unwrap_or_default()
        .split('\n')
        .next()
        .map_or(0, |l| l.chars().count());
    Some(cursor + after.get(..line_end).unwrap_or_default().chars().count() + 1 + col.min(next_len))
}

/// Lines the wheel moves per event. Local macOS terminals send one event per line, already sped up by the
/// system; elsewhere, and over SSH, an event is one notch.
/// The cell nearest `at` inside `area`: a drag past the transcript's edge selects up to that edge.
pub(super) fn clamp(at: Position, area: Rect) -> Position {
    let right = (area.x + area.width).saturating_sub(1).max(area.x);
    let bottom = (area.y + area.height).saturating_sub(1).max(area.y);
    Position::new(at.x.clamp(area.x, right), at.y.clamp(area.y, bottom))
}

pub(super) fn wheel_lines() -> u16 {
    let ssh = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some());
    if cfg!(target_os = "macos") && !ssh {
        1
    } else {
        3
    }
}

/// What the command list did with a key.
pub(super) enum MenuKey {
    /// Nothing: the key does what it does without the list.
    Pass,
    Used,
    /// A command that needs nothing more was chosen; it runs now.
    Run,
}

impl App {
    /// ↑: the line above in a message of several lines; on the first line, the message typed before (in an empty
    /// input, or while going through them), or else the start of the input. The transcript scrolls with the wheel
    /// and PgUp/PgDn only.
    pub(super) fn up(&mut self) {
        if let Some(to) = line_above(&self.composer.input, self.composer.cursor) {
            self.composer.cursor = to;
        } else if self.composer.input.is_empty()
            || self.composer.history.browsing(&self.composer.input)
        {
            if let Some(text) = self.composer.history.older(&self.composer.input) {
                self.recall(text);
            }
        } else {
            self.composer.cursor = 0;
        }
    }

    /// ↓: the line below in a message of several lines; on the last line, the message typed after the one shown,
    /// or else the end of the input.
    pub(super) fn down(&mut self) {
        if let Some(to) = line_below(&self.composer.input, self.composer.cursor) {
            self.composer.cursor = to;
        } else if let Some(text) = self.composer.history.newer(&self.composer.input) {
            self.recall(text);
        } else if self.composer.input.is_empty() && self.entries.iter().any(Entry::is_subagent) {
            self.open_agents();
        } else {
            self.composer.cursor = self.composer.input.chars().count();
        }
    }

    /// Shows a message typed before in the input. A command is shown without its list, which would take the next
    /// ↑ or ↓; typing opens the list again.
    pub(super) fn recall(&mut self, text: String) {
        self.set_input(text);
        self.composer.menu_hidden = true;
    }

    pub(super) async fn on_term(&mut self, ev: TermEvent) {
        match &ev {
            TermEvent::FocusGained | TermEvent::FocusLost => {
                self.notifier.focus(matches!(ev, TermEvent::FocusGained));
                return;
            }
            // The person is at the UI: what waits next is a new wait to tell of. A mouse merely passing over
            // the window is not them.
            TermEvent::Key(_) | TermEvent::Paste(_) => self.notifier.seen(),
            TermEvent::Mouse(m) if m.kind != MouseEventKind::Moved => self.notifier.seen(),
            _ => {}
        }
        // The wheel moves the picker on top; under a permission request the picker is not drawn, so the wheel
        // scrolls the page, as it does when no picker is open.
        if let (TermEvent::Mouse(m), Top::Picker) = (&ev, self.top()) {
            let code = match m.kind {
                MouseEventKind::ScrollUp => KeyCode::Up,
                MouseEventKind::ScrollDown => KeyCode::Down,
                _ => return,
            };
            if let Some(top) = self.picker.last_mut() {
                top.key(KeyEvent::new(code, KeyModifiers::NONE), 0);
            }
            return;
        }
        if let TermEvent::Mouse(m) = &ev {
            let at = Position::new(m.column, m.row);
            match m.kind {
                MouseEventKind::ScrollUp => {
                    self.selection = None;
                    self.scroll(wheel_lines() as isize);
                }
                MouseEventKind::ScrollDown => {
                    self.selection = None;
                    self.scroll(-(wheel_lines() as isize));
                }
                // A click without a drag on the "Jump to latest" bar goes there, on any page that shows it.
                MouseEventKind::Up(MouseButton::Left)
                    if self.selection.is_some_and(|s| s.head == s.anchor)
                        && self.latest.get().is_some_and(|r| r.contains(at)) =>
                {
                    self.selection = None;
                    self.jump_to_latest();
                }
                // A click without a drag on a subagent's row opens its work; on a group, opens or closes it.
                MouseEventKind::Up(MouseButton::Left)
                    if matches!(self.top(), Top::Transcript | Top::Subagent)
                        && self.selection.is_some_and(|s| s.head == s.anchor) =>
                {
                    self.selection = None;
                    let area = self.transcript.get();
                    let row = at.y.saturating_sub(area.y) as usize;
                    let target = area
                        .contains(at)
                        .then(|| self.targets.borrow().get(row).cloned())
                        .flatten()
                        .flatten();
                    match target {
                        Some(Target::Subagent(call)) => self.open_subagent(call),
                        Some(Target::Toggle(key)) => {
                            if !self.open.remove(&key) {
                                self.open.insert(key.clone());
                            }
                            // The group's first row on screen stays where it is.
                            let want = Some(Target::Toggle(key.clone()));
                            let top = self.targets.borrow().iter().position(|t| *t == want);
                            *self.hold.borrow_mut() = Some((key, top.unwrap_or(row)));
                        }
                        None => {}
                    }
                }
                // A click on the running turn's plan opens or closes it.
                MouseEventKind::Down(MouseButton::Left)
                    if self.plan_bar.get().is_some_and(|r| r.contains(at)) =>
                {
                    self.plan_open = !self.plan_open;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    self.selection = self.transcript.get().contains(at).then_some(Selection {
                        anchor: at,
                        head: at,
                        copy: false,
                    });
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Some(s) = &mut self.selection {
                        s.head = clamp(at, self.transcript.get());
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => match &mut self.selection {
                    // A click without a drag selects nothing.
                    Some(s) if s.head == s.anchor => self.selection = None,
                    Some(s) => s.copy = true,
                    None => {}
                },
                _ => {}
            }
            return;
        }
        if let TermEvent::Resize(..) = ev {
            self.selection = None;
            return;
        }
        if let TermEvent::Paste(text) = &ev {
            match self.top() {
                Top::Permission => {}
                Top::Question => {
                    if let Some(q) = &mut self.question {
                        q.form.paste(text);
                    }
                }
                Top::Picker => {
                    if let Some(top) = self.picker.last_mut() {
                        top.paste(text);
                    }
                }
                Top::Transcript | Top::Subagent | Top::Job => {
                    self.paste(&text.replace("\r\n", "\n").replace('\r', "\n"))
                }
            }
            return;
        }
        let TermEvent::Key(key) = ev else { return };
        if key.kind != KeyEventKind::Press {
            return;
        }
        self.selection = None;
        match self.top() {
            Top::Permission => match key.code {
                KeyCode::Up => self.move_permission(-1),
                KeyCode::Down => self.move_permission(1),
                KeyCode::Enter => self.choose_permission(None),
                KeyCode::Char(c @ '1'..='9') => {
                    self.choose_permission(Some(c as usize - '1' as usize))
                }
                KeyCode::Char('y') => self.answer_permission("allow_once"),
                KeyCode::Char('a') => self.answer_permission("allow_always"),
                KeyCode::Char('n') | KeyCode::Esc => self.answer_permission("reject_once"),
                KeyCode::Char('d') => self.answer_permission("reject_always"),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.answer_permission("reject_once");
                    self.stop();
                }
                _ => {}
            },
            Top::Question => self.on_question_key(key),
            Top::Picker => self.on_picker_key(key).await,
            Top::Subagent => self.on_view_key(key),
            Top::Job => self.on_job_key(key),
            Top::Transcript => self.on_key(key).await,
        }
    }

    pub(super) fn copy(&mut self, text: &str) {
        if let Some(s) = &mut self.selection {
            s.copy = false;
        }
        if text.is_empty() {
            return;
        }
        crate::clipboard::copy(text);
        let n = text.chars().count();
        let note = format!(
            "copied {n} char{} to clipboard",
            if n == 1 { "" } else { "s" }
        );
        self.flash = Some((note, tokio::time::Instant::now() + FLASH));
    }

    /// What is listed above the input: the commands that match the `/` word being typed, or the files that match
    /// the `@` word the cursor is in, or nothing.
    pub fn menu(&self) -> Vec<crate::slash::Item> {
        if self.composer.menu_hidden || self.search.is_some() {
            return Vec::new();
        }
        if !self.composer.input.contains('\n') {
            let hidden = foreign::hidden(&self.peer);
            let commands: Vec<_> = crate::slash::matches(&self.composer.input, &self.commands)
                .into_iter()
                // A built-in the agent cannot carry out; the agent's own command of that name stays.
                .filter(|i| {
                    !hidden.contains(&i.name.as_str())
                        || self.commands.iter().any(|c| c.name == i.name)
                })
                .collect();
            if !commands.is_empty() {
                return commands;
            }
        }
        match (self.composer.mention(), &self.composer.files) {
            (Some((_, query)), Some(files)) => crate::mention::matches(query, files),
            _ => Vec::new(),
        }
    }

    /// Lists the working folder's files in the background when an `@` word is being typed and they were not
    /// listed a moment ago.
    pub(super) fn want_files(&mut self) {
        const FRESH: std::time::Duration = std::time::Duration::from_secs(10);
        if self.composer.mention().is_none() {
            return;
        }
        let now = tokio::time::Instant::now();
        if self.composer.files_asked.is_some_and(|t| now - t < FRESH) {
            return;
        }
        self.composer.files_asked = Some(now);
        let (root, tx) = (std::path::PathBuf::from(&self.cwd), self.done_tx.clone());
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(Done::Files(crate::mention::list(&root)));
        });
    }

    /// Puts `path` in place of the `@` word the cursor is in; false when the word already is that path.
    pub(super) fn choose_file(&mut self, path: &str) -> bool {
        let Some((start, _)) = self.composer.mention() else {
            return false;
        };
        let end = crate::mention::word_end(&self.composer.input, start);
        let text = crate::mention::insertion(path);
        if self.composer.input[start..end] == *text.trim_end() {
            return false;
        }
        self.composer.input.replace_range(start..end, &text);
        self.composer.cursor = self.composer.input[..start + text.len()].chars().count();
        self.edited();
        true
    }

    /// Keys the command list takes while it is open: whether the key was used up, left to do what it does
    /// without the list, or chose a command to run now. The list's keys are its own, whatever `send` is bound to:
    /// they are the keys of every such list.
    pub(super) fn on_menu_key(&mut self, key: &KeyEvent) -> MenuKey {
        let items = self.menu();
        let Some(last) = items.len().checked_sub(1) else {
            return MenuKey::Pass;
        };
        let selected = self.composer.menu_selected.min(last);
        let Some(item) = items.get(selected) else {
            return MenuKey::Pass;
        };
        if item.sigil == '@' && matches!(key.code, KeyCode::Tab | KeyCode::Enter) {
            // A path already typed out, such as a folder's, leaves the key to do what it does without the list:
            // Enter sends the message.
            return if self.choose_file(&item.name) {
                MenuKey::Used
            } else {
                MenuKey::Pass
            };
        }
        let mut moved = |to: usize| {
            self.composer.menu_selected = to;
            self.composer.menu_first =
                crate::slash::window(self.composer.menu_first, to, items.len());
        };
        match key.code {
            KeyCode::Up => moved(selected.checked_sub(1).unwrap_or(last)),
            KeyCode::Down => moved((selected + 1) % items.len()),
            KeyCode::Tab => self.set_input(format!("/{} ", item.name)),
            KeyCode::Enter => {
                if item.needs_args {
                    self.set_input(format!("/{} ", item.name));
                } else {
                    self.set_input(format!("/{}", item.name));
                    return MenuKey::Run;
                }
            }
            KeyCode::Esc => self.composer.menu_hidden = true,
            _ => return MenuKey::Pass,
        }
        MenuKey::Used
    }

    /// Puts `text` in the input in place of what was there, labels included.
    pub(super) fn set_input(&mut self, text: String) {
        self.composer.set(text);
        self.edited();
    }

    /// The input changed: the command list opens again at its top.
    pub(super) fn edited(&mut self) {
        self.composer.reopen_menu();
        self.want_files();
    }

    /// Keys on the transcript, with nothing open over it: an action's key runs it ([`crate::keys`]), and the
    /// others edit the input.
    pub(super) async fn on_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if self.search.is_some() && self.on_search_key(&key) {
            return;
        }
        if !ctrl {
            match self.on_menu_key(&key) {
                MenuKey::Used => return,
                MenuKey::Run => return self.submit().await,
                MenuKey::Pass => {}
            }
        }
        if let Some(action) = crate::keys::current().action(&key) {
            return self.act(action).await;
        }
        match key.code {
            KeyCode::Char('w') if ctrl => {
                self.composer.delete_word_before();
                self.edited();
            }
            KeyCode::Char('u') if ctrl => {
                self.composer.delete_to_line_start();
                self.edited();
            }
            KeyCode::Char('k') if ctrl => {
                self.composer.delete_to_line_end();
                self.edited();
            }
            KeyCode::Char('a') if ctrl => self.composer.line_start(),
            KeyCode::Char('e') if ctrl => self.composer.line_end(),
            KeyCode::Char('b') if alt => self.composer.word_left(),
            KeyCode::Char('f') if alt => self.composer.word_right(),
            KeyCode::Left if alt || ctrl => self.composer.word_left(),
            KeyCode::Right if alt || ctrl => self.composer.word_right(),
            // A Ctrl key no action has types nothing. With Alt as well it is AltGr on Windows, which types the
            // character shown (`@`, `{`).
            KeyCode::Char(_) if ctrl && !alt => {}
            KeyCode::Char(c) => self.insert(c),
            KeyCode::Backspace => {
                if self.composer.cursor > 0 {
                    // A paste's label goes whole: a label missing a character would be sent as typed.
                    let end = self.composer.byte_at(self.composer.cursor);
                    let before = &self.composer.input[..end];
                    let label = self
                        .composer
                        .pastes
                        .ending(before)
                        .or(self.composer.images.ending(before));
                    let len = label.map_or_else(
                        || {
                            self.composer.input[..end]
                                .chars()
                                .next_back()
                                .map_or(0, char::len_utf8)
                        },
                        str::len,
                    );
                    self.composer.cursor -= self.composer.input[end - len..end].chars().count();
                    self.composer.input.replace_range(end - len..end, "");
                    self.edited();
                }
            }
            KeyCode::Delete => {
                if self.composer.cursor < self.composer.input.chars().count() {
                    let at = self.composer.byte_at(self.composer.cursor);
                    let after = &self.composer.input[at..];
                    let label = self
                        .composer
                        .pastes
                        .starting(after)
                        .or(self.composer.images.starting(after));
                    let len = label.map_or_else(
                        || {
                            self.composer.input[at..]
                                .chars()
                                .next()
                                .map_or(0, char::len_utf8)
                        },
                        str::len,
                    );
                    self.composer.input.replace_range(at..at + len, "");
                    self.edited();
                }
            }
            KeyCode::Left => self.composer.cursor = self.composer.cursor.saturating_sub(1),
            KeyCode::Right => {
                self.composer.cursor =
                    (self.composer.cursor + 1).min(self.composer.input.chars().count())
            }
            KeyCode::Home => self.composer.cursor = 0,
            KeyCode::End => self.composer.cursor = self.composer.input.chars().count(),
            KeyCode::Up => self.up(),
            KeyCode::Down => self.down(),
            _ => {}
        }
    }

    /// Runs what a key bound to `action` does on the transcript.
    pub(super) async fn act(&mut self, action: Action) {
        match action {
            Action::Send => self.submit().await,
            Action::Newline => self.insert('\n'),
            Action::Queue => {
                if self.busy() {
                    self.queue();
                }
            }
            Action::Stop => {
                // Only a stop that did nothing else counts towards the double one: pressing it twice to stop a
                // turn or to clear the input must not open the rewind list.
                let now = tokio::time::Instant::now();
                let last = self.last_esc.take();
                if self.stop_shell() {
                } else if self.busy() {
                    self.stop();
                } else if !self.composer.input.is_empty() {
                    self.composer.clear();
                } else if last.is_some_and(|t| now - t < DOUBLE_ESC) {
                    self.open_rewind();
                } else {
                    self.last_esc = Some(now);
                }
            }
            Action::Interrupt => {
                if self.stop_shell() {
                } else if self.busy() {
                    self.stop();
                } else if !self.composer.input.is_empty() {
                    self.composer.clear();
                } else {
                    self.quit = true;
                }
            }
            Action::Quit => {
                if self.composer.input.is_empty() && !self.busy() {
                    self.quit = true;
                }
            }
            Action::HistorySearch => self.start_search(),
            Action::OpenEditor => self.edit_requested = true,
            Action::PastePicture => {
                let tx = self.done_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(Done::Clipboard(crate::images::from_clipboard()));
                });
            }
            Action::CycleMode => self.next_mode().await,
            Action::ToggleDetails => self.expand_tools = !self.expand_tools,
            Action::ToggleThoughts => self.toggle_thoughts(),
            Action::PageUp => self.scroll(10),
            Action::PageDown => self.scroll(-10),
            Action::ScrollTop => self.scroll_up.set(usize::MAX),
            Action::ScrollBottom => self.scroll_up.set(0),
            Action::Sessions => self.command("/sessions").await,
            Action::Models => self.command("/model").await,
            Action::Rewind => self.command("/rewind").await,
        }
    }

    /// Sends what the input holds: a message, a `!command` to run, or a slash command. During a turn a message
    /// is added to it.
    pub(super) async fn submit(&mut self) {
        let text = self.composer.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.going_back() {
            self.error("going back is not done yet; send this once it is");
            return;
        }
        let text = self.composer.pastes.expand(&text);
        self.composer.clear();
        self.composer.history.add(&text);
        if text.starts_with("!!") {
            // `!!` sends a message that starts with `!`, which would otherwise be run.
            let text = text[1..].to_string();
            if self.busy() {
                self.steer(text);
            } else {
                self.prompt_first(text).await;
            }
        } else if let Some(command) = text.strip_prefix('!') {
            self.run_shell(command.trim().to_string());
        } else if text.starts_with('/') {
            self.command(&text).await;
        } else if self.busy() {
            self.steer(text);
        } else {
            self.prompt_first(text).await;
        }
    }

    pub(super) fn insert(&mut self, c: char) {
        self.composer.insert(c);
        self.edited();
    }

    pub(super) fn insert_str(&mut self, text: &str) {
        self.composer.insert_str(text);
        self.edited();
    }

    /// Pasted text: a long one goes in as a label, and pasting it again while its label is there puts the text
    /// itself in the label's place.
    pub(super) fn paste(&mut self, text: &str) {
        if let Some(path) = crate::images::pasted_file(text) {
            match crate::images::read_file(&path) {
                Ok((mime, data)) => {
                    let label = self.composer.images.add(mime, data);
                    self.insert_str(&label);
                }
                Err(e) => {
                    self.error(format!("{} is not added as a picture: {e}", path.display()));
                    self.insert_str(text);
                }
            }
            return;
        }
        if let Some((label, whole)) = self.composer.pastes.take_same(&self.composer.input, text) {
            let at = self.composer.input.find(&label).unwrap_or_default();
            self.composer
                .input
                .replace_range(at..at + label.len(), &whole);
            self.composer.cursor = self.composer.input[..at + whole.len()].chars().count();
            self.edited();
            return;
        }
        match self.composer.pastes.add(text) {
            Some(label) => self.insert_str(&label),
            None => self.insert_str(text),
        }
    }

    /// Moves the transcript `by` rows, up when positive. Drawing caps it at the top, so a wheel spun past the top
    /// is not owed back before scrolling down moves anything.
    pub(super) fn scroll(&mut self, by: isize) {
        let at = if !matches!(self.page, Page::Transcript) {
            &self.sub_scroll
        } else {
            &self.scroll_up
        };
        at.set(at.get().saturating_add_signed(by));
    }

    /// Scrolls the page shown to its latest rows: the transcript, or a subagent's work or a command's output.
    pub(super) fn jump_to_latest(&self) {
        if matches!(self.page, Page::Transcript) {
            self.scroll_up.set(0);
        } else {
            self.sub_scroll.set(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_move_between_the_lines_of_a_message() {
        let text = "çok uzun\nab\nşey";
        // From column 5 of the first line down: the short second line's end, then column 2 of the third.
        assert_eq!(line_below(text, 5), Some(11));
        assert_eq!(line_below(text, 11), Some(14));
        assert_eq!(line_below(text, 14), None, "the last line");
        assert_eq!(line_above(text, 14), Some(11));
        assert_eq!(line_above(text, 11), Some(2));
        assert_eq!(line_above(text, 2), None, "the first line");
        assert_eq!(line_above("one line", 3), None);
        assert_eq!(line_below("one line", 3), None);
    }
}
