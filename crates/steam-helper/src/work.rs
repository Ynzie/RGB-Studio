//! What the helper does: one item after the other, until nothing is left to do.

use rgb_steam_lines::{Order, Said, State, Trouble};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Between two looks at what Steam does.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// Steam has done it by then, or won't.
const ANSWER_WITHIN: Duration = Duration::from_secs(20);
/// So long an item has to be without its mark if it never had one. Right after the
/// start Steam may not know yet what the user is subscribed to.
const SURE_AFTER: Duration = Duration::from_secs(3);
/// Without anything to do it ends, as Steam may show that a game is played.
const IDLE: Duration = Duration::from_secs(10);

// Steam's marks of an item (EItemState).
const SUBSCRIBED: u32 = 1;
const INSTALLED: u32 = 4;
const NEEDS_UPDATE: u32 = 8;
const DOWNLOADING: u32 = 16;
const DOWNLOAD_PENDING: u32 = 32;

/// What this needs of Steam. Nothing of it waits for an answer.
pub trait Steam {
    fn is_running(&self) -> bool;
    /// Lets Steam's own part in this program work. Has to be called again and again.
    fn breathe(&self);
    fn subscribe(&self, id: u64);
    fn unsubscribe(&self, id: u64);
    /// The item's marks.
    fn state(&self, id: u64) -> u32;
    /// How many bytes are there, and of how many, if Steam says that now.
    fn download(&self, id: u64) -> Option<(u64, u64)>;
}

