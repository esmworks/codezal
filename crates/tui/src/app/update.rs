//! A newer codezal: what the looks at the start and every hour after found, told under the banner, and `/update`,
//! which looks now and installs it while the TUI goes on.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

use super::{App, Done, Entry};
use crate::{NewerFuture, Update};

/// How long after a look that found nothing the next one is made, so a TUI left open for days still learns of a
/// release on the day it is made, not only at its next start.
const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);

/// Looks now, then every [`LOOK_EVERY`] until a look finds a newer release, and sends what it found. After that a
/// look would only find the same release, or say again that it was installed, so looking stops.
pub(super) async fn keep_looking(
    look: Arc<dyn Fn() -> NewerFuture + Send + Sync>,
    tx: mpsc::UnboundedSender<Done>,
) {
    let mut later = false;
    loop {
        if let Some(found) = look().await {
            let _ = tx.send(Done::Newer(found, later));
            return;
        }
        if tx.is_closed() {
            return;
        }
        tokio::time::sleep(LOOK_EVERY).await;
        later = true;
    }
}

/// Where `/update` stands, so a second one does not start a second install.
pub(super) enum Updating {
    /// Looking, or installing what it found.
    Busy,
    /// This version is installed; the next start runs it.
    Installed(String),
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

impl App {
    /// What a look found. Once `/update` installed a release, what the banner says of it stays: a later look finds
    /// the same release and has nothing to add. A look after the start is also said in the transcript, since by
    /// then the banner has usually scrolled out of sight.
    pub(super) fn found_newer(&mut self, found: &Update, later: bool) {
        if matches!(self.updating, Some(Updating::Installed(_))) {
            return;
        }
        self.tell_newer(found);
        match (later, note(found)) {
            (true, Some(n)) if matches!(found, Update::Failed { .. }) => self.error(n),
            (true, Some(n)) => self.info(n),
            _ => {}
        }
    }

    /// Puts what a look found under the banner.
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

    #[tokio::test(start_paused = true)]
    async fn a_newer_release_is_looked_for_every_hour_until_one_is_found() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let looks = Arc::new(AtomicUsize::new(0));
        let counted = looks.clone();
        let look: Arc<dyn Fn() -> NewerFuture + Send + Sync> = Arc::new(move || {
            let n = counted.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move { (n == 3).then(|| Update::Installed("9.0.0".into())) })
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(keep_looking(look, tx));

        tokio::task::yield_now().await;
        assert_eq!(looks.load(Ordering::SeqCst), 1, "it looks at the start");
        assert!(rx.try_recv().is_err());

        tokio::time::sleep(LOOK_EVERY * 2 + Duration::from_secs(1)).await;
        task.await.unwrap();
        assert_eq!(looks.load(Ordering::SeqCst), 3);
        assert!(
            matches!(rx.try_recv(), Ok(Done::Newer(Update::Installed(v), true)) if v == "9.0.0")
        );
        assert!(rx.try_recv().is_err(), "it stops once it found one");
    }
}
