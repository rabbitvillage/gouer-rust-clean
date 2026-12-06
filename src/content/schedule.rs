use super::message::Content;
use anyhow::{Result, bail};
use chrono::{Datelike, TimeZone, Timelike};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Schedule {
    Interval {
        seconds: i64,
        origin: i64,
    },
    Weekly {
        hour: u32,
        minute: u32,
        days: Vec<u32>,
        timezone: String,
    },
    Once {
        at: i64,
    },
}
impl Schedule {
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Interval { seconds, .. } => {
                if *seconds < 60 || *seconds > 31_536_000 {
                    bail!("公告間隔需介於一分鐘至一年。");
                }
            }
            Self::Weekly {
                hour,
                minute,
                days,
                timezone,
            } => {
                if *hour > 23
                    || *minute > 59
                    || days.is_empty()
                    || days.iter().any(|d| !(1..=7).contains(d))
                {
                    bail!("公告時間或星期無效。");
                }
                let _: chrono_tz::Tz = timezone.parse()?;
            }
            Self::Once { .. } => {}
        }
        Ok(())
    }
    pub fn next_after(&self, at: i64) -> Result<Option<i64>> {
        self.validate()?;
        match self {
            Self::Once { at: scheduled } => Ok((*scheduled > at).then_some(*scheduled)),
            Self::Interval { seconds, origin } => {
                if at < *origin {
                    return Ok(Some(*origin));
                };
                Ok(Some(
                    origin
                        .checked_add(
                            ((at - origin) / seconds + 1)
                                .checked_mul(*seconds)
                                .ok_or_else(|| anyhow::anyhow!("schedule overflow"))?,
                        )
                        .ok_or_else(|| anyhow::anyhow!("schedule overflow"))?,
                ))
            }
            Self::Weekly {
                hour,
                minute,
                days,
                timezone,
            } => {
                let tz: chrono_tz::Tz = timezone.parse()?;
                // Choose the first occurrence of a repeated wall time; skip nonexistent DST times.
                for candidate in ((at / 60 + 1) * 60..=(at + 8 * 86400)).step_by(60) {
                    let local = tz
                        .timestamp_opt(candidate, 0)
                        .single()
                        .ok_or_else(|| anyhow::anyhow!("invalid schedule timestamp"))?;
                    if local.hour() == *hour
                        && local.minute() == *minute
                        && days.contains(&local.weekday().number_from_monday())
                    {
                        if let chrono::LocalResult::Ambiguous(first, _) =
                            tz.from_local_datetime(&local.naive_local())
                            && first.timestamp() != candidate
                        {
                            continue;
                        }
                        return Ok(Some(candidate));
                    }
                }
                Ok(None)
            }
        }
    }
}
/// Daily sending hours of a scheduled post (A8 stage two): minutes after local
/// midnight, both ends included; `end < start` runs across midnight.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub start: u32,
    pub end: u32,
    pub timezone: String,
}
impl Window {
    pub fn validate(&self) -> Result<()> {
        if self.start >= 1440 || self.end >= 1440 {
            bail!("時段格式：09:00-22:00。");
        }
        if self.start == self.end {
            bail!("時段的開始與結束不能相同。");
        }
        let _: chrono_tz::Tz = self.timezone.parse()?;
        Ok(())
    }
    fn contains_in(&self, tz: &chrono_tz::Tz, at: i64) -> Result<bool> {
        let local = tz
            .timestamp_opt(at, 0)
            .single()
            .ok_or_else(|| anyhow::anyhow!("invalid timestamp"))?;
        let minute = local.hour() * 60 + local.minute();
        Ok(if self.start < self.end {
            (self.start..=self.end).contains(&minute)
        } else {
            minute >= self.start || minute <= self.end
        })
    }
    pub fn contains(&self, at: i64) -> Result<bool> {
        self.contains_in(&self.timezone.parse()?, at)
    }
    /// The first minute after `at` (which lies outside) when the window is open.
    fn next_open(&self, tz: &chrono_tz::Tz, at: i64) -> Result<i64> {
        let local = tz
            .timestamp_opt(at, 0)
            .single()
            .ok_or_else(|| anyhow::anyhow!("invalid timestamp"))?;
        let minute = i64::from(local.hour() * 60 + local.minute());
        let wait = (i64::from(self.start) - minute).rem_euclid(1440).max(1);
        let mut candidate = at / 60 * 60 + wait * 60;
        // Daylight saving can move the wall clock; walk until the window is open.
        for _ in 0..=180 {
            if self.contains_in(tz, candidate)? {
                return Ok(candidate);
            }
            candidate += 60;
        }
        // Still closed (a very short window on a clock-change day): the caller
        // moves on from here to the next slot.
        Ok(candidate)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Announcement {
    pub id: String,
    pub enabled: bool,
    pub schedule: Schedule,
    pub content: Content,
    /// Each post deletes the one before it once it is delivered.
    #[serde(default)]
    pub delete_previous: bool,
    /// 刪除上一條的延後 (10-03 業主): how many seconds after a post lands the
    /// one before it is deleted (0: at once). Left out when 0, so a post
    /// saved before is the post it was.
    #[serde(default, skip_serializing_if = "at_once")]
    pub delete_previous_delay: i64,
    /// Each post is pinned, without a notification.
    #[serde(default)]
    pub pin: bool,
    /// Daily sending hours; none sends around the clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Window>,
    /// First and last moment to send (0 = open-ended).
    #[serde(default)]
    pub starts_at: i64,
    #[serde(default)]
    pub ends_at: i64,
}
/// The longest a post waits before the one before it is deleted: a day
/// (the platform deletes nothing older than 48 hours for a bot).
pub const MAX_PREVIOUS_DELAY: i64 = 86_400;
fn at_once(delay: &i64) -> bool {
    *delay == 0
}
impl Announcement {
    pub fn validate(&self) -> Result<()> {
        self.schedule.validate()?;
        if !(0..=MAX_PREVIOUS_DELAY).contains(&self.delete_previous_delay) {
            bail!("刪除上一條的延後時間須在 24 小時以內。");
        }
        if let Some(window) = &self.window {
            window.validate()?;
        }
        if self.starts_at < 0 || self.ends_at < 0 {
            bail!("日期格式：2026-10-01。");
        }
        if self.starts_at > 0 && self.ends_at > 0 && self.ends_at < self.starts_at {
            bail!("結束日期不能早於開始日期。");
        }
        Ok(())
    }
    /// The next send after `at`: the schedule's next slot that falls inside the
    /// start and end dates and the daily hours.
    pub fn next_after(&self, at: i64) -> Result<Option<i64>> {
        self.validate()?;
        let tz: Option<chrono_tz::Tz> = match &self.window {
            Some(window) => Some(window.timezone.parse()?),
            None => None,
        };
        let mut cursor = if self.starts_at > 0 {
            at.max(self.starts_at - 1)
        } else {
            at
        };
        // A slot outside the hours jumps to the next opening. Weekly and one-off
        // slots keep their wall time, so a few tries decide; intervals get a year.
        let tries = match self.schedule {
            Schedule::Interval { .. } => 400,
            Schedule::Weekly { .. } => 8,
            Schedule::Once { .. } => 1,
        };
        for _ in 0..tries {
            let Some(slot) = self.schedule.next_after(cursor)? else {
                return Ok(None);
            };
            if self.ends_at > 0 && slot > self.ends_at {
                return Ok(None);
            }
            match (&self.window, &tz) {
                (Some(window), Some(tz)) if !window.contains_in(tz, slot)? => {
                    cursor = window.next_open(tz, slot)? - 1;
                }
                _ => return Ok(Some(slot)),
            }
        }
        Ok(None)
    }
    /// Whether a post may still go out at `at` (a late one after a restart is
    /// dropped once it is past the hours or the end date).
    pub fn sendable(&self, at: i64) -> Result<bool> {
        if self.ends_at > 0 && at > self.ends_at {
            return Ok(false);
        }
        match &self.window {
            Some(window) => window.contains(at),
            None => Ok(true),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Night {
    pub enabled: bool,
    pub notify: bool,
    pub start_hour: u32,
    pub end_hour: u32,
    /// Minutes past the hour (09-29: 23:30–07:15). Left out when 0, so a
    /// night saved before keeps its saved policy unchanged.
    #[serde(skip_serializing_if = "on_the_hour")]
    pub start_minute: u32,
    #[serde(skip_serializing_if = "on_the_hour")]
    pub end_minute: u32,
    pub timezone: String,
    /// 全員禁言 ("all"), or 禁止媒體 ("media": text still goes). Left out when
    /// "all", so groups that never chose keep their saved policy unchanged.
    #[serde(skip_serializing_if = "mutes_everyone")]
    pub mode: String,
}
fn mutes_everyone(mode: &str) -> bool {
    mode == "all"
}
fn on_the_hour(minute: &u32) -> bool {
    *minute == 0
}
impl Default for Night {
    /// 23:00 to 07:00 in the deployment's timezone (09-29: every feature's
    /// default is `lang::default_timezone`; a group's saved one stays).
    fn default() -> Self {
        Self {
            enabled: false,
            notify: true,
            start_hour: 23,
            end_hour: 7,
            start_minute: 0,
            end_minute: 0,
            timezone: crate::bot::lang::default_timezone(),
            mode: "all".into(),
        }
    }
}
impl Night {
    /// Whether the night only stops media (禁止媒體).
    pub fn media_only(&self) -> bool {
        self.mode == "media"
    }
    /// When the night starts and ends, in minutes after local midnight.
    pub fn window(&self) -> (u32, u32) {
        (
            self.start_hour * 60 + self.start_minute,
            self.end_hour * 60 + self.end_minute,
        )
    }
    pub fn closed(&self, at: i64) -> Result<bool> {
        let (start, end) = self.window();
        if !self.enabled || start == end {
            return Ok(false);
        }
        if self.start_hour > 23
            || self.end_hour > 23
            || self.start_minute > 59
            || self.end_minute > 59
        {
            bail!("夜間時段無效。");
        }
        let tz: chrono_tz::Tz = self.timezone.parse()?;
        let local = tz
            .timestamp_opt(at, 0)
            .single()
            .ok_or_else(|| anyhow::anyhow!("invalid timestamp"))?;
        let minute = local.hour() * 60 + local.minute();
        Ok(if start < end {
            minute >= start && minute < end
        } else {
            minute >= start || minute < end
        })
    }
}
