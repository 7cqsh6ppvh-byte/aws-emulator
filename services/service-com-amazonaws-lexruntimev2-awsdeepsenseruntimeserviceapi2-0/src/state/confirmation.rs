// SPDX-License-Identifier: CC0-1.0

//! What a user's words answer an intent's confirmation question with.
//!
//! `ConfirmIntent` is "asking the user if the intent is complete and ready to be
//! fulfilled. This is a yes/no question such as 'Place the order?'"
//! (`DialogAction$type`), and the answer the dialog reads out of the next turn's
//! words is what [`super::nlu`] records in `Intent$confirmationState`. The
//! vocabulary it is read with is AMAZON's rather than the bot's — the author
//! writes the question, not the words that answer it — so it lives here, beside
//! the other readings nothing in the built locale carries
//! ([`super::built_in_slot_types`], [`super::built_in_utterances`]), and not with
//! the step that asks.

use super::nlu::tokens;

/// What a user's answer to an intent's confirmation question says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConfirmationAnswer {
    /// The user is ready for the intent to be fulfilled.
    Confirmed,
    /// The user declined it.
    Denied,
}

/// The affirmations a yes-or-no question is answered with, folded to lower case.
///
/// The question an intent's confirmation asks "should have a yes or no answer"
/// (`IntentConfirmationSetting$promptSpecification`) and the answer it records is
/// one of `Confirmed`, `Denied` or `None` (`Intent$confirmationState`, whose
/// member set is `CONFIRMATION_STATE_VALUES`), so what the dialog reads out of
/// the words is which of the two the user said — these being the plain forms of
/// yes and of no themselves, since nothing in the bot authors them.
const AFFIRMATIONS: [&str; 12] = [
    "yes",
    "yeah",
    "yep",
    "yup",
    "yea",
    "sure",
    "ok",
    "okay",
    "correct",
    "right",
    "affirmative",
    "confirm",
];

/// The denials of the same question. See [`AFFIRMATIONS`].
const DENIALS: [&str; 8] = [
    "no",
    "nope",
    "nah",
    "negative",
    "incorrect",
    "wrong",
    "cancel",
    "never",
];

/// Which answer `said` gives the confirmation question, or `None` for words that
/// are neither — in which case Amazon Lex V2 has not read an answer and the
/// question is asked again.
///
/// The words are read in the order they were said, so the first of them that is
/// an answer is the answer: "no thanks" declines and "yes please" confirms.
pub(super) fn confirmation_answer(said: &str) -> Option<ConfirmationAnswer> {
    tokens(said).into_iter().find_map(|token| {
        if AFFIRMATIONS.contains(&token.folded.as_str()) {
            return Some(ConfirmationAnswer::Confirmed);
        }
        if DENIALS.contains(&token.folded.as_str()) {
            return Some(ConfirmationAnswer::Denied);
        }
        None
    })
}
