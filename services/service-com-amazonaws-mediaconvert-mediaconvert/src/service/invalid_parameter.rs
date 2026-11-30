// SPDX-License-Identifier: CC0-1.0

//! How this service words a request parameter the MODEL's own constraints refused.
//!
//! The framework validates a request against the operation's schema before the handler
//! runs and hands this service the violations it found (`Service::override_refusal`). Its
//! own clause for one — `Value '21' at 'maxResults' failed to satisfy constraint: Member
//! must have value less than or equal to 20` — is the generic constraint sentence of
//! another AWS error dialect, which MediaConvert never answers: it has a sentence of its
//! own for each class of parameter it refuses, naming the member in its wire spelling and
//! what the member accepts —
//!
//! * a value outside the range the parameter accepts
//!   ([`crate::state::invalid_parameter_range_message`]);
//! * a value none of those the enum the model types the member as declares, which also
//!   names that shape ([`crate::state::invalid_enum_value_message`]);
//! * a jobs query filter value longer than a filter value may be
//!   ([`crate::state::filter_value_too_long_message`]).
//!
//! So a parameter refused by the framework and the same parameter refused by a handler
//! (`DescribeEndpoints$MaxResults`, whose window its documentation states rather than the
//! model) are worded by the one function, out of the one range the state module states.
//! Nothing else about the refusal is touched: the status and the modelled error code stay
//! with `crate::service`, and a violation this service has no wording of its own for keeps
//! the framework's clause.

use smithy_server_runtime::{Violation, ViolationKind};

/// The sentence this service answers one violation with.
///
/// MediaConvert's own for each class of refused request parameter it words itself — a value
/// outside the range a parameter accepts, a value none of an enum member's declared values,
/// and a filter value longer than a filter value may be — and the framework's clause for
/// every other kind of violation, which this service states no wording of its own for.
pub fn message(violation: &Violation) -> String {
    out_of_range_message(violation)
        .or_else(|| invalid_enum_message(violation))
        .or_else(|| filter_value_length_message(violation))
        .unwrap_or_else(|| violation.message())
}

/// MediaConvert's sentence for a value that is none of those the enum the model types the
/// member as declares, or `None` when this violation is not one of those, or when the
/// value set it carries identifies no one shape of this model
/// ([`crate::state::enum_shape_of`]).
///
/// The shape NAME is what the sentence adds to the violation, and the violation's own
/// value set is what identifies it, so the values the sentence lists are the member's own.
fn invalid_enum_message(violation: &Violation) -> Option<String> {
    let ViolationKind::EnumValue(values) = &violation.kind else {
        return None;
    };
    let shape = crate::state::enum_shape_of(values)?;
    Some(crate::state::invalid_enum_value_message(
        &crate::state::request_member_path(&violation.path),
        shape,
        values,
    ))
}

/// MediaConvert's sentence for a jobs query filter value longer than a filter value may
/// be, or `None` when the violation is not one of those.
///
/// The length the sentence states is the number of characters the refused value carries, as
/// the validating walk reported it, and the maximum is the one the model declares for the
/// member ([`crate::state::MAX_FILTER_VALUE_LENGTH`]) — which is the bound the walk checked
/// it against, so the two cannot disagree.
fn filter_value_length_message(violation: &Violation) -> Option<String> {
    if !matches!(violation.kind, ViolationKind::MaxLength(_))
        || !crate::state::names_a_filter_value(&violation.path)
    {
        return None;
    }
    let length = violation.value.as_deref()?.chars().count();
    Some(crate::state::filter_value_too_long_message(
        length,
        crate::state::MAX_FILTER_VALUE_LENGTH,
    ))
}

