// SPDX-License-Identifier: CC0-1.0

//! How this service states a refusal of a value its request carries in its BODY.
//!
//! # The rule
//!
//! A value outside a constraint the model declares is refused 400 `ValidationException`, and
//! this service validates a request in two places, each stating its own findings:
//!
//! * the values the request carries OUTSIDE the body — a path label, a query-string
//!   parameter — are checked as request PARAMETERS, and that refusal is counted and named
//!   ([`super::validation`]);
//! * the values it carries in its BODY are checked against the body's own schema, and that
//!   refusal is the schema validator's findings, in the bracketed list it renders them in,
//!   which is what this module states.
//!
//! Which half a violation belongs to is read off each operation's own input schema by this
//! service's front door ([`super`]), and every sentence of this half — and which class takes
//! which sentence — is the workspace's one home for them
//! (`service_common::validation_message::schema_finding`), so nothing here words a finding
//! itself.
//!
//! Nothing is re-validated and no envelope is rebuilt: the violations come from the
//! framework's own deserializer and constraint walk through the shared collecting walk the
//! door runs, and the status and the wire envelope come from the framework's refusal channel.
//! A refusal this layer has no wording for is left WHOLE to that channel rather than reported
//! half in this service's voice.

use ::service_common::validation::SubmittedEcho;
use ::service_common::validation_message::{bracketed_findings, schema_finding};
use ::smithy_server_runtime::{Refused, Violation};

/// The error code every constraint refusal of this service carries, which every operation of
/// it declares (`smithy_query(query="operation", operation="…")`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// How this service's front door words a refused BODY: the JSON-schema layer's findings, as
/// the bracketed list that layer renders them in.
///
/// The [`BodyWording`](::service_common::front_door::BodyWording) of this service's front
/// door. Every sentence, and which class takes which sentence, is
/// `service_common::validation_message::schema_finding`; the echo each finding quotes is the
/// value the caller submitted, restored by the collecting walk the door ran. `None` for a
/// refusal carrying a class that layer states no finding about, which leaves the whole request
/// to the layers behind the door — so a caller never reads one layer's words around another's.
pub fn body_findings(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    if refused.is_empty() {
        return None;
    }
    let mut findings: Vec<String> = Vec::with_capacity(refused.len());
    for (violation, echo) in refused {
        findings.push(schema_finding(violation, echo)?);
    }
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: bracketed_findings(&findings),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::aws_smithy_schema_server::constraints::ViolationKind;

    /// One violation of `kind` at `path`, holding `value`, with the echo the collecting walk
    /// would pair it with.
    fn refused(
        path: &str,
        kind: ViolationKind,
        value: Option<&str>,
    ) -> Vec<(Violation, SubmittedEcho)> {
        vec![(
            Violation {
                path: path.to_string(),
                kind,
                value: value.map(str::to_string),
                sensitive: false,
            },
            match value {
                Some(value) => SubmittedEcho::Rendered(value.to_string()),
                None => SubmittedEcho::Absent,
            },
        )]
    }

    /// A value the body carried outside its `@pattern` takes the schema layer's own sentence,
    /// inside its bracketed list — the same class the parameter layer words another way.
    #[test]
    fn a_body_pattern_violation_is_stated_by_the_schema_layer() {
        let stated = body_findings(&refused(
            "hostProperties.hostName",
            ViolationKind::Pattern("^[a-zA-Z0-9_\\.\\-]{0,255}$".to_string()),
            Some("render node 01"),
        ))
        .expect("the body layer states this refusal");
        assert_eq!(
            stated.message,
            "[ECMA 262 regex \"^[a-zA-Z0-9_\\.\\-]{0,255}$\" does not match input string \
             \"render node 01\"]",
            "expected the schema layer's pattern finding, got {stated:?}"
        );
    }

    /// A list past its `@length` maximum states the two counts, read from the summary the
    /// validating walk stores for a collection it length-checked.
    #[test]
    fn a_list_past_its_maximum_states_the_two_counts() {
        let stated = body_findings(&refused(
            "identifiers",
            ViolationKind::MaxLength(10),
            Some("11 items"),
        ))
        .expect("the body layer states this refusal");
        assert_eq!(
            stated.message,
            "[array is too long: must have at most 10 elements but instance has 11 elements]",
            "expected the schema layer's array finding, got {stated:?}"
        );
    }

    /// A class the schema layer states no finding about leaves the whole refusal to the
    /// framework's channel.
    #[test]
    fn an_unworded_class_is_declined() {
        assert!(
            body_findings(&refused(
                "displayName",
                ViolationKind::MissingRequiredMember,
                None
            ))
            .is_none(),
            "expected the body layer to decline an absent member"
        );
        assert!(
            body_findings(&Vec::new()).is_none(),
            "expected a refusal with no violation of this half to be declined"
        );
    }
}
