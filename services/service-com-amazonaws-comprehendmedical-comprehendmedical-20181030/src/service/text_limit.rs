// SPDX-License-Identifier: CC0-1.0

//! The most clinical text each synchronous operation of this service analyses, and the
//! refusal of text past it.
//!
//! # The rule
//!
//! A synchronous text operation of Amazon Comprehend Medical accepts text up to the limit
//! that operation publishes, and refuses longer text with the modelled
//! `TextSizeLimitExceededException` ("The size of the text you submitted exceeds the size
//! limit"). The limit is PER OPERATION, and it is not always the maximum the model's
//! `@length` trait carries: the modelled bound is the widest value the member can hold,
//! while the published limit is what the service analyses, and for ontology linking
//! against SNOMED CT the recorded wire refuses text the modelled bound would admit.
//!
//! So the limit lives here, in one table keyed by the operation, and is consulted by both
//! sides of the refusal:
//!
//! * the handler of each implemented synchronous operation, through [`refuse_over_limit`],
//!   for text the request boundary admitted because the modelled bound is wider;
//! * [`crate::service::validation`], which states the clause of a boundary refusal with
//!   the limit the SERVED operation enforces rather than the modelled maximum, so one
//!   operation reports one limit however far past it the submitted text was.
//!
//! The words themselves are not written here: a refusal of text past the limit is stated
//! by [`crate::service::validation`], the one formatter this service words every refused
//! value with.

use crate::ops::types::TextSizeLimitExceededException;
use crate::scaffolded::Scaffolded;

/// The most characters `operation` analyses, or `None` for an operation that takes no
/// clinical text at all.
///
/// Counted in CHARACTERS of the submitted text, one per Unicode code point
/// ([`limit_characters`]), which is the unit the published limit is a number of.
///
/// Where the limit equals the modelled `@length` maximum of the operation's `Text` member
/// (`smithy_query(query="operation",operation="DetectPHI,InferRxNorm")` shows
/// `BoundedLengthString` at 20000 and `OntologyLinkingBoundedLengthString` at 10000) the
/// request boundary is what refuses, and this table is what the refusal is WORDED from.
/// `InferSNOMEDCT` is the one operation whose published limit is narrower than its
/// modelled bound: the recorded wire analyses 5000 characters and refuses 5001, naming
/// 5000 as the limit.
pub fn text_limit(operation: &str) -> Option<i32> {
    match operation {
        "DetectEntities" | "DetectEntitiesV2" | "DetectPHI" => Some(20_000),
        "InferICD10CM" | "InferRxNorm" => Some(10_000),
        "InferSNOMEDCT" => Some(5_000),
        _ => None,
    }
}

/// An operation's modelled error enum, seen as the one that carries the text-size shape.
///
/// Implemented for every synchronous text operation this emulator serves, which is what
/// lets [`refuse_over_limit`] state the refusal once for all of them instead of once per
/// handler.
pub trait CarriesTextSizeLimitExceeded {
    /// This enum's `TextSizeLimitExceededException` variant, holding `error`.
    fn text_size_limit_exceeded(error: TextSizeLimitExceededException) -> Self;
}

impl CarriesTextSizeLimitExceeded for crate::ops::detect_phi::DetectPHIErrorModeled {
    fn text_size_limit_exceeded(error: TextSizeLimitExceededException) -> Self {
        Self::TextSizeLimitExceededException(error)
    }
}

impl CarriesTextSizeLimitExceeded for crate::ops::infer_icd10_cm::InferICD10CMErrorModeled {
    fn text_size_limit_exceeded(error: TextSizeLimitExceededException) -> Self {
        Self::TextSizeLimitExceededException(error)
    }
}

impl CarriesTextSizeLimitExceeded for crate::ops::infer_rx_norm::InferRxNormErrorModeled {
    fn text_size_limit_exceeded(error: TextSizeLimitExceededException) -> Self {
        Self::TextSizeLimitExceededException(error)
    }
}

impl CarriesTextSizeLimitExceeded for crate::ops::infer_snomedct::InferSNOMEDCTErrorModeled {
    fn text_size_limit_exceeded(error: TextSizeLimitExceededException) -> Self {
        Self::TextSizeLimitExceededException(error)
    }
}

/// How many CHARACTERS of submitted text an operation's limit is a number of: the Unicode
/// code points of that text, one per character.
///
/// The limit is on the text a request submits — "A UTF-8 text string containing the clinical
/// content being examined for PHI entities" (`DetectPHIRequest$Text`) — and a character of
/// such a string is one code point however many bytes encode it and however many UTF-16 code
/// units an SDK runtime indexes it as. So text of as many code points as the limit allows is
/// analysed whatever is in it, and the character PAST the limit is what the refusal is about:
/// an astral symbol counts once here, not twice.
///
/// Deliberately not the count a reported character OFFSET advances by
/// ([`crate::ops::infer_icd10_cm::text_characters`], which counts UTF-16 code units because
/// slicing the UTF-16 encoding of the text between a reported `BeginOffset` and `EndOffset` is
/// what reproduces that span): which text is ACCEPTED and where a span inside it is REPORTED
/// are two separate behaviours of this service, and only the second is about indexing the
/// text.
fn limit_characters(text: &str) -> i64 {
    i64::try_from(text.chars().count()).unwrap_or(i64::MAX)
}

