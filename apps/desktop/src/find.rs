//! Find in the open chat (⌘F): a bar in the chat's head bar, its matches lit in the timeline, Return and the
//! arrows stepping through them. The index, the matching and the bar are the shared find feature's; this is where
//! the window gives it the chat's transcript and keys.
//!
//! ⌘G stays the panel's key: the bar steps with Return, ⇧Return and the arrows instead.

use opencode_feature_find as find;
use opencode_kit::model::Transcript;
use rune::{El, Key, KeyEvent, Tx, Waker};
use session_view::TimelineHost;
use session_view::disclosure::Disclosures;
use session_view::palette::Pal;

use crate::host::Host;

pub use find::Find;

impl opencode_kernel::AppEnv for Host {
    fn clock(&self) -> f64 {
        self.clock
    }
    fn now_ms(&self) -> i64 {
        self.now_ms
    }
    fn waker(&self) -> Option<Waker> {
        self.waker.clone()
    }
    /// The chat shown: none on the home screen, where there is nothing to find in.
    fn active_session_id(&self) -> Option<&str> {
        (!self.on_home()).then(|| self.session_id())
    }
}

impl find::FindHost for Host {
    fn find(&self) -> &Find {
        &self.find
    }
    fn find_mut(&mut self) -> &mut Find {
        &mut self.find
    }
    fn is_home(&self) -> bool {
        self.on_home()
    }
    fn transcript(&self, session: &str) -> Option<&Transcript> {
        (self.fold.transcript.session == session).then_some(&self.fold.transcript)
    }
    fn transcript_version(&self, _session: &str) -> u64 {
        self.fold.version
    }
    fn expanded(&self) -> &Disclosures {
        TimelineHost::expanded(self)
    }
    fn expanded_mut(&mut self) -> &mut Disclosures {
        TimelineHost::expanded_mut(self)
    }
    fn composer_focused_mut(&mut self) -> &mut bool {
        &mut self.edit.focused
    }
    fn settings_open(&self) -> bool {
        self.settings.open
    }
    fn session_opening(&self) -> bool {
        self.opening
    }
}

pub fn setup(s: &mut Host, waker: Waker) {
    find::setup(s, waker);
}

/// Takes the index's and the matches' answers; a bar left open on the home screen closes.
pub fn poll(s: &mut Host, tx: &mut Tx) -> bool {
    if s.find.is_open() && s.on_home() {
        find::close(s, tx);
        return true;
    }
    find::poll(s, tx)
}

/// ⌘F opens the bar in a chat, or selects what it holds when it is open; Escape closes it from anywhere.
pub fn key(s: &mut Host, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.settings.open || s.opening {
        return false;
    }
    if ev.is_command('f') && !s.on_home() {
        find::open(s, tx);
        return true;
    }
    if ev.key == Key::Escape {
        return find::dismiss_key(s, ev, tx);
    }
    false
}

/// The bar, for the chat's head bar, while it is open.
pub fn bar(s: &Host, p: &Pal) -> Option<El> {
    find::bar(s, p).map(|b| b.w(320.0).shrink().min_w(0.0))
}

pub fn row_version(s: &Host, row: &str) -> u64 {
    s.find.row_version(row)
}

pub fn text_highlights(s: &Host, p: &Pal, row: &str) -> Vec<rune::TextHighlight> {
    s.find.text_highlights(p, row)
}

#[allow(clippy::type_complexity)]
pub fn markdown_highlights<'a>(
    s: &'a Host,
    p: &Pal,
    row: &str,
) -> Vec<(&'a [std::ops::Range<usize>], rune_kit::Highlight)> {
    s.find.markdown_highlights(p, row)
}

#[allow(clippy::type_complexity)]
pub fn row_hits<'a>(
    s: &'a Host,
    row: &str,
) -> Option<(&'a [Vec<std::ops::Range<usize>>], Option<usize>)> {
    s.find.row_hits(row)
}
