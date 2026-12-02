// SPDX-License-Identifier: CC0-1.0

//! How this service states a request BODY it refused for a rule its request schema
//! declares.
//!
//! # The rule
//!
//! IAM Access Analyzer validates a request's JSON body against the operation's modelled
//! input as a SCHEMA, at a layer AHEAD of the code that owns this service's modelled
//! errors, and reports what that validation found as the validator's own bracketed list of
//! findings, each naming the rule the value failed and the value that failed it, with no
//! member path and no error count — rather than in the AWS-wide `N validation error(s)
//! detected: Value '…' at '…' failed to satisfy constraint: …` sentence the layers BEHIND
//! that door state.
//!
//! What is RECORDED of that shape is the refusal of a value outside the set an ENUMERATED
//! member admits, which that layer states as `[instance value ("<submitted>") not found in
//! enum (possible values: ["<v1>","<v2>"])]`: the value quoted from the request, and the
//! whole set this service publishes ([`PUBLISHED_ENUM_VALUE_SETS`]). That is therefore the
//! one class stated here. Every other class keeps the framework's own clause, which names
//! the member a client has to correct, because no recording of this service shows that
//! layer's words for one and a sentence is not invented for it; a recording that shows
//! otherwise is what should add a class, and the sentence it would add is already written
//! beside the one above.
//!
//! The sentence and the bracketed list are the shared ones
//! ([`::service_common::validation_message`]), so this service cannot word a finding
//! differently from another service handed the same violation, and every variable part comes
//! from the request and from the model.
//!
//! The status (400) and the code (`ValidationException`, which every operation of this model
//! declares for an input it will not accept) are the framework's own: only the words are
//! this layer's, so a client branching on the code reads the same code as before.
//!
//! # What this does NOT word
//!
//! A value the request carries OUTSIDE its body — an `@httpLabel` path segment, an
//! `@httpQuery` parameter — is not a body finding: it is refused behind the door, in the
//! framework's own clause naming the member, which `crate::service`'s refusal seam keeps.
//! WHICH half a member travels in is a property of each operation's input schema (`type` is
//! a body member of `CreateAnalyzer` and a query parameter of `ListAnalyzers`), so the split
//! cannot be made from that seam, which is handed the violations alone with no operation. It
//! is made by the shared front door ([`::service_common::front_door`]), which reads each
//! violated member's HTTP binding off the operation it refused; this module is the one thing
//! that layer leaves to the service: the words.
//!
//! A refusal a HANDLER words — an analyzer name nothing is stored under, a `jobId` this
//! service never minted, a member whose constraints an operation enforces itself so the
//! refusal can carry the modelled `reason` — is not a schema finding either: the request
//! satisfied every rule the schema declares and was refused on this service's own state.
//!
//! ALL OR NOTHING. A refusal carrying one violation this layer states no finding for keeps
//! the framework's whole envelope rather than being reported half in one voice and half in
//! the other, which is why [`body_findings`] answers `None` for it.

use ::service_common::validation::SubmittedEcho;
use ::service_common::validation_message as message;
use ::smithy_server_runtime::{Refused, Violation, ViolationKind};

/// The wire error code of `com.amazonaws.accessanalyzer#ValidationException` — the shape
/// name, which is what an SDK matches a restJson1 error on, and the code the framework's own
/// refusal already names, so the chosen message travels with the code a client was already
/// branching on.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The analyzer kinds this service PUBLISHES as the admissible set of `Type`, which is a
/// WIDER set than the shipped model's enum declares (`smithy_query(query="shape",
/// shape="Type")` lists the first six of them): the two internal-access kinds of the second
/// generation are admitted by the live API and enumerated by the resource schema of the
/// CloudFormation type that declares an analyzer, and the refusal of a value outside the set
/// is where this service states the whole of it.
///
/// Listed in the order the refusal states them: the order the model declares its own six in,
/// with the two it does not declare after them.
pub const PUBLISHED_ANALYZER_TYPES: &[&str] = &[
    "ACCOUNT",
    "ORGANIZATION",
    "ACCOUNT_UNUSED_ACCESS",
    "ORGANIZATION_UNUSED_ACCESS",
    "ACCOUNT_INTERNAL_ACCESS",
    "ORGANIZATION_INTERNAL_ACCESS",
    "ACCOUNT_INTERNAL_ACCESS_V2",
    "ORGANIZATION_INTERNAL_ACCESS_V2",
];