/// The refusal `operation` answers `text` with when it is longer than that operation
/// analyses, or `None` when it is within the limit.
///
/// Asked by the handler before it does any work: the answer is a property of the
/// submitted text alone, so nothing is read or written before the refusal.
pub fn refuse_over_limit<E: CarriesTextSizeLimitExceeded>(
    operation: &str,
    text: &str,
) -> Option<Scaffolded<E>> {
    let limit = text_limit(operation)?;
    if limit_characters(text) <= i64::from(limit) {
        return None;
    }
    Some(Scaffolded::Modeled(E::text_size_limit_exceeded(
        TextSizeLimitExceededException {
            message: Some(crate::service::validation::text_over_limit(limit)),
        },
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: every synchronous text operation of this model publishes a limit, and an
    /// operation that takes no text has none.
    #[test]
    fn every_text_operation_publishes_its_own_limit() {
        // (case, operation, the limit expected)
        let rows: &[(&str, &str, Option<i32>)] = &[
            ("entity detection", "DetectEntitiesV2", Some(20_000)),
            ("the deprecated entity detection", "DetectEntities", Some(20_000)),
            ("identifier detection", "DetectPHI", Some(20_000)),
            ("ontology linking against ICD-10-CM", "InferICD10CM", Some(10_000)),
            ("ontology linking against RxNorm", "InferRxNorm", Some(10_000)),
            ("ontology linking against SNOMED CT", "InferSNOMEDCT", Some(5_000)),
            ("an asynchronous job submission", "StartPHIDetectionJob", None),
            ("an operation no model declares", "NotAnOperation", None),
        ];
        for (case, operation, expected) in rows {
            let actual = text_limit(operation);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: text at the limit is accepted and text one character past it is refused,
    /// whichever operation's limit it is and however the characters are encoded — the
    /// characters counted are Unicode code points, so an astral symbol counts as one and so
    /// does a character several bytes encode.
    #[test]
    fn text_is_refused_only_past_the_limit_of_the_operation_asked() {
        // (case, operation, the text, whether it must be refused)
        let rows: &[(&str, &str, String, bool)] = &[
            ("SNOMED CT at its limit", "InferSNOMEDCT", "a".repeat(5_000), false),
            ("SNOMED CT one past it", "InferSNOMEDCT", "a".repeat(5_001), true),
            (
                "SNOMED CT at the modelled maximum, far past its own limit",
                "InferSNOMEDCT",
                "a".repeat(10_000),
                true,
            ),
            (
                "RxNorm at the length SNOMED CT refuses",
                "InferRxNorm",
                "a".repeat(5_001),
                false,
            ),
            ("RxNorm at its limit", "InferRxNorm", "a".repeat(10_000), false),
            ("RxNorm one past it", "InferRxNorm", "a".repeat(10_001), true),
            (
                "SNOMED CT at its limit in astral characters, twice that in UTF-16 code units \
                 and four times it in bytes",
                "InferSNOMEDCT",
                "\u{1f321}".repeat(5_000),
                false,
            ),
            (
                "SNOMED CT one astral character past it",
                "InferSNOMEDCT",
                "\u{1f321}".repeat(5_001),
                true,
            ),
            (
                "identifier detection at its limit in three-byte characters",
                "DetectPHI",
                "\u{4e2d}".repeat(20_000),
                false,
            ),
            (
                "identifier detection one three-byte character past it",
                "DetectPHI",
                "\u{4e2d}".repeat(20_001),
                true,
            ),
            (
                "identifier detection at its limit in two-byte characters",
                "DetectPHI",
                "\u{e9}".repeat(20_000),
                false,
            ),
            ("the shortest text there is", "InferSNOMEDCT", "a".to_string(), false),
        ];
        for (case, operation, text, refused) in rows {
            let answered: Option<Scaffolded<crate::ops::infer_snomedct::InferSNOMEDCTErrorModeled>> =
                refuse_over_limit(operation, text);
            assert_eq!(
                answered.is_some(),
                *refused,
                "case {case:?}: expected refused={refused}, got {answered:?}"
            );
        }
    }

    /// RULE: the refusal names the limit of the operation that was asked, in the envelope
    /// this service states every refused value in.
    #[test]
    fn the_refusal_states_the_limit_of_the_operation_asked() {
        for (operation, limit) in [("InferSNOMEDCT", 5_000), ("InferRxNorm", 10_000)] {
            let text = "a".repeat(limit + 1);
            let answered: Option<Scaffolded<crate::ops::infer_rx_norm::InferRxNormErrorModeled>> =
                refuse_over_limit(operation, &text);
            let stated = format!("{answered:?}");
            let expected = format!(
                "1 validation error detected: Value at 'text' failed to satisfy constraint: \
                 Member must have length less than or equal to {limit}"
            );
            assert!(
                stated.contains(&expected),
                "case {operation:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}
