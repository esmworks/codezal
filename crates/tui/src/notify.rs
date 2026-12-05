//! Telling the person that codezal waits for them: a turn ended, a permission request or another question is
//! open. A notice is worth sending only when they are likely looking elsewhere, which the terminal tells by
//! reporting that it lost focus; one that never reports focus gets none by default, rather than a notice for every
//! turn while it is in front of them.
//!
//! The notice is a terminal sequence: OSC 9 where the terminal shows it as a desktop notification, OSC 777 for
//! those that read that form, or the bell, which the others turn into a badge, a bounce or a flash.

use serde_json::Value;

/// When to notify (`tui.notifications` or its `when`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// Only after the terminal reported that it lost focus.
    Auto,
    Always,
    Off,
}

/// How to notify (`tui.notifications.method`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// By what the terminal is: OSC 9 where it is known to show it, the bell elsewhere.
    Auto,
    Osc9,
    Osc777,
    Bell,
}

/// The sequence a notice is written as, once `Method::Auto` is resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Osc9,
    Osc777,
    Bell,
}

/// A multiplexer between codezal and the terminal, which passes an OSC on only wrapped in a string of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mux {
    None,
    Tmux,
    Screen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub when: When,
    pub method: Method,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            when: When::Auto,
            method: Method::Auto,
        }
    }
}

const WHENS: &[(&str, When)] = &[
    ("auto", When::Auto),
    ("always", When::Always),
    ("off", When::Off),
];
const METHODS: &[(&str, Method)] = &[
    ("auto", Method::Auto),
    ("osc9", Method::Osc9),
    ("osc777", Method::Osc777),
    ("bell", Method::Bell),
];

fn pick<T: Copy>(
    table: &[(&str, T)],
    v: &Value,
    at: &str,
    problems: &mut Vec<String>,
) -> Option<T> {
    let found = v
        .as_str()
        .and_then(|s| table.iter().find(|(n, _)| *n == s).map(|(_, t)| *t));
    if found.is_none() {
        let names: Vec<_> = table.iter().map(|(n, _)| format!("\"{n}\"")).collect();
        problems.push(format!("`{at}` is {v}; use {}", names.join(", ")));
    }
    found
}

impl Settings {
    /// The settings `tui.notifications` gives: `"auto"`, `"always"`, `"off"`, or an object with those as `when`
    /// and a `method`. What cannot be read is said in `problems` and left at its default.
    pub fn read(v: Option<&Value>, problems: &mut Vec<String>) -> Settings {
        let mut s = Settings::default();
        match v {
            None | Some(Value::Null) => {}
            Some(Value::Object(o)) => {
                for (key, value) in o {
                    match key.as_str() {
                        "when" => {
                            if let Some(w) = pick(WHENS, value, "tui.notifications.when", problems)
                            {
                                s.when = w;
                            }
                        }
                        "method" => {
                            if let Some(m) =
                                pick(METHODS, value, "tui.notifications.method", problems)
                            {
                                s.method = m;
                            }
                        }
                        other => problems.push(format!(
                            "`tui.notifications`: unknown setting `{other}`; use when or method"
                        )),
                    }
                }
            }
            Some(other) => {
                if let Some(w) = pick(WHENS, other, "tui.notifications", problems) {
                    s.when = w;
                }
            }
        }
        s
    }
}

/// The sequence `method` stands for in the terminal the environment describes. Terminals that show OSC 9 as a
/// notification are told by the variables they set, some of which outlive a tmux started in them; Terminal.app
/// and terminals not known get the bell, which Terminal.app shows as a badge and a bounce of its Dock icon and
/// which a terminal that does not know OSC 9 would otherwise drop without a word.
pub fn kind_for(method: Method, env: &dyn Fn(&str) -> Option<String>) -> Kind {
    match method {
        Method::Osc9 => return Kind::Osc9,
        Method::Osc777 => return Kind::Osc777,
        Method::Bell => return Kind::Bell,
        Method::Auto => {}
    }
    let program = env("TERM_PROGRAM").unwrap_or_default();
    if program == "Apple_Terminal" {
        return Kind::Bell;
    }
    let term = env("TERM").unwrap_or_default();
    let osc9 = matches!(program.as_str(), "iTerm.app" | "WezTerm" | "ghostty")
        || term.contains("kitty")
        || term.contains("ghostty")
        || env("LC_TERMINAL").as_deref() == Some("iTerm2")
        || [
            "ITERM_SESSION_ID",
            "WEZTERM_PANE",
            "GHOSTTY_RESOURCES_DIR",
            "KITTY_WINDOW_ID",
            "WT_SESSION",
        ]
        .iter()
        .any(|v| env(v).is_some_and(|s| !s.is_empty()));
    if osc9 {
        Kind::Osc9
    } else {
        Kind::Bell
    }
}

