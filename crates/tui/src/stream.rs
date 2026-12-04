//! Lets an answer out a few characters a frame. Providers send text in uneven chunks, a few words at once and then
//! a pause, and drawing each chunk as it lands makes the answer jump; spreading it over frames makes it flow.

use std::time::Duration;

/// How often waiting text is let out.
pub const FRAME: Duration = Duration::from_millis(20);
/// Characters let out per frame when little is waiting.
const MIN_CHARS: usize = 2;
/// Frames in which waiting text is caught up. A fast model builds up more text than the minimum lets out; taking
/// a share of what waits keeps the answer at most this many frames behind the model.
const CATCH_UP_FRAMES: usize = 15;

/// Text received but not drawn yet, and the transcript entry it belongs to.
pub struct Pending {
    pub entry: usize,
    text: String,
}

impl Pending {
    pub fn new(entry: usize, text: String) -> Self {
        Pending { entry, text }
    }

    pub fn push(&mut self, text: &str) {
        self.text.push_str(text);
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The text to draw this frame, taken off the front.
    pub fn next_frame(&mut self) -> String {
        let waiting = self.text.chars().count();
        let n = (waiting / CATCH_UP_FRAMES).max(MIN_CHARS);
        let cut = self
            .text
            .char_indices()
            .nth(n)
            .map_or(self.text.len(), |(i, _)| i);
        self.text.drain(..cut).collect()
    }

    /// Everything still waiting.
    pub fn rest(self) -> String {
        self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lets_text_out_in_small_steps_and_keeps_up_with_a_backlog() {
        let mut p = Pending::new(0, "çğüşıö".into());
        assert_eq!(p.next_frame(), "çğ");
        p.push("ab");
        let mut shown = String::new();
        while !p.is_empty() {
            shown.push_str(&p.next_frame());
        }
        assert_eq!(shown, "üşıöab");

        let mut p = Pending::new(0, "x".repeat(3000));
        assert_eq!(p.next_frame().len(), 200);
        let mut frames = 1;
        while !p.is_empty() {
            p.next_frame();
            frames += 1;
        }
        assert!(frames < 100, "{frames}");
    }
}
