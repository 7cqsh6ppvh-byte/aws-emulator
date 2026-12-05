// SPDX-License-Identifier: CC0-1.0

//! The expression a constraint clause of this service QUOTES for a member, where the
//! expression this service publishes is not the one the model declares.
//!
//! ## The rule
//!
//! A clause about a value outside its member's `@pattern` quotes the expression the SERVICE
//! publishes for that member's shape. That text is reference data about the shape rather
//! than the modelled expression re-serialized: this model is published in three forms — the
//! model's own text, anchors and all; the same text without EITHER anchor (the bare grammar
//! a value of the shape has to be made of); and the same text without the anchor that
//! CLOSES it — and which form a shape takes cannot be read off the text, because all three
//! are spelled `^…$` in the model.
//!
//! So each form is a table here, and a table is keyed by the narrowest thing that
//! identifies the shape in a refusal:
//!
//! * by the EXPRESSION ([`PUBLISHED_UNANCHORED`]) where the model declares that text for one
//!   shape only, so the row holds for every member targeting it — in any operation, in
//!   whatever binding carried the value, and inside the constraint set a clause nests at a
//!   collection of them;
//! * by the MEMBER the value arrived at ([`PUBLISHED_UNANCHORED_AT_THE_CLOSE`]) where two
//!   shapes of this model declare the SAME text and are published differently, which no
//!   expression-keyed row can tell apart. A row then names the member and the text of the
//!   shape it targets, so a model change that re-targets that member stops matching it
//!   instead of quoting another shape's form.
//!
//! The DROPS themselves are the tree-wide reading of those anchors
//! ([`::service_common::validation::unanchored`] and
//! [`::service_common::validation::unanchored_at_the_close`]), so nothing about how an
//! anchor is recognised is decided here, and the CHECK is always the model's expression as
//! written: this module changes what a refusal QUOTES and never which values are refused.
//!
//! ## Where it is applied
//!
//! Through [`super::EmulatedService`]'s one `override_refusal`, which is the single path
//! every boundary constraint refusal of this service is worded on, so one rendering serves
//! every member whatever binding carried its value. [`quoting_published_patterns`] states
//! each violation's `@pattern` as this service publishes it BEFORE the shared envelope is
//! rendered over them, which is why that envelope is then asked to quote the expression it
//! is handed and not to re-read its anchors.

use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::smithy_server_runtime::Refusal;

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
/// Keyed by the expression: no other shape of this model declares that text, so the row is
/// about the shape however many members target it.
const PUBLISHED_UNANCHORED: &[&str] = &[r"^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$"];

/// One member whose shape this service publishes in a form the expression alone cannot
/// name: the member as a refusal spells it, and the text the model declares for the shape it
/// targets.
struct PublishedAt {
    /// The member's path, as the framework's constraint walk spells one — the lowerCamel
    /// wire name for a top-level member, whatever binding carried its value.
    member: &'static str,
    /// The model's own text for the shape that member targets, so the row matches only while
    /// the member still targets a shape declaring it.
    declared: &'static str,
}

/// The members whose SHAPE this service publishes without the anchor that CLOSES its
/// expression: the model's text, its leading `^` kept and its trailing `$` dropped.
///
/// One row:
///
/// * `CreateMediaInsightsPipelineConfiguration$MediaInsightsPipelineConfigurationName`
///   (`smithy_query(query="operation",
///   operation="CreateMediaInsightsPipelineConfiguration")` — target
///   `MediaInsightsPipelineConfigurationNameString`, `@length` 2..64), whose recorded
///   refusals quote `^[0-9a-zA-Z._-]+`.
///
/// Keyed by the MEMBER and not by the expression: `KinesisVideoStreamPoolName`, which
/// `CreateMediaPipelineKinesisVideoStreamPool$PoolName` targets, declares the very same text
/// (`smithy_query(query="shape",
/// shape="MediaInsightsPipelineConfigurationNameString,KinesisVideoStreamPoolName")`) and is
/// published as the model declares it, so the two shapes are only distinguishable by the
/// member a value arrived at. That member is the only INPUT member of this model targeting
/// the configuration-name shape — every other appearance of it is on an output shape, which
/// no constraint refusal is worded from.
const PUBLISHED_UNANCHORED_AT_THE_CLOSE: &[PublishedAt] = &[PublishedAt {
    member: "mediaInsightsPipelineConfigurationName",
    declared: r"^[0-9a-zA-Z._-]+$",
}];

/// The expression a clause QUOTES for the modelled `declared` of the member at `member`: the
/// bare grammar for a shape this service publishes without either anchor, that text less the
/// anchor that closes it for a member whose shape is published that way, and the model's own
/// text for every other.
#[must_use]
pub fn published_pattern_at(member: &str, declared: &str) -> String {
    if PUBLISHED_UNANCHORED.contains(&declared) {
        return ::service_common::validation::unanchored(declared);
    }
    if PUBLISHED_UNANCHORED_AT_THE_CLOSE
        .iter()
        .any(|row| row.member == member && row.declared == declared)
    {
        return ::service_common::validation::unanchored_at_the_close(declared);
    }
    declared.to_string()
}

