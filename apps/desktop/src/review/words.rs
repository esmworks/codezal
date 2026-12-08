//! The words of the shadow review's card and of its line in the settings.

use crate::words::{pick, tr};

pub fn running() -> &'static str {
    pick(
        "Gölge inceleme: değişiklikler inceleniyor…",
        "Shadow review: looking over the changes…",
    )
}

pub fn failed(why: &str) -> String {
    if tr() {
        format!("Gölge inceleme yapılamadı: {why}")
    } else {
        format!("The shadow review failed: {why}")
    }
}

/// The card's line: how many findings, how many still to mark, over how many files.
pub fn found(findings: usize, open: usize, files: usize) -> String {
    if tr() {
        match (findings, open) {
            (0, _) => format!("Gölge inceleme: {files} dosyada sorun bulunmadı"),
            (n, 0) => format!("Gölge inceleme: {n} bulgu, hepsi işaretlendi"),
            (n, o) if o == n => format!("Gölge inceleme: {files} dosyada {n} bulgu"),
            (n, o) => format!("Gölge inceleme: {n} bulgu, {o} tanesi işaretlenmedi"),
        }
    } else {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        match (findings, open) {
            (0, _) => format!("Shadow review: nothing found in {files} file{}", s(files)),
            (n, 0) => format!("Shadow review: {n} finding{}, all marked", s(n)),
            (n, o) if o == n => format!(
                "Shadow review: {n} finding{} in {files} file{}",
                s(n),
                s(files)
            ),
            (n, o) => format!("Shadow review: {n} finding{}, {o} not marked", s(n)),
        }
    }
}

pub fn show() -> &'static str {
    pick("Bulguları göster", "Show the findings")
}

pub fn hide() -> &'static str {
    pick("Bulguları gizle", "Hide the findings")
}

pub fn class(class: &str) -> &'static str {
    match class {
        "bug" => pick("Hata", "Bug"),
        "nit" => pick("Küçük", "Nit"),
        _ => pick("Risk", "Risk"),
    }
}

pub fn real() -> &'static str {
    pick("Gerçek", "Real")
}

pub fn false_positive() -> &'static str {
    pick("Yanlış pozitif", "False positive")
}

pub fn marked(verdict: &str) -> &'static str {
    if verdict == "real" {
        pick("Gerçek olarak işaretlendi", "Marked real")
    } else {
        pick(
            "Yanlış pozitif olarak işaretlendi",
            "Marked a false positive",
        )
    }
}

pub fn setting() -> &'static str {
    pick("Gölge inceleme", "Shadow review")
}

pub fn setting_about() -> &'static str {
    pick(
        "Dosya değiştiren her turdan sonra salt okunur ikinci bir ajan son beş turda değişen dosyaları inceler ve \
         bulgularını yazma kutusunun üstünde gösterir. Ek model çağrısı harcar; yalnızca Codezal ajanıyla çalışır.",
        "After each turn that changes files, a second read-only agent reviews the files changed in the last five \
         turns and puts its findings above the composer. It costs extra model calls; Codezal's agent only.",
    )
}
