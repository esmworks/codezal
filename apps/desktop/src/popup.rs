//! Pop-up menus where the system has none to open. On Linux Rune hands every menu the window asks for (a chat's, a
//! folder's, a picker's, a text field's) here instead of answering "nothing picked" at once, and the window draws
//! it with the kit's menu. macOS and Windows open their own menus and never call this.

use rune::{El, PopupMenuRequest, Tx};
use rune_kit::Menu;
use session_view::palette::{Pal, kit};

use crate::host::Host;

/// Keeps the menu asked for, to be drawn over the window until something in it is picked or it is closed. One
/// still open is replaced: Rune has already answered it "nothing picked", as it answers every menu exactly once.
pub fn take(s: &mut Host, request: PopupMenuRequest, _tx: &mut Tx) {
    s.popup = Some(request);
}

/// The menu, over everything else in the window.
pub fn overlay(s: &Host, p: &Pal) -> Vec<El> {
    let mut layer = Vec::new();
    if let Some(request) = &s.popup {
        let _ = Menu::from_popup_menu(
            "popup-menu",
            request,
            |s: &mut Host, picked, tx: &mut Tx| {
                s.popup = None;
                tx.resolve_popup_menu(picked);
            },
        )
        .build(kit(p), &mut layer);
    }
    layer
}
