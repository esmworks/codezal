//! A newer codezal: what the look at the start found, told under the banner, and `/update`, which looks now and
//! installs it while the TUI goes on.

use super::{App, Done, Entry};
use crate::Update;

/// Where `/update` stands, so a second one does not start a second install.
pub(super) enum Updating {
    /// Looking, or installing what it found.
    Busy,
    /// This version is installed; the next start runs it.
    Installed(String),
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

impl App {
    /// Puts what the look at the start found under the banner.
    pub(super) fn tell_newer(&mut self, found: &Update) {
        if let Update::Installed(v) = found {
            self.updating = Some(Updating::Installed(v.clone()));
        }
        self.newer = note(found);
        let banner = self.banner();
        for e in &mut self.entries {
            if matches!(e, Entry::Banner(_)) {
                *e = banner.clone();
            }
        }
    }

    /// `/update`: looks for a newer release and installs it in the background, the way codezal was installed.
    pub(super) fn update(&mut self) {
        match &self.updating {
            Some(Updating::Busy) => {
                self.info("already looking for a newer codezal");
                return;
            }
            Some(Updating::Installed(v)) => {
                let v = v.clone();
                self.info(format!(
                    "codezal {v} is installed; start codezal again to use it (this is {VERSION})"
                ));
                return;
            }
            None => {}
        }
        self.updating = Some(Updating::Busy);
        self.info("looking for a newer codezal, and installing it if there is one…");
        let check = (self.update_now)();
        let tx = self.done_tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Done::Updated(check.await));
        });
    }

    /// What `/update` came to.
    pub(super) fn updated(&mut self, r: Result<Update, String>) {
        self.updating = None;
        let found = match r {
            Ok(found) => found,
            Err(e) => return self.error(format!("cannot find the latest codezal: {e}")),
        };
        self.tell_newer(&found);
        match found {
            Update::Latest => self.info(format!("this is codezal {VERSION}, the latest")),
            Update::Out { version, how } => {
                self.info(format!("codezal {version} is out (this is {VERSION}): {how}"))
            }
            Update::Installed(v) => self.info(format!(
                "codezal {v} is installed; sessions open now go on with {VERSION} until codezal is started again"
            )),
            Update::Failed { version, why } => {
                self.error(format!("codezal {version} could not be installed: {why}"))
            }
        }
    }
}

/// The line under the banner for what was found, if any.
pub(super) fn note(found: &Update) -> Option<String> {
    match found {
        Update::Latest => None,
        Update::Out { version, how } => Some(format!("codezal {version} is out: {how}")),
        Update::Installed(v) => Some(format!(
            "codezal {v} is installed: start codezal again to use it"
        )),
        Update::Failed { version, .. } => Some(format!(
            "codezal {version} is out, but installing it failed: /update tries again and says why"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_says_what_became_of_a_newer_release() {
        assert_eq!(note(&Update::Latest), None);
        assert_eq!(
            note(&Update::Installed("9.0.0".into())).as_deref(),
            Some("codezal 9.0.0 is installed: start codezal again to use it")
        );
        assert_eq!(
            note(&Update::Out {
                version: "9.0.0".into(),
                how: "quit and run `codezal update`".into()
            })
            .as_deref(),
            Some("codezal 9.0.0 is out: quit and run `codezal update`")
        );
        let failed = note(&Update::Failed {
            version: "9.0.0".into(),
            why: "EACCES".into(),
        })
        .unwrap();
        assert!(failed.contains("/update"), "{failed}");
    }
}
