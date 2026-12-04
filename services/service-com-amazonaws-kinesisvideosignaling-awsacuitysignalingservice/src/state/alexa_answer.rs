// SPDX-License-Identifier: CC0-1.0

//! The `Answer` an Alexa offer is reported with: the member a RELAYED answer travels in, and
//! the requirement it has to meet to travel there.
//!
//! `SendAlexaOfferToMaster` "sends the Alexa Session Description Protocol (SDP) offer to the
//! master peer… This API returns the SDP answer from the connected master. If the master is
//! not connected to the signaling channel, redelivery requests are made until the message
//! expires" (`smithy_query(query="doc",shape="SendAlexaOfferToMaster")`). So the ONE source
//! of this member is the master peer attached to the channel's signaling data plane
//! ([`crate::service::wss`] routes the offer to it and its answer back), and an offer no such
//! peer described a session for is reported with NO answer at all: the call is still
//! accepted, and nothing in this crate composes a session description to stand in for a
//! device that never answered.
//!
//! What this module owns is therefore the member's own REQUIREMENT: what a master sent is
//! reported only when the modelled `Answer` can carry it.

/// Upper bound of the modelled `@length` on `Answer`
/// (`smithy_query(query="shape", shape="Answer")`: len 1..10000), the output member a
/// relayed answer travels in. Stated here once for this crate.
pub const MAX_ANSWER_LEN: usize = 10_000;

/// Lower bound of that same `@length`: the member cannot carry an empty answer, so a master
/// that sent nothing has sent no answer.
pub const MIN_ANSWER_LEN: usize = 1;

/// The `Answer` an offer is reported with, out of what a master peer sent back for it.
///
/// `None` when no master answered the offer, and `None` as well when what one sent cannot
/// travel in the member: an answer outside the modelled `@length` is reported as no answer
/// rather than as a value the member forbids.
#[must_use]
pub fn reportable_answer(sent_by_the_master: Option<String>) -> Option<String> {
    sent_by_the_master.filter(|answer| (MIN_ANSWER_LEN..=MAX_ANSWER_LEN).contains(&answer.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the member carries what a master sent when the modelled `@length` admits it, and
    /// nothing otherwise.
    ///
    /// The rows are the lengths around each published bound — nothing sent, the empty string,
    /// the minimum, inside, the maximum and one character past it.
    #[test]
    fn only_what_the_modelled_member_can_carry_is_reported() {
        let cases: Vec<(&str, Option<String>, bool)> = vec![
            ("no master answered", None, false),
            ("a master that sent nothing", Some(String::new()), false),
            (
                "the shortest answer the member admits",
                Some("x".repeat(MIN_ANSWER_LEN)),
                true,
            ),
            ("an answer well inside the bound", Some("x".repeat(512)), true),
            (
                "an answer at the modelled maximum",
                Some("x".repeat(MAX_ANSWER_LEN)),
                true,
            ),
            (
                "an answer one character past it",
                Some("x".repeat(MAX_ANSWER_LEN + 1)),
                false,
            ),
        ];
        for (case, sent, reported) in cases {
            let expected = reported.then(|| sent.clone().expect("a reported answer was sent"));
            let actual = reportable_answer(sent);
            assert_eq!(
                actual.is_some(),
                reported,
                "case {case:?}: expected reported == {reported}, got {:?}",
                actual.as_deref().map(str::len)
            );
            assert_eq!(
                actual, expected,
                "case {case:?}: a reported answer must be the master's own, unchanged"
            );
        }
    }
}