/// The enumerated types whose admissible set this service publishes other than the shipped
/// model declares it: one row per type, the model's declared values beside the service's.
///
/// Matched as a SET, so every member targeting the type is stated alike wherever it is
/// carried. Which values a member ADMITS is never decided here: that is the enum the member
/// targets, so a value the shipped enum does not declare is still refused by the validating
/// walk, and this table only decides what the refusal SAYS the service accepts. An
/// enumerated type with no row is stated as the model declares it.
const PUBLISHED_ENUM_VALUE_SETS: &message::StatedEnumValueSets<'static> =
    &[(crate::ops::types::TYPE_VALUES, PUBLISHED_ANALYZER_TYPES)];

/// The findings this layer states for `refused`, the violations of one request's BODY, or
/// `None` when any one of them is a class it states no finding for.
///
/// The list is in the order the validating walk found them, which is the order the
/// operation's input declares its members in.
pub fn body_findings(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    if refused.is_empty() {
        return None;
    }
    let findings: Vec<String> = refused
        .iter()
        .map(|(violation, echo)| finding(violation, echo))
        .collect::<Option<Vec<_>>>()?;
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: message::bracketed_findings(&findings),
    })
}

/// The one finding this layer states about `violation`, or `None` for a class it states
/// none about.
///
/// The ENUMERATED class alone, for the reason the module docs give: it is the class a
/// recording of this service shows that layer's words for. The sentence itself comes from
/// the shared dispatch ([`message::schema_finding`]), so the words are the ones every
/// service's front door states for the same violation — and a value that walk did not
/// render (a member the model marks `@sensitive`) has no finding there either, since a
/// finding quotes the value the request carried.
fn finding(violation: &Violation, echo: &SubmittedEcho) -> Option<String> {
    let published = published(violation);
    if !matches!(published.kind, ViolationKind::EnumValue(_)) {
        return None;
    }
    message::schema_finding(&published, echo)
}

/// `violation` with its enumerated value set stated as this service publishes one
/// ([`PUBLISHED_ENUM_VALUE_SETS`]).
///
/// Only the values move: the rule the finding reports and the value it quotes keep coming
/// from the one place that writes them, and a violation of any other class comes back
/// untouched.
fn published(violation: &Violation) -> Violation {
    message::in_stated_enum_order(violation, PUBLISHED_ENUM_VALUE_SETS)
}

#[cfg(test)]
mod tests {
    //! The halves of the rule no request can drive through the wire: which classes this
    //! layer answers for at all, that the set this service publishes is the model's own plus
    //! the values it adds — so a published set cannot drift into a list unrelated to the
    //! enum it states — and that only a published set is restated. Every finding a request
    //! CAN reach is pinned over the router in `tests/all/aws_worded_messages.rs`.

    use super::*;

