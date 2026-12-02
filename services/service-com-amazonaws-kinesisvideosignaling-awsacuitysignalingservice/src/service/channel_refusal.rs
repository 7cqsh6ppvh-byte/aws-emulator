// SPDX-License-Identifier: CC0-1.0

//! How this data plane WORDS a `ChannelARN` it cannot serve, for every route that takes
//! one.
//!
//! Both operations take the same `ChannelARN` member, and a value of it fails in the same
//! two ways on both: it is not a channel ARN at all, or it names a channel that does not
//! exist. The service answers each with one sentence of its own, so the two routes cannot
//! word one failure twice:
//!
//! * a value that is not a Kinesis Video signaling-channel ARN is [`INVALID_CHANNEL_ARN`]:
//!   fixed text, with nothing of the request in it. This is the SERVICE's own refusal of a
//!   value its own code could not parse — the modelled `@pattern` describing that same value
//!   is not applied to a request at all ([`super::unenforced_member_patterns`]), so such a
//!   value reaches a handler and is worded here, rather than by a constraint report echoing
//!   the caller's value and the model's regular expression back.
//! * a well-formed ARN for a channel nobody created, or one that has been deleted, is
//!   [`channel_does_not_exist`]: the CHANNEL NAME out of the ARN, and the service's fixed
//!   remainder — never the whole ARN.

/// The error code this service names for every bad input, on both routes: the modelled
/// `InvalidArgumentException` — "The value for this input parameter is invalid".
pub const INVALID_ARGUMENT: &str = "InvalidArgumentException";

/// What the service answers a `ChannelARN` that is not one: entirely fixed text, with no
/// request value interpolated.
pub const INVALID_CHANNEL_ARN: &str = "Invalid Channel ARN !";

/// What it answers a well-formed `ChannelARN` for a channel that does not exist: the
/// channel NAME the ARN carries, and the fixed remainder.
#[must_use]
pub fn channel_does_not_exist(channel_name: &str) -> String {
    format!("{channel_name} channel does not exist !")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_channel_is_named_by_its_channel_name_alone() {
        // The rows span the channel names an ARN carries: the plain form, one with the
        // characters the modelled name pattern admits, and a single character.
        let cases: &[&str] = &["demo-channel", "alexa.channel_2", "a"];
        for name in cases {
            let message = channel_does_not_exist(name);
            assert_eq!(
                message,
                format!("{name} channel does not exist !"),
                "case {name:?}: expected the service's sentence, got {message:?}"
            );
            assert!(
                !message.contains("arn:"),
                "case {name:?}: the message must not carry the ARN, got {message:?}"
            );
        }
    }
}
