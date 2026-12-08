//! The words of the usage page and of the budget card.

use crate::words::{pick, tr};

pub fn title() -> &'static str {
    pick("Kullanım", "Usage")
}

pub fn keywords() -> &'static str {
    pick(
        "kullanım maliyet bütçe token harcama fatura dolar",
        "usage cost budget tokens spend bill dollars",
    )
}

pub fn today() -> &'static str {
    pick("Bugün", "Today")
}

pub fn month() -> &'static str {
    pick("Bu ay", "This month")
}

pub fn last(days: usize) -> String {
    if tr() {
        format!("Son {days} gün")
    } else {
        format!("Last {days} days")
    }
}

pub fn calls(n: u64) -> String {
    if tr() {
        format!("{n} çağrı")
    } else if n == 1 {
        "1 call".into()
    } else {
        format!("{n} calls")
    }
}

pub fn tokens(t: &str) -> String {
    if tr() {
        format!("{t} token")
    } else {
        format!("{t} tokens")
    }
}

pub fn daily() -> &'static str {
    pick("Günlük", "By day")
}

pub fn by_model() -> &'static str {
    pick("Bu ay modele göre", "This month by model")
}

pub fn no_price() -> &'static str {
    pick("fiyat yok", "no price")
}

pub fn unpriced(n: u64) -> String {
    if tr() {
        format!("{n} çağrının fiyatı bilinmiyor")
    } else {
        format!("{n} calls without a known price")
    }
}

pub fn nothing() -> &'static str {
    pick("Henüz kullanım yok.", "No usage yet.")
}

pub fn about() -> &'static str {
    pick(
        "Codezal ajanının her model çağrısı sayılır: alt ajanlar, otomatik kip incelemecisi ve sıkıştırma dahil. \
         Maliyet bilinen fiyatlarla yapılmış bir tahmindir; fiyatı bilinmeyen modellerin çağrıları ve tokenları \
         sayılır ama maliyete girmez. Başka ajanların (ör. Claude, Codex) kullanımı burada görünmez.",
        "Every model call of Codezal's agent counts: subagents, auto mode's reviewer and compaction included. The \
         cost is an estimate from the known prices; calls and tokens of models without a price count, but not \
         their cost. Other agents' use (Claude, Codex) does not show here.",
    )
}

pub fn budget() -> &'static str {
    pick("Aylık bütçe", "Monthly budget")
}

pub fn budget_about() -> &'static str {
    pick(
        "ABD doları. Ayın tahmini maliyeti %80'e ve bütçeye ulaşınca kenar çubuğunda birer kez uyarır. Boş bırakınca \
         uyarı yok.",
        "US dollars. When the month's estimated cost reaches 80% and then the whole budget, the sidebar says so \
         once each. Leave it empty for no warning.",
    )
}

pub fn budget_placeholder() -> &'static str {
    pick("ör. 50", "e.g. 50")
}

pub fn budget_bad() -> &'static str {
    pick(
        "Bütçe sıfırdan büyük bir sayı olmalı.",
        "The budget must be a number above zero.",
    )
}

pub fn warn_title(level: u8) -> &'static str {
    if level >= 100 {
        pick("Aylık bütçe aşıldı", "Monthly budget reached")
    } else {
        pick(
            "Aylık bütçenin %80'i kullanıldı",
            "80% of the monthly budget used",
        )
    }
}

pub fn warn_body(spent: &str, budget: &str) -> String {
    if tr() {
        format!("Bu ayın tahmini maliyeti {spent}, bütçe {budget}.")
    } else {
        format!("This month's estimated cost is {spent} of {budget}.")
    }
}

pub fn see() -> &'static str {
    pick("Kullanımı gör", "See usage")
}

pub fn dismiss() -> &'static str {
    pick("Kapat", "Dismiss")
}
