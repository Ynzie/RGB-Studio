//! What RGB Studio and its helper for Steam say to each other: short lines of
//! fixed words and numbers. Each side takes the other's as those of a stranger, so
//! anything else counts as nothing.

use std::fmt::{self, Display};
use std::io::{self, BufRead, BufReader, Read};

/// The number of an item of the Workshop: digits, as Steam itself writes it.
pub fn id(text: &str) -> Option<u64> {
    number(text).filter(|&id| id > 0)
}

/// One way to write each: no sign, and no zeros before it.
fn number(text: &str) -> Option<u64> {
    let number = text.parse().ok()?;
    (u64::to_string(&number) == text).then_some(number)
}

/// What the helper is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Subscribe(u64),
    Unsubscribe(u64),
    Quit,
}

impl Order {
    pub fn read(line: &str) -> Option<Order> {
        let words: Vec<&str> = line.split(' ').collect();
        match words[..] {
            ["subscribe", item] => Some(Order::Subscribe(id(item)?)),
            ["unsubscribe", item] => Some(Order::Unsubscribe(id(item)?)),
            ["quit"] => Some(Order::Quit),
            _ => None,
        }
    }
}

impl Display for Order {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Order::Subscribe(id) => write!(f, "subscribe {id}"),
            Order::Unsubscribe(id) => write!(f, "unsubscribe {id}"),
            Order::Quit => write!(f, "quit"),
        }
    }
}

/// What the helper says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// Steam listens.
    Ready,
    /// Nothing can be done, and it ends.
    Failed(Trouble),
    State(u64, State),
}

/// Why nothing can be done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// It was started with admin rights.
    Admin,
    /// This folder has no `steam_api64.dll`.
    Missing,
    /// That one can't be loaded, or lacks something.
    Unfit,
    /// Steam doesn't run, or not any more.
    Closed,
    /// Steam runs and doesn't want to. It doesn't always say why.
    Refused,
}

impl Trouble {
    const ALL: [(Trouble, &str); 5] = [
        (Trouble::Admin, "admin"),
        (Trouble::Missing, "missing"),
        (Trouble::Unfit, "unfit"),
        (Trouble::Closed, "closed"),
        (Trouble::Refused, "refused"),
    ];
}

/// How far it is with one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Steam was asked and hasn't done it yet.
    Asking,
    /// It is subscribed to, but not all of it is there. In bytes, and `of` is 0 as
    /// long as Steam doesn't say how many there are.
    Downloading { done: u64, of: u64 },
    /// It is subscribed to, and Steam has all of it.
    Done,
    /// It isn't subscribed to any more.
    Gone,
    /// Steam hasn't done it.
    Refused,
}

impl Said {
    pub fn read(line: &str) -> Option<Said> {
        let words: Vec<&str> = line.split(' ').collect();
        let state = |item, state| Some(Said::State(id(item)?, state));
        match words[..] {
            ["ready"] => Some(Said::Ready),
            ["failed", word] => {
                let trouble = Trouble::ALL.iter().find(|(_, name)| *name == word);
                trouble.map(|(trouble, _)| Said::Failed(*trouble))
            }
            ["state", item, "asking"] => state(item, State::Asking),
            ["state", item, "downloading", done, of] => {
                let (done, of) = (number(done)?, number(of)?);
                state(item, State::Downloading { done, of })
            }
            ["state", item, "done"] => state(item, State::Done),
            ["state", item, "gone"] => state(item, State::Gone),
            ["state", item, "refused"] => state(item, State::Refused),
            _ => None,
        }
    }
}

impl Display for Said {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Said::Ready => write!(f, "ready"),
            Said::Failed(trouble) => {
                let word = Trouble::ALL.iter().find(|(one, _)| one == trouble);
                write!(f, "failed {}", word.map_or("", |(_, word)| word))
            }
            Said::State(id, state) => match state {
                State::Asking => write!(f, "state {id} asking"),
                State::Downloading { done, of } => {
                    write!(f, "state {id} downloading {done} {of}")
                }
                State::Done => write!(f, "state {id} done"),
                State::Gone => write!(f, "state {id} gone"),
                State::Refused => write!(f, "state {id} refused"),
            },
        }
    }
}

/// No line that means something is as long.
const LONGEST: usize = 100;