/// The multiplexer the environment says codezal runs in: tmux sets `TMUX`, GNU screen `STY`.
pub fn mux(env: &dyn Fn(&str) -> Option<String>) -> Mux {
    if env("TMUX").is_some_and(|s| !s.is_empty()) {
        Mux::Tmux
    } else if env("STY").is_some_and(|s| !s.is_empty()) {
        Mux::Screen
    } else {
        Mux::None
    }
}

/// The longest notice, in characters: a notification shows about a line, and a longer one is cut by the
/// terminal anyway.
const MAX_TEXT: usize = 120;

/// `text` made safe to put inside an OSC: control characters, which could end the sequence early or start
/// another, become spaces, runs of space become one, and it is cut to [`MAX_TEXT`].
pub fn sanitize(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = if c.is_control() || c.is_whitespace() {
            ' '
        } else {
            c
        };
        if c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        out.push(c);
    }
    let out = out.trim_end();
    if out.chars().count() <= MAX_TEXT {
        return out.to_string();
    }
    let mut cut: String = out.chars().take(MAX_TEXT - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

/// The bytes that notify with `text` through `mux`. Under tmux the OSC goes in tmux's passthrough string, its
/// escapes doubled, which reaches the terminal only with `allow-passthrough` on; a bell follows, which tmux
/// passes on or marks the window with in any case. GNU screen passes a string it is wrapped in.
pub fn sequence(kind: Kind, text: &str, mux: Mux) -> String {
    let text = sanitize(text);
    let osc = match kind {
        Kind::Bell => return "\x07".to_string(),
        Kind::Osc9 => format!("\x1b]9;{text}\x07"),
        Kind::Osc777 => format!("\x1b]777;notify;codezal;{text}\x07"),
    };
    match mux {
        Mux::None => osc,
        Mux::Tmux => format!("\x1bPtmux;{}\x1b\\\x07", osc.replace('\x1b', "\x1b\x1b")),
        Mux::Screen => format!("\x1bP{osc}\x1b\\"),
    }
}

/// Whether the terminal has focus, as it last reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// It has said nothing: it may not report focus at all.
    Unknown,
    In,
    Out,
}

/// Whether a notice is sent under `when` with the terminal's focus as it is.
pub fn wanted(when: When, focus: Focus) -> bool {
    match when {
        When::Off => false,
        When::Always => true,
        When::Auto => focus == Focus::Out,
    }
}

/// What codezal waits for the person about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// The turn ended by itself.
    TurnFinished,
    /// The turn was stopped by a limit, which the agent names.
    TurnStopped(String),
    TurnFailed,
    /// A permission request, with the title of the call it is for.
    Permission(String),
    /// A question the agent's work waits on, such as whether to carry out a plan.
    Question(String),
}

/// How much of a call's title or a question goes into a notice: enough to tell what it is about, little enough
/// that a command's arguments mostly stay out of the notification centre.
const MAX_DETAIL: usize = 48;

fn short(s: &str) -> String {
    let s = sanitize(s);
    if s.chars().count() <= MAX_DETAIL {
        return s;
    }
    let mut cut: String = s.chars().take(MAX_DETAIL - 1).collect();
    cut.truncate(cut.trim_end().len());
    cut.push('…');
    cut
}

impl Reason {
    /// The notice's text, naming the folder codezal works in so that one of several can be told apart.
    pub fn text(&self, place: &str) -> String {
        let place = short(place);
        match self {
            Reason::TurnFinished => format!("codezal: turn finished in {place}"),
            Reason::TurnStopped(why) => {
                format!("codezal: turn stopped ({}) in {place}", short(why))
            }
            Reason::TurnFailed => format!("codezal: turn failed in {place}"),
            Reason::Permission(title) => {
                format!(
                    "codezal: waiting for permission in {place}: {}",
                    short(title)
                )
            }
            Reason::Question(q) => format!("codezal: question in {place}: {}", short(q)),
        }
    }
}

