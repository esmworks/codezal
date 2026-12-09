//! What the composer says about messages sent while a turn runs, Turkish when that is the locale and English
//! otherwise, as the rest of the window.

use crate::words::tr;

pub fn held_messages(n: usize) -> String {
    if tr() {
        format!("{n} mesaj sırada: tur bitince gönderilecek.")
    } else if n == 1 {
        "1 message waiting: it goes when the turn ends.".to_owned()
    } else {
        format!("{n} messages waiting: they go when the turn ends.")
    }
}

/// A message sent into the turn that the agent has not taken yet: it goes in between two steps, so a long command
/// keeps it out until it ends, and only Stop is quicker.
pub fn on_the_way(n: usize) -> String {
    if tr() {
        if n == 1 {
            "Mesaj, çalışan iş bitince tura eklenecek. Beklemek istemezsen turu durdur; mesaj yazma alanına döner."
                .to_owned()
        } else {
            format!(
                "{n} mesaj, çalışan iş bitince tura eklenecek. Beklemek istemezsen turu durdur; mesajlar yazma \
                 alanına döner."
            )
        }
    } else if n == 1 {
        "The message goes into the turn when the running step ends. Stop the turn not to wait; the message comes \
         back to the composer."
            .to_owned()
    } else {
        format!(
            "{n} messages go into the turn when the running step ends. Stop the turn not to wait; they come back to \
             the composer."
        )
    }
}

pub fn steer_held(why: &str) -> String {
    if tr() {
        format!("Mesaj tura eklenemedi ({why}); tur bitince gönderilecek.")
    } else {
        format!("The message was not added to the turn ({why}); it goes when the turn ends.")
    }
}

/// A message the turn ended before taking: the end itself is the reason, so no agent wording is shown.
pub fn turn_ended_first() -> &'static str {
    crate::words::pick(
        "Tur, mesaj eklenmeden bitti; mesaj yazma alanına geri kondu.",
        "The turn ended before the message went in; it is back in the composer.",
    )
}

/// How long something has run, in the unit the line reads it in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Seconds(i64),
    Minutes(i64),
    Hours(i64, i64),
}

/// The running step has taken `span` so far; `title` says which one.
pub fn step_took(span: &Span, title: &str) -> String {
    if tr() {
        let span = match span {
            Span::Seconds(s) => format!("{s} saniyedir"),
            Span::Minutes(m) => format!("{m} dakikadır"),
            Span::Hours(h, 0) => format!("{h} saattir"),
            Span::Hours(h, m) => format!("{h} saat {m} dakikadır"),
        };
        format!("Çalışan adım {span} sürüyor: {title}")
    } else {
        let span = match span {
            Span::Seconds(s) => format!("{s} s"),
            Span::Minutes(m) => format!("{m} min"),
            Span::Hours(h, 0) => format!("{h} h"),
            Span::Hours(h, m) => format!("{h} h {m} min"),
        };
        format!("The running step has taken {span} so far: {title}")
    }
}
