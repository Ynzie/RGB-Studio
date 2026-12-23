//! When the page of a hidden window may go.

use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

const AFTER: Duration = Duration::from_secs(if cfg!(feature = "smoke-test") {
    20
} else {
    10 * 60
});
/// The page may still be saving its changes when the time is up.
const AGAIN_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unload {
    Now,
    /// It has changes nobody saved yet. They are only in the page.
    Later,
    /// The window was shown again meanwhile.
    No,
}

#[derive(Default)]
pub struct Unloading {
    /// Counts how often the window was shown or hidden, so that only the last
    /// time it was hidden leads to unloading.
    turn: AtomicU64,
    keep: AtomicBool,
}

impl Unloading {
    pub fn shown(&self) {
        self.turn.fetch_add(1, Ordering::Relaxed);
    }

    /// The turn that `check` is then asked about.
    pub fn hidden(&self) -> u64 {
        self.turn.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// What the page wants.
    pub fn keep(&self, keep: bool) {
        self.keep.store(keep, Ordering::Relaxed);
    }

    /// A new page has no changes.
    pub fn new_page(&self) {
        self.keep(false);
    }

    /// `open`: whether the window can be seen right now.
    pub fn check(&self, turn: u64, open: bool) -> Unload {
        if open || self.turn.load(Ordering::Relaxed) != turn {
            Unload::No
        } else if self.keep.load(Ordering::Relaxed) {
            Unload::Later
        } else {
            Unload::Now
        }
    }

    /// Calls `unload` when the time is up, and again as long as it answers
    /// that the page has to stay.
    pub async fn wait<F: Future<Output = Unload>>(unload: impl Fn() -> F) {
        let mut wait = AFTER;
        loop {
            tokio::time::sleep(wait).await;
            if unload().await != Unload::Later {
                return;
            }
            wait = AGAIN_AFTER;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::time::{sleep, Instant};

    const MINUTE: Duration = Duration::from_secs(60);

    /// Hides the window and notes what comes of it, and after how many minutes.
    fn hide(page: &Arc<Unloading>) -> Arc<Mutex<Vec<(u64, Unload)>>> {
        let (page, start) = (page.clone(), Instant::now());
        let seen: Arc<Mutex<Vec<_>>> = Arc::default();
        let (turn, notes) = (page.hidden(), seen.clone());
        tokio::spawn(async move {
            Unloading::wait(|| async {
                let answer = page.check(turn, false);
                let minutes = start.elapsed().as_secs() / 60;
                notes.lock().unwrap().push((minutes, answer));
                answer
            })
            .await;
        });
        seen
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_without_changes_goes_after_ten_minutes() {
        let page = Arc::default();
        let seen = hide(&page);
        sleep(MINUTE * 60).await;
        assert_eq!(*seen.lock().unwrap(), [(10, Unload::Now)]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_with_changes_stays_until_they_are_saved() {
        let page: Arc<Unloading> = Arc::default();
        page.keep(true);
        let seen = hide(&page);
        sleep(MINUTE * 12 + MINUTE / 2).await;
        page.keep(false);
        sleep(MINUTE * 60).await;
        let expected = [
            (10, Unload::Later),
            (11, Unload::Later),
            (12, Unload::Later),
            (13, Unload::Now),
        ];
        assert_eq!(*seen.lock().unwrap(), expected);
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_last_time_it_was_hidden_counts() {
        let page: Arc<Unloading> = Arc::default();
        page.keep(true);
        let first = hide(&page);
        sleep(MINUTE * 10 + MINUTE / 2).await;
        page.shown();
        let second = hide(&page);
        page.keep(false);
        sleep(MINUTE * 60).await;
        let expected = [(10, Unload::Later), (11, Unload::No)];
        assert_eq!(*first.lock().unwrap(), expected);
        assert_eq!(*second.lock().unwrap(), [(10, Unload::Now)]);
    }

    #[test]
    fn a_window_that_can_be_seen_keeps_its_page() {
        // Showing it takes a moment. If it is hidden in between, that counts as
        // the last thing that happened, and still the window is there.
        let page = Unloading::default();
        page.shown();
        let turn = page.hidden();
        assert_eq!(page.check(turn, true), Unload::No);
        page.keep(true);
        assert_eq!(page.check(turn, true), Unload::No);
        page.keep(false);
        assert_eq!(page.check(turn, false), Unload::Now);
    }

    #[test]
    fn a_new_page_may_go() {
        let page = Unloading::default();
        page.keep(true);
        page.new_page();
        assert_eq!(page.check(page.hidden(), false), Unload::Now);
    }
}