/// The notices of a run: the settings, the terminal's focus, and the sequence waiting to be written.
pub struct Notifier {
    when: When,
    kind: Kind,
    mux: Mux,
    focus: Focus,
    /// A notice went out and the person has not been back since. Whatever else comes meanwhile is part of the
    /// same wait (a turn ends with a plan to approve, a request is dropped as the turn ends), so it sends no other.
    waiting: bool,
    out: Option<String>,
}

impl Notifier {
    pub fn new(settings: Settings, env: &dyn Fn(&str) -> Option<String>) -> Notifier {
        Notifier {
            when: settings.when,
            kind: kind_for(settings.method, env),
            mux: mux(env),
            focus: Focus::Unknown,
            waiting: false,
            out: None,
        }
    }

    /// The terminal reported gaining (`true`) or losing focus. Coming back counts as seeing what waits.
    pub fn focus(&mut self, gained: bool) {
        self.focus = if gained { Focus::In } else { Focus::Out };
        if gained {
            self.seen();
        }
    }

    /// The person did something in the UI: the next wait is a new one.
    pub fn seen(&mut self) {
        self.waiting = false;
    }

    /// Notifies about `reason`, unless the person is likely looking or was already told of this wait. `place` is
    /// the folder's name. The sequence is written by [`Notifier::take`]'s caller, between frames.
    pub fn notify(&mut self, reason: Reason, place: &str) {
        if self.waiting || !wanted(self.when, self.focus) {
            return;
        }
        self.waiting = true;
        self.out = Some(sequence(self.kind, &reason.text(place), self.mux));
    }

