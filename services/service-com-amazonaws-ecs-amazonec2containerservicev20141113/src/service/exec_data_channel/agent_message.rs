// SPDX-License-Identifier: CC0-1.0

//! The MESSAGE a session's data channel carries, which is the Session Manager data channel's
//! own framing and so the one every service of this workspace that carries such a channel
//! frames with: it lives in the shared crate
//! ([`::service_common::session_manager_agent_message`], which states the header's fields,
//! the message types and the payload types) rather than a second time here.
//!
//! Re-exported under this path because that is where a client of an execute-command session
//! reads one, so nothing that named it has to be rewritten.

pub use ::service_common::session_manager_agent_message::*;