/// MediaConvert's sentence for a value outside the range the parameter accepts, or `None`
/// when this violation is not one of those: another kind of violation, a member whose range
/// this service does not state ([`crate::state::request_parameter_range`]), or a value the
/// validating walk withheld because the member is `@sensitive`, which leaves no value to
/// name.
///
/// The bounds come from the state module rather than from the violation because the
/// sentence states the WHOLE range the parameter accepts, while a violation carries only
/// the one bound the value fell outside — and from the operation being served
/// ([`::service_common::restated_refusal::served_operation`], which the envelope wrapper
/// puts in scope) as well as the member, because two operations of this API bind the same
/// member name and state different values for it.
fn out_of_range_message(violation: &Violation) -> Option<String> {
    if !matches!(
        violation.kind,
        ViolationKind::MinValue(_) | ViolationKind::MaxValue(_)
    ) {
        return None;
    }
    let operation = ::service_common::restated_refusal::served_operation();
    let (min, max) =
        crate::state::request_parameter_range(operation.as_deref(), &violation.path)?;
    let value = violation.value.as_deref()?;
    Some(crate::state::invalid_parameter_range_message(
        &crate::state::request_member_path(&violation.path),
        value,
        min,
        max,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value outside the range a bounded parameter accepts is worded as MediaConvert
    /// words it, whichever bound it fell outside and whatever the value is.
    #[test]
    fn an_out_of_range_parameter_is_worded_by_this_service() {
        let (min, max) = crate::state::MAX_RESULTS_RANGE;
        for (value, kind) in [
            ("21", ViolationKind::MaxValue(max.to_string())),
            ("1000", ViolationKind::MaxValue(max.to_string())),
            ("0", ViolationKind::MinValue(min.to_string())),
            ("-3", ViolationKind::MinValue(min.to_string())),
        ] {
            let violation = Violation {
                path: crate::state::MAX_RESULTS_MEMBER.to_string(),
                kind,
                value: Some(value.to_string()),
                sensitive: false,
            };
            let expected = format!(
                "You specified an invalid value for {}: '{value}'. Valid values are from \
                 {min} to {max}.",
                crate::state::MAX_RESULTS_MEMBER
            );
            assert_eq!(
                message(&violation),
                expected,
                "case {value:?}: expected {expected:?}, got {:?}",
                message(&violation)
            );
        }
    }

    /// A value none of an enum member's declared values is worded by this service, naming
    /// the shape the value set identifies — and a value set that identifies no one shape
    /// of this model keeps the framework's clause.
    #[test]
    fn a_refused_enum_value_names_the_shape_its_value_set_identifies() {
        let values: Vec<String> = ["SUBMITTED", "PROGRESSING", "COMPLETE", "CANCELED", "ERROR"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let violation = Violation {
            path: "status".to_string(),
            kind: ViolationKind::EnumValue(values.clone()),
            value: Some("FINISHED".to_string()),
            sensitive: false,
        };
        let worded = message(&violation);
        assert!(
            worded.starts_with(
                "You specified an invalid type for 'status'. Replace the value with a \
                 JobStatus (Valid values: 'SUBMITTED', 'PROGRESSING', 'COMPLETE', \
                 'CANCELED', 'ERROR'), or remove 'status' (if optional), then resubmit \
                 your request."
            ),
            "case JobStatus: got {worded:?}"
        );

        // A value set no entry of the catalogue holds names no shape, so there is no
        // sentence to word: the framework's clause stands.
        let unknown = Violation {
            path: "codec".to_string(),
            kind: ViolationKind::EnumValue(vec!["AAC".to_string(), "MP3".to_string()]),
            value: Some("OPUS".to_string()),
            sensitive: false,
        };
        assert_eq!(
            message(&unknown),
            unknown.message(),
            "case a value set the catalogue does not hold: got {:?}",
            message(&unknown)
        );
    }

    /// A filter value longer than a filter value may be states its own length; a length
    /// violation on another member keeps the framework's clause.
    #[test]
    fn a_filter_value_past_its_bound_states_its_length() {
        let value = "x".repeat(crate::state::MAX_FILTER_VALUE_LENGTH + 1);
        let violation = Violation {
            path: "filterList.1.member.values.1.member".to_string(),
            kind: ViolationKind::MaxLength(
                crate::state::MAX_FILTER_VALUE_LENGTH as i64,
            ),
            value: Some(value.clone()),
            sensitive: false,
        };
        assert_eq!(
            message(&violation),
            crate::state::filter_value_too_long_message(
                value.chars().count(),
                crate::state::MAX_FILTER_VALUE_LENGTH
            ),
            "case a filter value past its bound: got {:?}",
            message(&violation)
        );
    }

    /// The operation decides which range the sentence states: the jobs query states its
    /// own page-size range, every other reader of the member the range the member takes.
    #[test]
    fn the_operation_being_served_decides_the_range_the_sentence_states() {
        for (operation, expected) in [
            (
                crate::state::START_JOBS_QUERY,
                crate::state::JOBS_QUERY_MAX_RESULTS_RANGE,
            ),
            ("SearchJobs", crate::state::MAX_RESULTS_RANGE),
            ("ListJobs", crate::state::MAX_RESULTS_RANGE),
            ("DescribeEndpoints", crate::state::MAX_RESULTS_RANGE),
        ] {
            let states = crate::state::request_parameter_range(
                Some(operation),
                crate::state::MAX_RESULTS_MEMBER,
            );
            assert_eq!(
                states,
                Some(expected),
                "case {operation:?}: expected {expected:?}, got {states:?}"
            );
        }

        // Outside a served request there is no operation to read, which answers the range
        // the member takes on every operation but the jobs query.
        let unknown = crate::state::request_parameter_range(None, crate::state::MAX_RESULTS_MEMBER);
        assert_eq!(
            unknown,
            Some(crate::state::MAX_RESULTS_RANGE),
            "case no operation in scope: expected the member's own range, got {unknown:?}"
        );

        // And that is the range the sentence a refusal carries states — the end-to-end
        // pairing of each operation with its own sentence is
        // `tests/all/request_parameter_refusals.rs`, which drives the real wire path.
        let violation = Violation {
            path: crate::state::MAX_RESULTS_MEMBER.to_string(),
            kind: ViolationKind::MaxValue("20".to_string()),
            value: Some("21".to_string()),
            sensitive: false,
        };
        let (min, max) = crate::state::MAX_RESULTS_RANGE;
        assert_eq!(
            message(&violation),
            crate::state::invalid_parameter_range_message(
                crate::state::MAX_RESULTS_MEMBER,
                "21",
                min,
                max
            ),
            "case no operation in scope: got {:?}",
            message(&violation)
        );
    }

    /// A member nested in a list is named by its zero-based index in brackets, as a caller
    /// reads their own array back, rather than by the walk's position-and-step path.
    #[test]
    fn a_member_nested_in_a_list_is_named_by_its_index() {
        for (path, named) in [
            ("filterList.1.member.key", "filterList.[0].key"),
            ("filterList.3.member.key", "filterList.[2].key"),
            (
                "filterList.2.member.values.4.member",
                "filterList.[1].values.[3]",
            ),
            ("status", "status"),
            ("maxResults", "maxResults"),
        ] {
            assert_eq!(
                crate::state::request_member_path(path),
                named,
                "case {path:?}: expected {named:?}, got {:?}",
                crate::state::request_member_path(path)
            );
        }
    }

    /// A violation this service states no wording of its own for keeps the framework's
    /// clause: another kind of constraint, a member whose range this service does not
    /// state, and a value the walk withheld.
    #[test]
    fn every_other_violation_keeps_the_frameworks_clause() {
        let rows = [
            (
                "a range on a member this service does not bound",
                Violation {
                    path: "settings.timecodeConfig.start".to_string(),
                    kind: ViolationKind::MaxValue("20".to_string()),
                    value: Some("21".to_string()),
                    sensitive: false,
                },
            ),
            (
                "a length on the bounded member's name",
                Violation {
                    path: crate::state::MAX_RESULTS_MEMBER.to_string(),
                    kind: ViolationKind::MaxLength(20),
                    value: Some("21".to_string()),
                    sensitive: false,
                },
            ),
            (
                "an absent required member",
                Violation {
                    path: "role".to_string(),
                    kind: ViolationKind::MissingRequiredMember,
                    value: None,
                    sensitive: false,
                },
            ),
            (
                "a withheld value",
                Violation {
                    path: crate::state::MAX_RESULTS_MEMBER.to_string(),
                    kind: ViolationKind::MaxValue("20".to_string()),
                    value: None,
                    sensitive: true,
                },
            ),
        ];
        for (case, violation) in rows {
            assert_eq!(
                message(&violation),
                violation.message(),
                "case {case:?}: expected the framework's clause {:?}, got {:?}",
                violation.message(),
                message(&violation)
            );
        }
    }
}
