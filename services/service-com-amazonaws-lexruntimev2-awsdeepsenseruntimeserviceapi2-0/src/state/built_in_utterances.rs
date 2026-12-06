// SPDX-License-Identifier: CC0-1.0

//! The utterances Amazon Lex supplies for its own BUILT-IN intents.
//!
//! An intent of a bot may be built on a built-in intent instead of being
//! authored from scratch — `parentIntentSignature` is "a unique identifier for
//! the built-in intent to base this intent on" (the control plane's own model) —
//! and such an intent answers to the utterances AMAZON supplies for it, whatever
//! the bot adds of its own. Those utterances belong to Amazon Lex rather than to
//! the bot, so they are in none of the records the control plane holds and are
//! listed here instead, per signature, as the Amazon Lex V2 documentation of its
//! built-in intents publishes them.
//!
//! Only the signatures that documentation publishes utterances for are here: an
//! intent Amazon Lex matches some other way answers to none. `AMAZON.FallbackIntent`
//! is the intent it "invokes when it can't determine another intent to invoke",
//! so it is never matched against words at all but inserted by the locale's own
//! confidence threshold ([`super::nlu`]), and the search intents answer from a
//! knowledge base rather than from utterances.

/// The utterances Amazon Lex supplies for the built-in intent `signature`, or
/// none at all for a signature it supplies none for — which is every signature
/// this table does not name, including an intent authored from scratch, whose
/// `parentIntentSignature` is absent.
pub fn built_in_utterances(signature: Option<&str>) -> &'static [&'static str] {
    let Some(signature) = signature else {
        return &[];
    };
    BUILT_IN_UTTERANCES
        .iter()
        .find(|(named, _)| *named == signature)
        .map_or(&[], |(_, utterances)| *utterances)
}

/// One entry per built-in intent whose utterances Amazon Lex publishes: the
/// `parentIntentSignature` an intent is built on it by, and the utterances that
/// intent answers to.
const BUILT_IN_UTTERANCES: &[(&str, &[&str])] = &[
    ("AMAZON.CancelIntent", &["cancel", "never mind", "forget it"]),
    ("AMAZON.HelpIntent", &["help", "help me", "can you help me"]),
    ("AMAZON.NextIntent", &["next", "next one", "skip"]),
    ("AMAZON.NoIntent", &["no", "no thanks", "nope"]),
    ("AMAZON.PauseIntent", &["pause", "pause that"]),
    ("AMAZON.PreviousIntent", &["previous", "go back", "back up"]),
    (
        "AMAZON.RepeatIntent",
        &["repeat", "repeat that", "say that again"],
    ),
    ("AMAZON.ResumeIntent", &["resume", "continue", "keep going"]),
    (
        "AMAZON.StartOverIntent",
        &["start over", "restart", "start again"],
    ),
    ("AMAZON.StopIntent", &["stop", "off", "shut up"]),
    ("AMAZON.YesIntent", &["yes", "yeah", "sure", "ok"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: an intent built on a built-in intent answers to the utterances
    /// Amazon supplies for THAT intent, and one built on anything else — or on
    /// nothing — answers to none.
    #[test]
    fn a_built_in_intent_answers_to_the_utterances_amazon_supplies_for_it() {
        // (case, the signature, one utterance it must answer to or none at all)
        let rows: [(&str, Option<&str>, Option<&str>); 6] = [
            ("the pause intent", Some("AMAZON.PauseIntent"), Some("pause")),
            (
                "the resume intent",
                Some("AMAZON.ResumeIntent"),
                Some("resume"),
            ),
            (
                // Not cited by any one case: the table is the whole published set,
                // not the entries one dialog happens to need.
                "the start-over intent",
                Some("AMAZON.StartOverIntent"),
                Some("start over"),
            ),
            (
                // The intent Amazon Lex invokes when it can't determine another,
                // which is inserted rather than matched.
                "the fallback intent",
                Some("AMAZON.FallbackIntent"),
                None,
            ),
            (
                "a signature Amazon Lex publishes no utterances for",
                Some("AMAZON.KendraSearchIntent"),
                None,
            ),
            ("an intent authored from scratch", None, None),
        ];

        for (case, signature, expected) in rows {
            let utterances = built_in_utterances(signature);
            match expected {
                Some(utterance) => assert!(
                    utterances.contains(&utterance),
                    "case {case:?}: expected the supplied utterances to include \
                     {utterance:?}, got {utterances:?}"
                ),
                None => assert!(
                    utterances.is_empty(),
                    "case {case:?}: expected no supplied utterance, got {utterances:?}"
                ),
            }
        }
    }
}
