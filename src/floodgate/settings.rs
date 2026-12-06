//! The flood queue's own settings (its `floodgate` row): how many answer at
//! once, and what starts the queue. Nothing here is read from, or written
//! to, 入群驗證's settings.
use serde::{Deserialize, Serialize};

pub const KEY: &str = "floodgate";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Floodgate {
    /// Members answering at once when the group's questions are in private
    /// (Telegram's ~30 messages a second, shared by the whole bot).
    pub slots_private: i64,
    /// Members answering at once when they answer in the group (its 20
    /// messages a minute, shared with everything else the bot says there).
    pub slots_group: i64,
    /// Arrivals within `trigger_seconds` that start the queue.
    pub trigger_count: i64,
    pub trigger_seconds: i64,
}
impl Default for Floodgate {
    /// The user's 10-01 choices: 50 in private, 10 in the group; 10 arrivals
    /// within a minute.
    fn default() -> Self {
        Self {
            slots_private: 50,
            slots_group: 10,
            trigger_count: 10,
            trigger_seconds: 60,
        }
    }
}
impl Floodgate {
    /// Read values kept in range, whatever was stored.
    pub fn bounded(&self) -> Self {
        Self {
            slots_private: self.slots_private.clamp(1, 500),
            slots_group: self.slots_group.clamp(1, 50),
            trigger_count: self.trigger_count.clamp(2, 1000),
            trigger_seconds: self.trigger_seconds.clamp(10, 3600),
        }
    }
}
