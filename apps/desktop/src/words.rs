//! The window's own words, in the language the timeline and composer speak: Turkish when that is the locale,
//! English otherwise, so one screen never mixes the two.

fn tr() -> bool {
    opencode_i18n::locale().id() == "tr"
}

fn pick(tr_text: &'static str, en: &'static str) -> &'static str {
    if tr() { tr_text } else { en }
}

pub fn new_chat() -> &'static str {
    pick("Yeni", "New")
}

pub fn add_folder() -> &'static str {
    pick("Klasör ekle", "Add folder")
}

pub fn show_more(n: usize) -> String {
    if tr() {
        format!("{n} sohbet daha göster")
    } else if n == 1 {
        "Show 1 more chat".into()
    } else {
        format!("Show {n} more chats")
    }
}

pub fn show_less() -> &'static str {
    pick("Gizle", "Show less")
}

pub fn no_chats() -> &'static str {
    pick("Henüz sohbet yok.", "No chats yet.")
}

pub fn what_now() -> &'static str {
    pick("Ne yapalım?", "What should we do?")
}

pub fn pick_project() -> &'static str {
    pick("Proje seç", "Select project")
}

/// The greeting for the hour of the day, with the person's first name when it is known.
pub fn greeting(hour: u32, name: Option<&str>) -> String {
    let part = match hour {
        0..6 => pick("İyi geceler", "Good night"),
        6..12 => pick("Günaydın", "Good morning"),
        12..18 => pick("İyi günler", "Good afternoon"),
        _ => pick("İyi akşamlar", "Good evening"),
    };
    match name {
        Some(n) => format!("{part}, {n}"),
        None => part.to_owned(),
    }
}

/// A suggestion under the composer: its label and the message it sends.
pub struct Suggestion {
    pub key: &'static str,
    pub label: &'static str,
    pub text: &'static str,
}

pub fn suggestions() -> [Suggestion; 2] {
    [
        Suggestion {
            key: "suggest-intro",
            label: pick("Projeyi tanı", "Get to know the project"),
            text: pick(
                "Bu projenin yapısını, çalıştırma/test komutlarını ve giriş noktalarını kısaca özetle.",
                "Briefly summarize this project's structure, run/test commands, and entry points.",
            ),
        },
        Suggestion {
            key: "suggest-tests",
            label: pick("Testleri koş", "Run the tests"),
            text: pick(
                "Testleri çalıştır; başarısız olanları kök nedeniyle düzelt ve yeniden koş.",
                "Run the tests; fix failures at the root cause and re-run.",
            ),
        },
    ]
}

pub fn stats(sessions: usize, projects: usize) -> String {
    if tr() {
        format!("{sessions} oturum · {projects} proje")
    } else {
        format!("{sessions} sessions · {projects} projects")
    }
}

/// How long ago, in a few characters: now, 5m, 3h, 2d, 4mo.
pub fn ago(secs: i64) -> String {
    let (now, min, hour, day, month) = if tr() {
        ("şimdi", "dk", "sa", "g", "ay")
    } else {
        ("now", "m", "h", "d", "mo")
    };
    let m = secs.max(0) / 60;
    if m < 1 {
        return now.into();
    }
    if m < 60 {
        return format!("{m}{min}");
    }
    let h = m / 60;
    if h < 24 {
        return format!("{h}{hour}");
    }
    let d = h / 24;
    if d < 30 {
        return format!("{d}{day}");
    }
    format!("{}{month}", d / 30)
}
