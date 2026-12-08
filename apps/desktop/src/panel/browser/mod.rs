//! The browser tab: an address bar with back, forward and reload over a web page, for looking at what the agent
//! serves (a dev server on localhost) or at a page it names. The page is the system's web view, so it shows in a
//! window on macOS and not in a headless capture. Windows and Linux have no web view the window can hold yet: there
//! the address opens in the system's browser, and the tab says so.

#[cfg(target_os = "macos")]
mod native;

#[cfg(target_os = "macos")]
use std::time::Duration;

use rune::{El, Icon, TextEdit, TextStyle, Tx, col, el, icon, row, text, text_input};
use session_view::palette::Pal;

use crate::host::Host;
use crate::{icons, words};

#[cfg(target_os = "macos")]
use native::{Page, Web};

#[cfg(not(target_os = "macos"))]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
}

/// How often the page's address and state are read while the tab shows.
#[cfg(target_os = "macos")]
const EVERY: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct Browser {
    pub address: TextEdit,
    pub page: Page,
    /// Where the page goes, in window points.
    rect: Option<[f32; 4]>,
    #[cfg(target_os = "macos")]
    web: Option<Web>,
    /// No web view could be made: no window to put it in.
    unavailable: bool,
    /// A page has been asked for; until then the tab shows its own hint.
    started: bool,
    /// The last address sent to the system's browser, where the window holds no web view.
    #[cfg(not(target_os = "macos"))]
    outside: Option<String>,
}

/// What was typed, as an address: a URL as it is, a host (with a port, or localhost) over http or https, and
/// anything else as a search.
pub fn address(input: &str) -> String {
    let t = input.trim();
    if t.contains("://") || t.starts_with("about:") {
        return t.to_owned();
    }
    let host = t.split(['/', '?', '#']).next().unwrap_or("");
    let name = host.split(':').next().unwrap_or("");
    let local = name == "localhost"
        || name.ends_with(".localhost")
        || name == "127.0.0.1"
        || name == "[::1]";
    if local {
        return format!("http://{t}");
    }
    let looks_like_host = !t.contains(char::is_whitespace)
        && (name.contains('.') || host.contains(':'))
        && !name.starts_with('.')
        && !name.ends_with('.');
    if looks_like_host {
        return format!("https://{t}");
    }
    let q: String = t
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://duckduckgo.com/?q={q}")
}

