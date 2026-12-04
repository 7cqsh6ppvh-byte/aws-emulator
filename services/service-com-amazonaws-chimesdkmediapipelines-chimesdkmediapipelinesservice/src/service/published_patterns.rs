// SPDX-License-Identifier: CC0-1.0

//! The expression a constraint clause of this service QUOTES for a member, where the
//! expression this service publishes is not the one the model declares.
//!
//! ## The rule
//!
//! A clause about a value outside its member's `@pattern` quotes the expression the SERVICE
//! publishes for that member's shape. For almost every shape of this model that is the
//! model's own text, anchors and all, and for a few of them it is the same text without
//! EITHER anchor — the bare grammar a value of the shape has to be made of. Which of the two
//! forms a shape is published with cannot be read off the text, because both are spelled
//! `^…$` in the model, so it is reference data about the SHAPE: kept here, keyed by the
//! expression itself ([`PUBLISHED_UNANCHORED`]), and therefore holding for every member that
//! targets it — in any operation, in whatever binding carried the value, and inside the
//! constraint set a clause nests at a collection of them.
//!
//! The DROP itself is the tree-wide reading of those anchors
//! ([`::service_common::validation::unanchored`]), so nothing about how an anchor is
//! recognised is decided here, and the CHECK is always the model's expression as written:
//! this module changes what a refusal QUOTES and never which values are refused.
//!
//! ## Where it is applied
//!
//! Through [`super::EmulatedService`]'s one `override_refusal`, which is the single path
//! every boundary constraint refusal of this service is worded on, so one rendering serves
//! every member whatever binding carried its value.

/// The expressions this service publishes WITHOUT EITHER of the anchors the model wraps them
/// in: the bare grammar a value of the shape has to be made of.
///
/// One row, the identifier shape this service's GUIDs are declared as:
///
/// * `GuidString` (`smithy_query(query="shape",shape="GuidString")`, `@length` 36..36) — the
///   shape every `@httpLabel` task and pipeline id of this service targets
///   (`DeleteMediaPipeline$MediaPipelineId`, `StopSpeakerSearchTask$SpeakerSearchTaskId`,
///   `GetSpeakerSearchTask$SpeakerSearchTaskId`,
///   `StopVoiceToneAnalysisTask$VoiceToneAnalysisTaskId`,
///   `GetVoiceToneAnalysisTask$VoiceToneAnalysisTaskId`), whose recorded refusals quote
///   `[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}`.
///
/// Every expression this table does not name is published as the model declares it, which is
/// what the recorded refusals of a configuration name, a pool name and an ARN member quote
/// (`^[0-9a-zA-Z._-]+$`, `^arn[\/\:\-\_\.a-zA-Z0-9]+$`).
const PUBLISHED_UNANCHORED: &[&str] = &[r"^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$"];

/// The expression a clause QUOTES for the modelled `declared`: the model's own text, or that
/// text less both anchors for a shape this service publishes the bare grammar of.
#[must_use]
pub fn published_pattern(declared: &str) -> String {
    if PUBLISHED_UNANCHORED.contains(&declared) {
        return ::service_common::validation::unanchored(declared);
    }
    declared.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a clause quotes the expression the service publishes for the shape — the bare
    /// grammar for the shapes published with neither anchor, and the model's text for every
    /// other — and a drop touches no anchor the expression writes inside itself.
    #[test]
    fn a_clause_quotes_the_published_expression() {
        // (case, the model's expression, what a clause quotes)
        let rows: [(&str, &str, &str); 4] = [
            (
                "a GUID identifier, published without either anchor",
                r"^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$",
                r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}",
            ),
            (
                "a name, published as the model declares it",
                r"^[0-9a-zA-Z._-]+$",
                r"^[0-9a-zA-Z._-]+$",
            ),
            (
                "an ARN, published as the model declares it",
                r"^arn[\/\:\-\_\.a-zA-Z0-9]+$",
                r"^arn[\/\:\-\_\.a-zA-Z0-9]+$",
            ),
            (
                "an expression the model anchors at neither end",
                r"\S",
                r"\S",
            ),
        ];
        for (case, declared, expected) in rows {
            let published = published_pattern(declared);
            assert_eq!(
                published, expected,
                "case {case:?}: expected {expected:?}, got {published:?}"
            );
        }
    }
}
