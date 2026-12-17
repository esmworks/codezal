//! The words of the settings picked for codezal.

use crate::words::{pick, tr};

pub fn chats() -> &'static str {
    pick("Sohbetler", "Chats")
}

pub fn auto_title() -> &'static str {
    pick("Otomatik başlık", "Automatic titles")
}

pub fn auto_title_about() -> &'static str {
    pick(
        "İlk yanıttan sonra model sohbete birkaç kelimelik bir başlık yazar; kapalıyken ilk mesajın ilk satırı kalır.",
        "After the first answer the model writes a title of a few words; off, the first message's first line stays.",
    )
}

pub fn default_mode() -> &'static str {
    pick("Başlangıç izin kipi", "Starting permission mode")
}

pub fn default_mode_about() -> &'static str {
    pick(
        "Yeni sohbetler bu kipte açılır; sohbet içinde değiştirilebilir, projenin ayarı yalnız sıkılaştırır.",
        "New chats open in this mode; a chat can change it, and a project's settings can only tighten it.",
    )
}

pub fn advisor() -> &'static str {
    pick("Danışman modeli", "Advisor model")
}

pub fn advisor_about() -> &'static str {
    pick(
        "Ajan işine dair tavsiye için bu modele danışabilir; genelde daha güçlü bir model seçilir.",
        "The agent can ask this model for advice on its work; usually a stronger one.",
    )
}

pub fn context_limit() -> &'static str {
    pick("Bağlam sınırı", "Context limit")
}

pub fn context_limit_about() -> &'static str {
    pick(
        "Sohbet bu boyuta gelince özetlenir. Her çağrı bütün bağlamın ücretini öder; küçük sınır çağrıları ucuzlatır.",
        "A chat is summarised once its context reaches this size. Every call pays for the whole context, so a smaller \
         limit makes calls cheaper.",
    )
}

pub fn model_window() -> &'static str {
    pick("Modelin penceresi", "The model's window")
}

pub fn off() -> &'static str {
    pick("Kapalı", "Off")
}

pub fn search() -> &'static str {
    pick("Web arama", "Web search")
}

pub fn searxng() -> &'static str {
    pick("SearXNG adresi", "SearXNG address")
}

pub fn searxng_about() -> &'static str {
    pick(
        "Boşsa sağlayıcının kendi araması kullanılır. Doluysa her sağlayıcıda bu SearXNG kullanılır; settings.yml'de \
         search.formats içinde json olmalı.",
        "Empty, the provider's own search is used. Set, every provider searches this SearXNG instance; its \
         settings.yml must have json in search.formats.",
    )
}

pub fn searxng_placeholder() -> &'static str {
    "http://localhost:8888"
}

/// A setting that `config.json` names, which wins over a pick here.
pub fn fixed(about: &str) -> String {
    if tr() {
        format!("{about} config.json'da ayarlı; orada değiştirilir.")
    } else {
        format!("{about} Set in config.json; change it there.")
    }
}

/// The engine `config.json` names in place of a SearXNG address.
pub fn engine_in_file(engine: &str) -> String {
    match engine {
        "brave" => "Brave".into(),
        _ => "SearXNG".into(),
    }
}

pub fn edit() -> &'static str {
    pick("Değiştir", "Change")
}

pub fn clear() -> &'static str {
    pick("Kaldır", "Clear")
}
