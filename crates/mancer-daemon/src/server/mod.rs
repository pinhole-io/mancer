//! Multi-client socket server, durable approvals, and concurrent turn execution.

use mancer_protocol::{ServerNotice, cap};

pub(crate) mod approvals;
mod desk;
mod dispatch;
mod hub;
mod mcp_sessions;
mod questions;
mod socket;
mod turn;

pub(crate) use hub::Hub;
pub(crate) use socket::serve;

pub(crate) fn lua_config_event(issues: Vec<String>) -> ServerNotice {
    let issues = issues
        .into_iter()
        .flat_map(|issue| {
            issue
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(cap)
                .collect::<Vec<_>>()
        })
        .collect();
    ServerNotice::LuaConfig { issues }
}

#[cfg(test)]
mod tests;
