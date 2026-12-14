//! What the strip above the composer says, Turkish when that is the locale and English otherwise, as the rest of
//! the window.

use crate::words::pick;

/// The button that tries again what failed.
pub fn retry() -> &'static str {
    pick("Tekrar dene", "Try again")
}

/// A mode, model or thinking level picked that the agent did not take.
pub fn pick_failed() -> &'static str {
    pick("Seçim uygulanamadı", "The choice did not take")
}

pub fn cannot_add_file() -> &'static str {
    pick("Dosya eklenemedi", "Could not add the file")
}

pub fn cannot_add_picture() -> &'static str {
    pick("Resim eklenemedi", "Could not add the picture")
}

/// Another agent picked for the chat, or for new chats, could not be started or take the chat over.
pub fn cannot_switch_agent() -> &'static str {
    pick("Ajan değiştirilemedi", "Could not switch the agent")
}