/// `refusal` with every `@pattern` requirement stated as the expression this service
/// PUBLISHES for the member it is about, and everything else — which values were refused,
/// the member paths, the submitted values, every other requirement — untouched.
///
/// The requoting happens here, on the violations, because the form a shape is published with
/// is decided per MEMBER and the shared envelope's own quoting seam is handed the expression
/// alone. A refusal that is not a constraint refusal (an unauthenticated caller) is handed
/// back as it came.
#[must_use]
pub fn quoting_published_patterns(refusal: &Refusal) -> Refusal {
    let Refusal::Invalid(violations) = refusal else {
        return refusal.clone();
    };
    Refusal::Invalid(violations.iter().map(as_published).collect())
}

/// One violation with its `@pattern` requirement quoted as this service publishes it.
fn as_published(violation: &Violation) -> Violation {
    let ViolationKind::Pattern(declared) = &violation.kind else {
        return violation.clone();
    };
    Violation {
        path: violation.path.clone(),
        kind: ViolationKind::Pattern(published_pattern_at(&violation.path, declared)),
        value: violation.value.clone(),
        sensitive: violation.sensitive,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a clause quotes the expression the service publishes for the member's shape —
    /// the bare grammar for the shapes published with neither anchor, that text less its
    /// closing anchor for a member published that way, and the model's text for every
    /// other — and a drop touches no anchor the expression writes inside itself.
    #[test]
    fn a_clause_quotes_the_published_expression() {
        // (case, the member a value arrived at, the model's expression, what a clause quotes)
        let rows: [(&str, &str, &str, &str); 6] = [
            (
                "a GUID identifier, published without either anchor",
                "mediaPipelineId",
                r"^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$",
                r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}",
            ),
            (
                "the same shape at another member of it",
                "speakerSearchTaskId",
                r"^[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}$",
                r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}",
            ),
            (
                "a configuration name, published without its closing anchor",
                "mediaInsightsPipelineConfigurationName",
                r"^[0-9a-zA-Z._-]+$",
                r"^[0-9a-zA-Z._-]+",
            ),
            (
                "a pool name, the same text at a member published as declared",
                "poolName",
                r"^[0-9a-zA-Z._-]+$",
                r"^[0-9a-zA-Z._-]+$",
            ),
            (
                "an ARN, published as the model declares it",
                "resourceAccessRoleArn",
                r"^arn[\/\:\-\_\.a-zA-Z0-9]+$",
                r"^arn[\/\:\-\_\.a-zA-Z0-9]+$",
            ),
            (
                "an expression the model anchors at neither end",
                "identifier",
                r"\S",
                r"\S",
            ),
        ];
        for (case, member, declared, expected) in rows {
            let published = published_pattern_at(member, declared);
            assert_eq!(
                published, expected,
                "case {case:?}: expected {expected:?}, got {published:?}"
            );
        }
    }

    /// RULE: the requoting reaches every violation of a refusal and changes nothing else —
    /// the member path, the submitted value and a requirement of another class are handed
    /// back as they came.
    #[test]
    fn every_pattern_violation_of_a_refusal_is_requoted() {
        let refusal = Refusal::Invalid(vec![
            Violation {
                path: "mediaInsightsPipelineConfigurationName".to_string(),
                kind: ViolationKind::Pattern(r"^[0-9a-zA-Z._-]+$".to_string()),
                value: Some("bad@name".to_string()),
                sensitive: false,
            },
            Violation {
                path: "poolName".to_string(),
                kind: ViolationKind::Pattern(r"^[0-9a-zA-Z._-]+$".to_string()),
                value: Some("pool name".to_string()),
                sensitive: false,
            },
            Violation {
                path: "mediaInsightsPipelineConfigurationName".to_string(),
                kind: ViolationKind::MinLength(2),
                value: Some("a".to_string()),
                sensitive: false,
            },
        ]);
        let Refusal::Invalid(stated) = quoting_published_patterns(&refusal) else {
            panic!("case \"a constraint refusal\": expected the violations back");
        };
        let quoted: Vec<String> = stated
            .iter()
            .map(|violation| match &violation.kind {
                ViolationKind::Pattern(pattern) => pattern.clone(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            quoted[0], r"^[0-9a-zA-Z._-]+",
            "case \"a configuration name\": expected the published expression, got {:?}",
            quoted[0]
        );
        assert_eq!(
            quoted[1], r"^[0-9a-zA-Z._-]+$",
            "case \"a pool name\": expected the model's own text, got {:?}",
            quoted[1]
        );
        for (position, violation) in stated.iter().enumerate() {
            let expected = match position {
                1 => "poolName",
                _ => "mediaInsightsPipelineConfigurationName",
            };
            assert_eq!(
                violation.path, expected,
                "case \"violation {position}\": expected the member path untouched, got {:?}",
                violation.path
            );
        }
        assert!(
            matches!(stated[2].kind, ViolationKind::MinLength(2)),
            "case \"another constraint class\": expected the requirement untouched, got {:?}",
            stated[2].kind
        );

        let unauthenticated = quoting_published_patterns(&Refusal::Unauthenticated);
        assert!(
            matches!(unauthenticated, Refusal::Unauthenticated),
            "case \"an authentication refusal\": expected it handed back as it came, got \
             {unauthenticated:?}"
        );
    }
}