    /// The sequence to write, once.
    pub fn take(&mut self) -> Option<String> {
        self.out.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn env_of<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn each_method_writes_its_sequence() {
        assert_eq!(
            sequence(Kind::Osc9, "codezal: done", Mux::None),
            "\x1b]9;codezal: done\x07"
        );
        assert_eq!(
            sequence(Kind::Osc777, "codezal: done", Mux::None),
            "\x1b]777;notify;codezal;codezal: done\x07"
        );
        assert_eq!(sequence(Kind::Bell, "codezal: done", Mux::None), "\x07");
    }

    #[test]
    fn tmux_gets_the_osc_in_its_passthrough_with_escapes_doubled_and_a_bell() {
        assert_eq!(
            sequence(Kind::Osc9, "hi", Mux::Tmux),
            "\x1bPtmux;\x1b\x1b]9;hi\x07\x1b\\\x07"
        );
        // The bell alone needs no wrapping: tmux handles it itself.
        assert_eq!(sequence(Kind::Bell, "hi", Mux::Tmux), "\x07");
    }

    #[test]
    fn screen_gets_the_osc_in_a_string_of_its_own() {
        assert_eq!(
            sequence(Kind::Osc777, "hi", Mux::Screen),
            "\x1bP\x1b]777;notify;codezal;hi\x07\x1b\\"
        );
    }

    #[test]
    fn text_cannot_end_the_sequence_or_run_long() {
        assert_eq!(
            sanitize("a\x07b\x1b]9;x\x1b\\c\n\td\u{9c}e"),
            "a b ]9;x \\c d e"
        );
        assert_eq!(
            sequence(Kind::Osc9, "x\x07\x1b", Mux::None),
            "\x1b]9;x\x07",
            "the text's own BEL and ESC are gone"
        );
        let long = sanitize(&"é".repeat(500));
        assert_eq!(long.chars().count(), MAX_TEXT);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn auto_picks_osc9_only_where_the_terminal_shows_it() {
        let kind = |vars: &[(&str, &str)]| kind_for(Method::Auto, &env_of(vars));
        assert_eq!(kind(&[("TERM_PROGRAM", "iTerm.app")]), Kind::Osc9);
        assert_eq!(kind(&[("TERM_PROGRAM", "WezTerm")]), Kind::Osc9);
        assert_eq!(kind(&[("TERM_PROGRAM", "ghostty")]), Kind::Osc9);
        assert_eq!(kind(&[("TERM", "xterm-kitty")]), Kind::Osc9);
        assert_eq!(kind(&[("WT_SESSION", "abc")]), Kind::Osc9);
        // Inside tmux TERM_PROGRAM names tmux; the outer terminal's own variables still tell it.
        assert_eq!(
            kind(&[("TERM_PROGRAM", "tmux"), ("KITTY_WINDOW_ID", "1")]),
            Kind::Osc9
        );
        assert_eq!(kind(&[("TERM_PROGRAM", "Apple_Terminal")]), Kind::Bell);
        assert_eq!(kind(&[("TERM", "xterm-256color")]), Kind::Bell);
        assert_eq!(kind(&[]), Kind::Bell);
        // A method named in the config is used as it is.
        assert_eq!(
            kind_for(Method::Osc777, &env_of(&[("TERM_PROGRAM", "iTerm.app")])),
            Kind::Osc777
        );
    }

    #[test]
    fn the_multiplexer_is_told_by_its_variable() {
        assert_eq!(
            mux(&env_of(&[("TMUX", "/tmp/tmux-1/default,1,0")])),
            Mux::Tmux
        );
        assert_eq!(mux(&env_of(&[("STY", "123.pts-0")])), Mux::Screen);
        assert_eq!(mux(&env_of(&[])), Mux::None);
    }

    #[test]
    fn auto_notifies_only_once_the_terminal_said_it_lost_focus() {
        assert!(!wanted(When::Auto, Focus::Unknown));
        assert!(wanted(When::Auto, Focus::Out));
        assert!(!wanted(When::Auto, Focus::In));
        assert!(wanted(When::Always, Focus::Unknown));
        assert!(wanted(When::Always, Focus::In));
        assert!(!wanted(When::Off, Focus::Out));
    }

    #[test]
    fn one_wait_sends_one_notice_until_the_person_is_back() {
        let env = env_of(&[("TERM_PROGRAM", "WezTerm")]);
        let mut n = Notifier::new(Settings::default(), &env);
        n.notify(Reason::TurnFinished, "proj");
        assert_eq!(n.take(), None, "no focus reported: no notice");
        n.focus(false);
        n.notify(Reason::Question("Carry out the plan?".into()), "proj");
        assert_eq!(
            n.take().as_deref(),
            Some("\x1b]9;codezal: question in proj: Carry out the plan?\x07")
        );
        n.notify(Reason::TurnFinished, "proj");
        assert_eq!(n.take(), None, "the same wait");
        n.seen();
        n.notify(Reason::TurnFailed, "proj");
        assert_eq!(
            n.take().as_deref(),
            Some("\x1b]9;codezal: turn failed in proj\x07")
        );
        n.focus(true);
        n.notify(Reason::TurnFinished, "proj");
        assert_eq!(n.take(), None, "focused again");
    }

    #[test]
    fn a_long_call_title_is_cut_in_the_notice() {
        let text = Reason::Permission(format!("bash: {}", "x".repeat(200))).text("proj");
        assert!(text.starts_with("codezal: waiting for permission in proj: bash: xxx"));
        assert!(text.ends_with('…'));
        assert!(text.chars().count() < 100);
    }

    #[test]
    fn the_setting_is_read_as_the_readme_writes_it() {
        let read = |v: Value| {
            let mut problems = Vec::new();
            let s = Settings::read(Some(&v), &mut problems);
            (s, problems)
        };
        assert_eq!(read(json!("off")).0.when, When::Off);
        assert_eq!(read(json!("always")).0.when, When::Always);
        let (s, p) = read(json!({"when": "always", "method": "osc777"}));
        assert_eq!(
            s,
            Settings {
                when: When::Always,
                method: Method::Osc777
            }
        );
        assert!(p.is_empty());
        assert_eq!(Settings::read(None, &mut Vec::new()), Settings::default());

        let (s, p) = read(json!({"when": "sometimes", "method": "bell", "sound": true}));
        assert_eq!(s.when, When::Auto, "a mistake keeps the default");
        assert_eq!(s.method, Method::Bell);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(
            p.iter().any(|m| m.contains("tui.notifications.when")),
            "{p:?}"
        );
        let (s, p) = read(json!(true));
        assert_eq!(s, Settings::default());
        assert_eq!(p.len(), 1);
    }
}