impl Browser {
    /// Loads what was typed: in the tab on macOS, in the system's browser elsewhere.
    pub fn go(&mut self, input: &str, tx: &mut Tx) {
        if input.trim().is_empty() {
            return;
        }
        let url = address(input);
        self.address.replace_text(url.clone());
        #[cfg(target_os = "macos")]
        {
            let _ = tx;
            self.started = true;
            if self.web.is_none() && !self.unavailable {
                self.web = Web::new();
                self.unavailable = self.web.is_none();
                if let (Some(w), Some(r)) = (&self.web, self.rect) {
                    w.place(r);
                }
            }
            if let Some(w) = &self.web {
                w.load(&url);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            // The tab keeps its hint, which now names where the page went, or why it went nowhere.
            self.unavailable = tx.open_url(&url).is_err();
            self.outside = Some(url);
        }
    }

    fn act(&self, what: fn(&Web)) {
        #[cfg(target_os = "macos")]
        if let Some(w) = &self.web {
            what(w);
        }
        // No page is held in the window, so back, forward and stop show greyed out and have nothing to act on.
        #[cfg(not(target_os = "macos"))]
        let _ = what;
    }

    fn place(&mut self, r: [f32; 4]) {
        self.rect = Some(r);
        #[cfg(target_os = "macos")]
        if let Some(w) = &self.web {
            w.place(r);
        }
    }

    /// The page drops out of sight: the tab is hidden, the panel closed, or something draws over it.
    fn show(&self, on: bool) {
        #[cfg(target_os = "macos")]
        if let Some(w) = &self.web {
            w.show(on && self.started);
        }
        let _ = on;
    }
}

/// Where there is no system web view to put in the window, the bar's buttons have no page to act on; they show
/// greyed out, and the tab says the page went to the system's browser.
#[cfg(not(target_os = "macos"))]
pub struct Web;

#[cfg(not(target_os = "macos"))]
impl Web {
    fn back(&self) {}
    fn forward(&self) {}
    fn reload(&self) {}
    fn stop(&self) {}
}

/// Keeps the page where the tab is and the bar in step with the page. True when the bar changed.
pub fn tick(s: &mut Host, tx: &mut Tx) -> bool {
    let p = &s.panel;
    // The page is a view of the system's over the window: it gives way to the settings, which cover the panel.
    let shows = p.open && p.active == Some(super::Tab::Browser) && !p.menu && !s.settings.open;
    let b = &mut s.panel.browser;
    b.show(shows);
    if !shows {
        return false;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = tx;
    #[cfg(target_os = "macos")]
    if let Some(w) = &b.web {
        let page = w.page();
        if page != b.page {
            // The address follows the page (a link, a redirect) unless it is being typed into.
            if page.url != b.page.url && !b.address.focused && !page.url.is_empty() {
                b.address.replace_text(page.url.clone());
            }
            b.page = page;
            tx.wake_after(EVERY);
            return true;
        }
        tx.wake_after(EVERY);
    }
    false
}

fn nav_button(p: &Pal, key: &str, glyph: &'static Icon, label: &str, on: bool) -> El {
    el().key(key.to_owned())
        .size(26.0, 26.0)
        .radius(6.0)
        .center()
        .hover(if on {
            p.hover
        } else {
            rune::Color::TRANSPARENT
        })
        .label(label)
        .child(icon(glyph, 14.0).color(if on { p.muted } else { p.faint.alpha(0.5) }))
}

fn bar(s: &Host, p: &Pal) -> El {
    let b = &s.panel.browser;
    let input = text_input(&b.address, rune::tok::type_::BODY)
        .key("browser-address")
        .label(words::address())
        .single_line()
        .color(p.text)
        .placeholder(words::address_hint(), p.faint)
        .on_edit(|s: &mut Host| &mut s.panel.browser.address)
        .on_submit(|s: &mut Host, tx: &mut Tx| {
            let typed = s.panel.browser.address.text.clone();
            s.panel.browser.go(&typed, tx);
            tx.instant();
        })
        .grow(1.0)
        .min_w(0.0);
    let (back, forward) = (b.page.back, b.page.forward);
    let reload_label = if b.page.loading {
        words::stop()
    } else {
        words::refresh()
    };
    let reload_icon = if b.page.loading {
        &icons::X
    } else {
        &icons::RELOAD
    };
    row()
        .key("browser-bar")
        .w_full()
        .h(40.0)
        .px(8.0)
        .gap(2.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .child(
            nav_button(p, "browser-back", &icons::CHEVRON_LEFT, words::back(), back).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    s.panel.browser.act(Web::back);
                    tx.instant();
                },
            ),
        )
        .child(
            nav_button(
                p,
                "browser-forward",
                &icons::CHEVRON_RIGHT,
                words::forward(),
                forward,
            )
            .on_press_tx(|s: &mut Host, tx: &mut Tx| {
                s.panel.browser.act(Web::forward);
                tx.instant();
            }),
        )
        .child(
            nav_button(p, "browser-reload", reload_icon, reload_label, true).on_press_tx(
                |s: &mut Host, tx: &mut Tx| {
                    let b = &mut s.panel.browser;
                    if b.page.loading {
                        b.act(Web::stop);
                    } else if b.started {
                        b.act(Web::reload);
                    } else {
                        let typed = b.address.text.clone();
                        b.go(&typed, tx);
                    }
                    tx.instant();
                },
            ),
        )
        .child(
            row()
                .key("browser-address-box")
                .grow(1.0)
                .min_w(0.0)
                .h(28.0)
                .ml(4.0)
                .px(10.0)
                .radius(7.0)
                .center_y()
                .fill(p.layer1)
                .border(1.0, p.border_muted)
                .child(input),
        )
}

fn hint(s: &Host, p: &Pal) -> El {
    let b = &s.panel.browser;
    #[cfg(target_os = "macos")]
    let note = if b.unavailable {
        words::browser_unavailable().to_owned()
    } else {
        words::browser_hint().to_owned()
    };
    #[cfg(not(target_os = "macos"))]
    let note = match &b.outside {
        Some(url) if b.unavailable => words::browser_not_opened(url),
        Some(url) => words::browser_opened_outside(url),
        None => words::browser_outside_hint().to_owned(),
    };
    col()
        .key("browser-hint")
        .w_full()
        .h_full()
        .gap(10.0)
        .center()
        .padding(24.0)
        .child(icon(&icons::GLOBE, 22.0).color(p.faint))
        .child(
            text(note)
                .font(TextStyle::new(12.5, 400.0))
                .color(p.muted)
                .align(rune::Align::Center),
        )
}

pub fn view(s: &Host, p: &Pal) -> El {
    let b = &s.panel.browser;
    let body = el()
        .key("browser-page")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(p.bg_deep)
        .on_layout(|s: &mut Host, r: [f32; 4]| s.panel.browser.place(r));
    let body = if b.started && !b.unavailable {
        body
    } else {
        body.child(hint(s, p))
    };
    let mut column = col()
        .key("browser")
        .w_full()
        .h_full()
        .child(bar(s, p))
        .child(body);
    if !b.page.title.is_empty() || b.page.loading {
        let status = if b.page.loading {
            words::loading().to_owned()
        } else {
            b.page.title.clone()
        };
        column = column.child(
            row()
                .key("browser-status")
                .w_full()
                .h(24.0)
                .px(10.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted)
                .child(
                    text(status)
                        .font(TextStyle::new(11.5, 400.0))
                        .color(p.faint)
                        .truncate(),
                ),
        );
    }
    column
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_becomes_an_address() {
        assert_eq!(address("https://example.com/a"), "https://example.com/a");
        assert_eq!(address("localhost:3000"), "http://localhost:3000");
        assert_eq!(address("127.0.0.1:8080/x"), "http://127.0.0.1:8080/x");
        assert_eq!(address("app.localhost"), "http://app.localhost");
        assert_eq!(address("example.com"), "https://example.com");
        assert_eq!(address("rust lang"), "https://duckduckgo.com/?q=rust+lang");
        assert_eq!(address("ç"), "https://duckduckgo.com/?q=%C3%A7");
        assert_eq!(address("about:blank"), "about:blank");
    }
}
