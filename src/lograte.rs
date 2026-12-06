//! Timing lines kept readable in a burst (10-01, the 业主「后台日志都在跑入群
//! 信息」; 使用者: 不能一直卡在背景日誌). One line per update and one per
//! platform call is the evidence latency work reads, and stays as it is
//! while traffic is ordinary. Past `EACH_SECOND` lines of a kind in one
//! second the rest are counted instead, and one line every `SUMMARY_EVERY`
//! seconds says how many there were and the slowest. A failure is always
//! written on its own line.
//!
//! A warning that would repeat with every message is written once an
//! interval for each subject instead (`due`, 10-03).
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

/// Lines of one kind written one by one in a second.
pub const EACH_SECOND: u32 = 5;
/// Seconds between a kind's summaries while lines are being counted.
pub const SUMMARY_EVERY: i64 = 10;

#[derive(Default)]
struct Kind {
    second: i64,
    written: u32,
    counted: u64,
    slowest_ms: u64,
    since: i64,
}
static KINDS: LazyLock<Mutex<HashMap<&'static str, Kind>>> = LazyLock::new(Default::default);

/// What a summary says: lines counted since the last one, the slowest of
/// them, and over how many seconds.
#[derive(Debug, PartialEq, Eq)]
pub struct Summary {
    pub lines: u64,
    pub slowest_ms: u64,
    pub seconds: i64,
}

/// Whether this line of `kind` is written on its own (`true`), and the
/// summary that is due, if any. A failure is always written.
pub fn note_at(kind: &'static str, elapsed_ms: u64, ok: bool, now: i64) -> (bool, Option<Summary>) {
    let mut kinds = KINDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let state = kinds.entry(kind).or_default();
    if state.second != now {
        state.second = now;
        state.written = 0;
    }
    let write = !ok || state.written < EACH_SECOND;
    if write {
        state.written += 1;
    } else {
        if state.counted == 0 {
            state.since = now;
        }
        state.counted += 1;
        state.slowest_ms = state.slowest_ms.max(elapsed_ms);
    }
    let summary = (state.counted > 0 && now - state.since >= SUMMARY_EVERY).then(|| {
        let summary = Summary {
            lines: state.counted,
            slowest_ms: state.slowest_ms,
            seconds: now - state.since,
        };
        state.counted = 0;
        state.slowest_ms = 0;
        summary
    });
    (write, summary)
}
/// `note_at` now, with the summary written to the log. Whether the caller
/// writes its own line.
pub fn note(kind: &'static str, elapsed_ms: u64, ok: bool) -> bool {
    let (write, summary) = note_at(kind, elapsed_ms, ok, crate::db::now());
    if let Some(summary) = summary {
        tracing::info!(
            kind,
            lines = summary.lines,
            slowest_ms = summary.slowest_ms,
            seconds = summary.seconds,
            "busy: lines summarized"
        );
    }
    write
}

/// Seconds between two warnings about the same subject (`due`).
pub const WARN_EVERY: i64 = 600;
/// Subjects remembered at once; past it the ones whose time is up go.
const WARNED_LIMIT: usize = 10_000;
type Warned = Mutex<HashMap<(&'static str, i64, i64), i64>>;
static WARNED: LazyLock<Warned> = LazyLock::new(Default::default);

/// Whether a warning of `kind` about `subject` is written now: the first
/// is, then one every `WARN_EVERY` seconds for as long as it goes on. For a
/// fault met again on every message (a group's required channel the
/// platform will not answer for, 10-03): the log says so once, not once a
/// message.
pub fn due_at(kind: &'static str, subject: (i64, i64), now: i64) -> bool {
    let mut warned = WARNED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let key = (kind, subject.0, subject.1);
    if warned
        .get(&key)
        .is_some_and(|last| now - *last < WARN_EVERY)
    {
        return false;
    }
    if warned.len() >= WARNED_LIMIT {
        warned.retain(|_, last| now - *last < WARN_EVERY);
        if warned.len() >= WARNED_LIMIT {
            warned.clear();
        }
    }
    warned.insert(key, now);
    true
}
/// `due_at` now.
pub fn due(kind: &'static str, subject: (i64, i64)) -> bool {
    due_at(kind, subject, crate::db::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_is_counted_and_summarized_while_failures_stay_on_their_own_lines() {
        let at = 1_900_000_000;
        // Ordinary traffic: every line is written.
        for second in 0..3 {
            for _ in 0..EACH_SECOND {
                assert_eq!(note_at("test call", 10, true, at + second), (true, None));
            }
        }
        // A burst: five written, the rest counted; a failure is written.
        let burst = at + 10;
        let written = (0..100)
            .filter(|n| note_at("test call", 20 + n, true, burst).0)
            .count();
        assert_eq!(written, EACH_SECOND as usize);
        assert_eq!(note_at("test call", 5, false, burst), (true, None));
        // Ten seconds on, the summary: 95 lines, the slowest of them.
        let (write, summary) = note_at("test call", 7, true, burst + SUMMARY_EVERY);
        assert!(write);
        assert_eq!(
            summary,
            Some(Summary {
                lines: 95,
                slowest_ms: 119,
                seconds: SUMMARY_EVERY
            })
        );
        // Nothing more to say until lines are counted again.
        assert_eq!(
            note_at("test call", 7, true, burst + SUMMARY_EVERY + 1),
            (true, None)
        );
    }

    #[test]
    fn a_repeated_warning_is_written_once_an_interval_for_each_subject() {
        let at = 1_900_000_000;
        assert!(due_at("test warning", (-1, -2), at));
        // Met again on every message: nothing more until the interval is up.
        assert!(!due_at("test warning", (-1, -2), at + 1));
        assert!(!due_at("test warning", (-1, -2), at + WARN_EVERY - 1));
        assert!(due_at("test warning", (-1, -2), at + WARN_EVERY));
        assert!(!due_at("test warning", (-1, -2), at + WARN_EVERY + 1));
        // Another channel, another group and another kind are their own.
        assert!(due_at("test warning", (-1, -3), at + 1));
        assert!(due_at("test warning", (-9, -2), at + 1));
        assert!(due_at("another warning", (-1, -2), at + 1));
    }
}