    /// RULE: only the enumerated class is stated in this layer's voice — a refusal carrying
    /// a violation of any other class, and one carrying none at all, keeps the framework's
    /// whole envelope rather than being reported half in each voice.
    #[test]
    fn what_this_layer_has_no_finding_for_is_left_to_the_framework() {
        let kinds = values_of(crate::ops::types::TYPE_VALUES);
        let pattern = Violation {
            kind: ViolationKind::Pattern("^[A-Za-z_][A-Za-z0-9_.-]*$".to_string()),
            ..enum_violation("analyzerName", &kinds)
        };
        let absent = Violation {
            kind: ViolationKind::MissingRequiredMember,
            ..enum_violation("analyzerName", &kinds)
        };
        let submitted = SubmittedEcho::Rendered("NOT_A_REAL_TYPE".to_string());
        // (case, the violations of one body)
        let rows: Vec<(&str, Vec<(Violation, SubmittedEcho)>)> = vec![
            ("a body that broke no rule", Vec::new()),
            (
                "a value outside a member's pattern",
                vec![(pattern, SubmittedEcho::Rendered("1nope".to_string()))],
            ),
            (
                "an enumerated value beside a violation of another class",
                vec![
                    (enum_violation("type", &kinds), submitted),
                    (absent, SubmittedEcho::Absent),
                ],
            ),
        ];

        for (case, refused) in rows {
            let worded = body_findings(&refused);
            assert!(
                worded.is_none(),
                "case {case:?}: expected no report, got {worded:?}"
            );
        }
    }

    /// One row of the published-set rule: an enumerated type, the values the model declares
    /// for it, the values this service admits beyond them, and the set it publishes.
    struct PublishedRow {
        case: &'static str,
        declared: &'static [&'static str],
        added: &'static [&'static str],
        published: &'static [&'static str],
    }

    /// RULE: a published value set holds every value the model declares for that type, plus
    /// the ones this service admits beyond the shipped enum — never fewer, and nothing
    /// unrelated.
    #[test]
    fn a_published_value_set_holds_the_values_the_model_declares() {
        let rows = [PublishedRow {
            case: "the analyzer kinds",
            declared: crate::ops::types::TYPE_VALUES,
            added: &[
                "ACCOUNT_INTERNAL_ACCESS_V2",
                "ORGANIZATION_INTERNAL_ACCESS_V2",
            ],
            published: PUBLISHED_ANALYZER_TYPES,
        }];

        for PublishedRow {
            case,
            declared,
            added,
            published,
        } in rows
        {
            for value in declared.iter().chain(added) {
                assert!(
                    published.contains(value),
                    "case {case:?}: expected the published set to hold {value:?}, got \
                     {published:?}"
                );
            }
            let expected = declared.len() + added.len();
            assert_eq!(
                published.len(),
                expected,
                "case {case:?}: expected {expected} published values, got {published:?}"
            );
        }
    }

    /// RULE: the table is reached by the value SET the violation carries, so a refusal of
    /// `Type` is restated as the published set however the schema presented it — and a
    /// violation of an enumerated type this service publishes no other set of is returned
    /// untouched.
    #[test]
    fn only_a_published_set_is_restated() {
        let orders: Vec<String> = values_of(crate::ops::types::ORDER_BY_VALUES);
        // (case, the violation handed over, the value set the finding has to state)
        let rows: Vec<(&str, Violation, Vec<String>)> = vec![
            (
                "a kind outside the set `Type` admits",
                enum_violation("type", &values_of(crate::ops::types::TYPE_VALUES)),
                values_of(PUBLISHED_ANALYZER_TYPES),
            ),
            (
                "an enumerated type this service publishes no other set of",
                enum_violation("sort.orderBy", &orders),
                orders.clone(),
            ),
        ];

        for (case, violation, expected) in rows {
            let restated = published(&violation);
            let ViolationKind::EnumValue(stated) = &restated.kind else {
                panic!("case {case:?}: expected an enum violation, got {restated:?}");
            };
            assert_eq!(
                stated, &expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// One modelled value set as the validating walk carries it.
    fn values_of(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    /// One violation of the enumerated set `permitted` at `path`, as that walk reports one.
    fn enum_violation(path: &str, permitted: &[String]) -> Violation {
        Violation {
            path: path.to_string(),
            kind: ViolationKind::EnumValue(permitted.to_vec()),
            value: None,
            sensitive: false,
        }
    }
}
