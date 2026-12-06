//! Slow reads (git, the folder's files) run on a thread of their own, so the window never waits on them; the
//! answer waits in a slot and the window is woken to take it.

use std::sync::{Arc, Mutex};

use rune::Waker;

/// An answer on its way from a thread.
pub struct Pending<T>(Arc<Mutex<Option<T>>>);

impl<T: Send + 'static> Pending<T> {
    /// Runs `f` on a new thread; the window is woken when its answer is in.
    pub fn spawn(wake: Option<&Waker>, f: impl FnOnce() -> T + Send + 'static) -> Pending<T> {
        let slot = Arc::new(Mutex::new(None));
        let (into, wake) = (slot.clone(), wake.cloned());
        std::thread::spawn(move || {
            let answer = f();
            if let Ok(mut s) = into.lock() {
                *s = Some(answer);
            }
            if let Some(w) = wake {
                w();
            }
        });
        Pending(slot)
    }

    /// The answer, once it is in.
    pub fn take(&self) -> Option<T> {
        self.0.lock().ok().and_then(|mut s| s.take())
    }
}

/// Takes the answer out of `slot` when it has come, leaving the slot empty.
pub fn arrived<T: Send + 'static>(slot: &mut Option<Pending<T>>) -> Option<T> {
    let answer = slot.as_ref()?.take()?;
    *slot = None;
    Some(answer)
}