/// Hands over line by line, until the other side has closed its end or `each` says
/// that it is enough. Of a line that is too long nothing is kept.
pub fn read_lines(from: impl Read, mut each: impl FnMut(&str) -> bool) -> io::Result<()> {
    let mut from = BufReader::new(from);
    let mut line = Vec::new();
    let mut too_long = false;
    loop {
        let part = match from.fill_buf() {
            Ok(part) => part,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if part.is_empty() {
            return Ok(()); // a line without an end doesn't count
        }
        let end = part.iter().position(|&byte| byte == b'\n');
        let some = &part[..end.unwrap_or(part.len())];
        too_long |= line.len() + some.len() > LONGEST;
        if !too_long {
            line.extend(some);
        }
        let read = some.len() + usize::from(end.is_some());
        from.consume(read);
        if end.is_none() {
            continue;
        }
        let text = std::str::from_utf8(&line).ok().filter(|_| !too_long);
        if let Some(text) = text {
            if !each(text.strip_suffix('\r').unwrap_or(text)) {
                return Ok(());
            }
        }
        line.clear();
        too_long = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_items_number_has_only_digits() {
        assert_eq!(id("1234567"), Some(1_234_567));
        assert_eq!(id("18446744073709551615"), Some(u64::MAX));
        for bad in [
            "",
            "0",
            "007",
            "+7",
            "-7",
            " 7",
            "7 ",
            "7a",
            "0x7",
            "../7",
            "\u{ff11}",
            "18446744073709551616",
        ] {
            assert_eq!(id(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn both_sides_read_what_the_other_writes() {
        for (order, line) in [
            (Order::Subscribe(5), "subscribe 5"),
            (
                Order::Unsubscribe(u64::MAX),
                "unsubscribe 18446744073709551615",
            ),
            (Order::Quit, "quit"),
        ] {
            assert_eq!(order.to_string(), line);
            assert_eq!(Order::read(line), Some(order));
        }
        let half = State::Downloading { done: 5, of: 10 };
        let all = [
            (Said::Ready, "ready"),
            (Said::Failed(Trouble::Admin), "failed admin"),
            (Said::Failed(Trouble::Missing), "failed missing"),
            (Said::Failed(Trouble::Unfit), "failed unfit"),
            (Said::Failed(Trouble::Closed), "failed closed"),
            (Said::Failed(Trouble::Refused), "failed refused"),
            (Said::State(7, State::Asking), "state 7 asking"),
            (Said::State(7, half), "state 7 downloading 5 10"),
            (Said::State(7, State::Done), "state 7 done"),
            (Said::State(7, State::Gone), "state 7 gone"),
            (Said::State(7, State::Refused), "state 7 refused"),
        ];
        for (said, line) in all {
            assert_eq!(said.to_string(), line);
            assert_eq!(Said::read(line), Some(said));
        }
    }

    #[test]
    fn anything_else_is_nothing() {
        for line in [
            "",
            " ",
            "Subscribe 5",
            "subscribe",
            "subscribe  5",
            "subscribe 5 6",
            "subscribe 05",
            "subscribe five",
            "quit now",
            " quit",
            "ready",
        ] {
            assert_eq!(Order::read(line), None, "{line:?}");
        }
        for line in [
            "",
            "ready 1",
            "failed",
            "failed <b>x</b>",
            "failed closed now",
            "state 7",
            "state 7 nice",
            "state x done",
            "state 7 done 5 10",
            "state 7 downloading",
            "state 7 downloading 5",
            "state 7 downloading 5 -1",
            "state 7 downloading 5 1e3",
            "state 7 downloading 5 18446744073709551616",
            "quit",
        ] {
            assert_eq!(Said::read(line), None, "{line:?}");
        }
    }

    fn lines_of(from: impl Read) -> Vec<String> {
        let mut all = Vec::new();
        read_lines(from, |line| {
            all.push(line.to_string());
            true
        })
        .unwrap();
        all
    }

    /// Gives it in pieces of so many bytes.
    struct Slowly<'a>(&'a [u8], usize);

    impl Read for Slowly<'_> {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let some = self.1.min(self.0.len()).min(into.len());
            into[..some].copy_from_slice(&self.0[..some]);
            self.0 = &self.0[some..];
            Ok(some)
        }
    }

    #[test]
    fn lines_are_read_however_they_come() {
        let text = b"ready\r\nstate 7 done\n\n\xff\xfe\nquit\nstate 7 go";
        for piece in [1, 2, 3, 7, 1000] {
            let lines = lines_of(Slowly(text, piece));
            assert_eq!(lines, ["ready", "state 7 done", "", "quit"], "{piece}");
        }
    }

    #[test]
    fn a_line_that_is_too_long_is_left_out() {
        let fits = "x".repeat(LONGEST);
        let long = "x".repeat(LONGEST + 1);
        let endless = "ready ".repeat(1_000_000);
        let text = format!("{fits}\n{long}\nready\n{endless}\nquit\n");
        for piece in [1, 99, 5000] {
            let lines = lines_of(Slowly(text.as_bytes(), piece));
            assert_eq!(lines, [fits.as_str(), "ready", "quit"], "{piece}");
        }
    }

    #[test]
    fn reading_ends_when_it_is_enough() {
        let mut read = 0;
        read_lines(&b"a\nb\nc\n"[..], |line| {
            read += 1;
            line != "b"
        })
        .unwrap();
        assert_eq!(read, 2);
    }
}