/// Does what it is told until it is told to end, the other side is gone or there
/// was nothing to do for a while.
pub fn run(steam: &dyn Steam, orders: &Receiver<Order>, mut out: impl Write) {
    let mut say = |said: Said| writeln!(out, "{said}").and_then(|()| out.flush()).is_ok();
    if !say(Said::Ready) {
        return;
    }
    let mut work = Work::new(Instant::now());
    loop {
        match orders.recv_timeout(LOOK_EVERY) {
            Ok(Order::Quit) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(order) => {
                work.take(order);
                continue; // there may be more
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        for said in work.look(steam, Instant::now()) {
            if !say(said) || matches!(said, Said::Failed(_)) {
                return;
            }
        }
        if work.is_over(Instant::now()) {
            return;
        }
    }
}

struct Work {
    /// Steam is only asked for the first one. The others wait until it is known how
    /// that went.
    waiting: VecDeque<Order>,
    asked: Option<Asked>,
    /// Subscribed to, and on the way.
    coming: Vec<Coming>,
    /// Since when there is nothing to do.
    idle: Instant,
}

struct Asked {
    order: Order,
    id: u64,
    since: Instant,
    /// The last time that it had the mark of a subscription, or `since`.
    marked: Instant,
}

struct Coming {
    id: u64,
    said: State,
}

impl Work {
    fn new(now: Instant) -> Work {
        Work {
            waiting: VecDeque::new(),
            asked: None,
            coming: Vec::new(),
            idle: now,
        }
    }

    fn take(&mut self, order: Order) {
        self.waiting.push_back(order);
    }

    /// Whether there was nothing to do for a while.
    fn is_over(&self, now: Instant) -> bool {
        let nothing = self.waiting.is_empty() && self.asked.is_none() && self.coming.is_empty();
        nothing && now.duration_since(self.idle) >= IDLE
    }

    /// Goes on with everything, and tells what is new.
    fn look(&mut self, steam: &dyn Steam, now: Instant) -> Vec<Said> {
        let mut news = Vec::new();
        steam.breathe();
        self.look_at_asked(steam, now, &mut news);
        while self.asked.is_none() {
            let Some(order) = self.waiting.pop_front() else {
                break;
            };
            self.ask(steam, order, now, &mut news);
        }
        for one in &mut self.coming {
            let state = how_far(steam, one.id, one.said);
            if state != one.said {
                one.said = state;
                news.push(Said::State(one.id, state));
            }
        }
        self.coming.retain(|one| one.said != State::Done);
        if !(self.waiting.is_empty() && self.asked.is_none() && self.coming.is_empty()) {
            self.idle = now;
        }
        // A Steam that isn't there any more has no marks at all: that says nothing.
        if !steam.is_running() {
            return vec![Said::Failed(Trouble::Closed)];
        }
        news
    }

    fn ask(&mut self, steam: &dyn Steam, order: Order, now: Instant, news: &mut Vec<Said>) {
        let id = match order {
            Order::Subscribe(id) | Order::Unsubscribe(id) => id,
            Order::Quit => return,
        };
        news.push(Said::State(id, State::Asking));
        self.coming.retain(|one| one.id != id);
        match order {
            Order::Subscribe(_) => steam.subscribe(id),
            _ => steam.unsubscribe(id),
        }
        self.asked = Some(Asked {
            order,
            id,
            since: now,
            marked: now,
        });
    }

    fn look_at_asked(&mut self, steam: &dyn Steam, now: Instant, news: &mut Vec<Said>) {
        let Some(asked) = &mut self.asked else {
            return;
        };
        let (id, waited) = (asked.id, now.duration_since(asked.since));
        let subscribed = steam.state(id) & SUBSCRIBED != 0;
        if subscribed {
            asked.marked = now;
        }
        let state = match asked.order {
            Order::Subscribe(_) if subscribed => {
                let said = State::Downloading { done: 0, of: 0 };
                let state = how_far(steam, id, said);
                if state != State::Done {
                    self.coming.push(Coming { id, said: state });
                }
                state
            }
            // Not at once: a Steam that is ending has no marks either.
            Order::Unsubscribe(_) if now.duration_since(asked.marked) >= SURE_AFTER => State::Gone,
            // It is about to be sure.
            Order::Unsubscribe(_) if !subscribed => return,
            _ if waited >= ANSWER_WITHIN => State::Refused,
            _ => return,
        };
        self.asked = None;
        news.push(Said::State(id, state));
    }
}

/// Of an item that is subscribed to.
fn how_far(steam: &dyn Steam, id: u64, before: State) -> State {
    let state = steam.state(id);
    let has = |mark| state & mark != 0;
    let busy = has(NEEDS_UPDATE | DOWNLOADING | DOWNLOAD_PENDING);
    if has(SUBSCRIBED) && has(INSTALLED) && !busy {
        return State::Done;
    }
    match steam.download(id) {
        Some((done, of)) if of > 0 => State::Downloading {
            done: done.min(of),
            of,
        },
        // Steam doesn't say it before and after the download itself.
        _ => before,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::sync::mpsc::channel;
    use std::thread;

    /// Does nothing by itself: the tests set the marks.
    #[derive(Default)]
    struct MadeUp {
        has_ended: Cell<bool>,
        marks: RefCell<HashMap<u64, u32>>,
        downloads: RefCell<HashMap<u64, (u64, u64)>>,
        asked: RefCell<Vec<String>>,
        breaths: Cell<u32>,
        /// Gives its mark to an item at once.
        quick: bool,
    }

    impl Steam for MadeUp {
        fn is_running(&self) -> bool {
            !self.has_ended.get()
        }
        fn breathe(&self) {
            self.breaths.set(self.breaths.get() + 1);
        }
        fn subscribe(&self, id: u64) {
            self.asked.borrow_mut().push(format!("+{id}"));
            if self.quick {
                self.mark(id, SUBSCRIBED | INSTALLED);
            }
        }
        fn unsubscribe(&self, id: u64) {
            self.asked.borrow_mut().push(format!("-{id}"));
        }
        fn state(&self, id: u64) -> u32 {
            let known = !self.has_ended.get();
            let marks = self.marks.borrow();
            marks.get(&id).copied().filter(|_| known).unwrap_or(0)
        }
        fn download(&self, id: u64) -> Option<(u64, u64)> {
            self.downloads.borrow().get(&id).copied()
        }
    }

    impl MadeUp {
        fn mark(&self, id: u64, marks: u32) {
            self.marks.borrow_mut().insert(id, marks);
        }

        fn asked(&self) -> Vec<String> {
            self.asked.take()
        }
    }

    struct Rig {
        steam: MadeUp,
        work: Work,
        now: Instant,
    }

    impl Rig {
        fn new() -> Rig {
            let now = Instant::now();
            Rig {
                steam: MadeUp::default(),
                work: Work::new(now),
                now,
            }
        }

        fn take(&mut self, lines: &[&str]) {
            for line in lines {
                self.work.take(Order::read(line).unwrap());
            }
        }

        /// What is said so many milliseconds later.
        fn after(&mut self, ms: u64) -> Vec<String> {
            self.now += Duration::from_millis(ms);
            let news = self.work.look(&self.steam, self.now);
            news.iter().map(Said::to_string).collect()
        }

        fn is_over(&self) -> bool {
            self.work.is_over(self.now)
        }
    }

    #[test]
    fn an_item_is_asked_for_downloaded_and_done() {
        let mut rig = Rig::new();
        rig.take(&["subscribe 5"]);
        assert_eq!(rig.after(0), ["state 5 asking"]);
        assert_eq!(rig.steam.asked(), ["+5"]);
        assert!(rig.after(250).is_empty());
        rig.steam.mark(5, SUBSCRIBED | NEEDS_UPDATE);
        assert_eq!(rig.after(250), ["state 5 downloading 0 0"]);
        rig.steam
            .mark(5, SUBSCRIBED | NEEDS_UPDATE | DOWNLOAD_PENDING);
        assert!(rig.after(250).is_empty());
        rig.steam.mark(5, SUBSCRIBED | NEEDS_UPDATE | DOWNLOADING);
        rig.steam.downloads.borrow_mut().insert(5, (10, 400));
        assert_eq!(rig.after(250), ["state 5 downloading 10 400"]);
        assert!(rig.after(250).is_empty());
        // More than all of it, which can't be.
        rig.steam.downloads.borrow_mut().insert(5, (500, 400));
        assert_eq!(rig.after(250), ["state 5 downloading 400 400"]);
        // Steam puts it in its place, and says nothing of it any more.
        rig.steam.downloads.borrow_mut().clear();
        assert!(rig.after(250).is_empty());
        rig.steam.mark(5, SUBSCRIBED | INSTALLED);
        assert_eq!(rig.after(250), ["state 5 done"]);
        assert!(rig.after(250).is_empty());
        assert_eq!(rig.steam.asked(), [""; 0]);
        assert_eq!(rig.steam.breaths.get(), 10);
    }

    #[test]
    fn one_that_is_there_already_is_done_at_once() {
        let mut rig = Rig::new();
        rig.steam.mark(5, SUBSCRIBED | INSTALLED);
        rig.take(&["subscribe 5"]);
        assert_eq!(rig.after(0), ["state 5 asking"]);
        assert_eq!(rig.after(250), ["state 5 done"]);
        // An old one of it isn't all of it.
        rig.steam.mark(6, SUBSCRIBED | INSTALLED | NEEDS_UPDATE);
        rig.take(&["subscribe 6"]);
        rig.after(0);
        assert_eq!(rig.after(250), ["state 6 downloading 0 0"]);
    }

    #[test]
    fn steam_is_asked_in_order_and_one_at_a_time() {
        let mut rig = Rig::new();
        rig.take(&["subscribe 5", "subscribe 6", "unsubscribe 7"]);
        assert_eq!(rig.after(0), ["state 5 asking"]);
        rig.after(250);
        assert_eq!(rig.steam.asked(), ["+5"]);
        // It doesn't wait for the download, which Steam does by itself.
        rig.steam.mark(5, SUBSCRIBED);
        rig.steam.mark(7, SUBSCRIBED | INSTALLED);
        assert_eq!(
            rig.after(250),
            ["state 5 downloading 0 0", "state 6 asking"]
        );
        rig.steam.downloads.borrow_mut().insert(5, (1, 2));
        rig.steam.mark(6, SUBSCRIBED | INSTALLED);
        assert_eq!(
            rig.after(250),
            ["state 6 done", "state 7 asking", "state 5 downloading 1 2"]
        );
        rig.steam.mark(7, 0);
        rig.steam.mark(5, SUBSCRIBED | INSTALLED);
        assert_eq!(rig.after(250), ["state 5 done"]);
        assert_eq!(rig.after(3000), ["state 7 gone"]);
        assert_eq!(rig.steam.asked(), ["+6", "-7"]);
    }

    #[test]
    fn an_item_is_gone_once_its_mark_stays_away() {
        let mut rig = Rig::new();
        rig.steam.mark(5, SUBSCRIBED | INSTALLED);
        rig.take(&["unsubscribe 5"]);
        assert_eq!(rig.after(0), ["state 5 asking"]);
        assert!(rig.after(10_000).is_empty());
        rig.steam.mark(5, INSTALLED); // its files go later
        assert!(rig.after(2900).is_empty());
        rig.steam.mark(5, SUBSCRIBED | INSTALLED); // it is back
        assert!(rig.after(250).is_empty());
        rig.steam.mark(5, INSTALLED);
        assert!(rig.after(2900).is_empty());
        assert_eq!(rig.after(100), ["state 5 gone"]);
        assert_eq!(rig.steam.asked(), ["-5"]);
    }

    #[test]
    fn a_steam_that_is_ending_says_nothing_about_an_item() {
        let mut rig = Rig::new();
        rig.steam.mark(5, SUBSCRIBED | INSTALLED);
        rig.take(&["unsubscribe 5"]);
        rig.after(0);
        // It has forgotten all marks, but still runs for a moment.
        rig.steam.mark(5, 0);
        assert!(rig.after(250).is_empty());
        rig.steam.has_ended.set(true);
        assert_eq!(rig.after(2500), ["failed closed"]);
    }

    #[test]
    fn one_without_a_mark_is_only_gone_after_a_while() {
        let mut rig = Rig::new();
        rig.take(&["unsubscribe 6"]);
        rig.after(0);
        assert!(rig.after(2900).is_empty());
        assert_eq!(rig.after(100), ["state 6 gone"]);
    }

    #[test]
    fn what_steam_doesnt_do_is_refused_and_the_next_one_begins() {
        let mut rig = Rig::new();
        rig.steam.mark(6, SUBSCRIBED);
        rig.take(&["subscribe 5", "unsubscribe 6"]);
        rig.after(0);
        assert!(rig.after(19_900).is_empty());
        assert_eq!(rig.after(100), ["state 5 refused", "state 6 asking"]);
        assert_eq!(rig.after(20_000), ["state 6 refused"]);
        assert_eq!(rig.steam.asked(), ["+5", "-6"]);
    }

    #[test]
    fn a_mark_that_goes_late_is_no_refusal() {
        let mut rig = Rig::new();
        rig.steam.mark(5, SUBSCRIBED);
        rig.steam.mark(6, SUBSCRIBED);
        rig.take(&["unsubscribe 5", "unsubscribe 6"]);
        rig.after(0);
        assert!(rig.after(19_000).is_empty());
        rig.steam.mark(5, 0);
        assert!(rig.after(2900).is_empty());
        assert_eq!(rig.after(100), ["state 5 gone", "state 6 asking"]);
        // One that comes back is.
        assert!(rig.after(19_000).is_empty());
        rig.steam.mark(6, 0);
        assert!(rig.after(2000).is_empty());
        rig.steam.mark(6, SUBSCRIBED);
        assert_eq!(rig.after(250), ["state 6 refused"]);
    }

    #[test]
    fn a_steam_that_ends_is_told_and_nothing_else() {
        let mut rig = Rig::new();
        rig.steam.mark(6, SUBSCRIBED | INSTALLED);
        rig.take(&["unsubscribe 6"]);
        rig.after(0);
        rig.steam.has_ended.set(true);
        assert_eq!(rig.steam.state(6), 0);
        assert_eq!(rig.after(250), ["failed closed"]);
    }

    #[test]
    fn it_is_over_after_ten_seconds_without_work() {
        let mut rig = Rig::new();
        rig.after(9_900);
        assert!(!rig.is_over());
        rig.after(100);
        assert!(rig.is_over());
        rig.take(&["subscribe 5"]);
        assert!(!rig.is_over());
        rig.after(0);
        rig.after(15_000);
        assert!(!rig.is_over());
        rig.steam.mark(5, SUBSCRIBED);
        rig.after(0);
        // A long download is work.
        rig.after(3_600_000);
        assert!(!rig.is_over());
        rig.steam.mark(5, SUBSCRIBED | INSTALLED);
        assert_eq!(rig.after(0), ["state 5 done"]);
        rig.after(9_900);
        assert!(!rig.is_over());
        rig.after(100);
        assert!(rig.is_over());
    }

    /// Runs it with these orders and tells what it has said, and how long it took.
    fn run_with(orders: &[Order], keep_open: bool) -> (String, Duration) {
        let (tell, told) = channel();
        for order in orders {
            tell.send(*order).unwrap();
        }
        let kept = keep_open.then_some(tell);
        let begin = Instant::now();
        let running = thread::spawn(move || {
            let (mut out, steam) = (
                Vec::new(),
                MadeUp {
                    quick: true,
                    ..Default::default()
                },
            );
            run(&steam, &told, &mut out);
            String::from_utf8(out).unwrap()
        });
        let said = running.join().unwrap();
        drop(kept);
        (said, begin.elapsed())
    }

    #[test]
    fn it_ends_when_told_or_when_nobody_listens() {
        let (said, took) = run_with(&[Order::Quit], true);
        assert_eq!(said, "ready\n");
        assert!(took < Duration::from_secs(3));
        let (said, took) = run_with(&[], false);
        assert_eq!(said, "ready\n");
        assert!(took < Duration::from_secs(3));

        struct Nobody;
        impl Write for Nobody {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (_tell, told) = channel();
        let begin = Instant::now();
        run(&MadeUp::default(), &told, Nobody);
        assert!(begin.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn it_ends_by_itself_after_its_work() {
        let (said, took) = run_with(&[Order::Subscribe(5)], true);
        assert_eq!(said, "ready\nstate 5 asking\nstate 5 done\n");
        assert!(took >= IDLE && took < IDLE * 2, "{took:?}");
    }
}
