//! Schedules and event triggers.
//!
//! Lua records a job. This crate decides when it may run.
//! The desktop client does not link this crate.

mod board;
mod error;
mod gate;
mod when;

pub use board::{
    Board, Finish, Origin, Policy, Row, Run, Saved, Stopped, event_spec, format_unix, schedule_spec,
};
pub use error::ScheduleError;
pub use gate::{
    CHAIN_CAP, CatchUp, Overlap, Owner, Spec, When, parse_catch_up, parse_overlap,
    valid_event as valid_event_name, valid_name,
};
pub use when::{Schedule, label as schedule_label, parse as parse_when, parse_rate, rate_label};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub created_by: String,
    pub session: String,
    pub reason: String,
}

/// Read `@mancer` keys from leading Lua comments.
pub fn read_header(text: &str) -> Header {
    let mut header = Header {
        created_by: String::new(),
        session: String::new(),
        reason: String::new(),
    };
    for line in text.lines().take(16) {
        let Some(rest) = line.trim().strip_prefix("--") else {
            continue;
        };
        let rest = rest.trim();
        let Some(rest) = rest.strip_prefix("@mancer") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let value = parts.collect::<Vec<_>>().join(" ");
        let value = value.chars().take(128).collect::<String>();
        match key {
            "created_by" => header.created_by = value,
            "session" => header.session = value,
            "reason" => header.reason = value,
            _ => {}
        }
    }
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_keeps_the_agent_identity() {
        let text = "-- @mancer created_by harn\n-- @mancer session thread-1\n-- @mancer reason watch crashes\n";
        let header = read_header(text);
        assert_eq!(header.created_by, "harn");
        assert_eq!(header.session, "thread-1");
        assert_eq!(header.reason, "watch crashes");
    }
}
