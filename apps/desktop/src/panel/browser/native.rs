//! The system web view, laid over the part of the window the browser tab gives it. The window draws its own
//! pixels, so a page is a native view placed on top of them, moved and hidden as the tab is.

use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSView};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLRequest};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration};

/// What the page shows now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
}

pub struct Web {
    view: Retained<WKWebView>,
    host: Retained<NSView>,
}

impl Web {
    /// A web view in the window's content, hidden until placed; None off the main thread or with no window
    /// (a headless run).
    pub fn new() -> Option<Web> {
        let mtm = MainThreadMarker::new()?;
        let app = NSApplication::sharedApplication(mtm);
        let window = app
            .mainWindow()
            .or_else(|| app.keyWindow())
            .or_else(|| app.windows().firstObject())?;
        let host = window.contentView()?;
        let view = unsafe {
            let config = WKWebViewConfiguration::new(mtm);
            WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), NSRect::ZERO, &config)
        };
        view.setHidden(true);
        host.addSubview(&view);
        Some(Web { view, host })
    }

    pub fn load(&self, url: &str) {
        let Some(u) = NSURL::URLWithString(&NSString::from_str(url)) else {
            return;
        };
        let request = NSURLRequest::requestWithURL(&u);
        unsafe {
            self.view.loadRequest(&request);
        }
    }

    pub fn back(&self) {
        unsafe {
            self.view.goBack();
        }
    }

    pub fn forward(&self) {
        unsafe {
            self.view.goForward();
        }
    }

    pub fn reload(&self) {
        unsafe {
            self.view.reload();
        }
    }

    pub fn stop(&self) {
        unsafe { self.view.stopLoading() }
    }

    /// Places the page over `[x, y, w, h]`, in the window's points from its top left.
    pub fn place(&self, [x, y, w, h]: [f32; 4]) {
        let bounds = self.host.bounds();
        let top = if self.host.isFlipped() {
            y as f64
        } else {
            bounds.size.height - (y + h) as f64
        };
        self.view.setFrame(NSRect::new(
            NSPoint::new(x as f64, top),
            NSSize::new(w as f64, h as f64),
        ));
    }

    pub fn show(&self, on: bool) {
        if self.view.isHidden() == on {
            self.view.setHidden(!on);
        }
    }

    pub fn page(&self) -> Page {
        unsafe {
            Page {
                url: self
                    .view
                    .URL()
                    .and_then(|u| u.absoluteString())
                    .map(|s| s.to_string())
                    .unwrap_or_default(),
                title: self.view.title().map(|s| s.to_string()).unwrap_or_default(),
                loading: self.view.isLoading(),
                back: self.view.canGoBack(),
                forward: self.view.canGoForward(),
            }
        }
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        self.view.removeFromSuperview();
    }
}
