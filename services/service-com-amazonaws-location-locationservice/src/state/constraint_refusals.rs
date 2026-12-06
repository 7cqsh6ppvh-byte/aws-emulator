// SPDX-License-Identifier: CC0-1.0

//! How this service words a request the framework refused before any handler ran.
//!
//! A modelled constraint is checked at the request boundary, so a value outside
//! one never reaches a handler and the refusal is worded here instead. Amazon
//! Location states such a refusal as one sentence about the member that failed —
//! the member as the model spells it, in single quotes, then what it had to
//! satisfy — the same shape as the sentence
//! [`super::documented_value_set_refusal`] words for a member this service checks
//! itself. The generic constraint-validator clause ("1 validation error detected:
//! Value '…' at '…' failed to satisfy constraint: …") is not this service's
//! wording, and it echoes the rejected value, which this service does not.
//!
//! Every BOUND a member can break is worded that way: the expression a value has
//! to match, the length a string or a collection has to be inside, and the range a
//! number has to be inside — each stated as what the member must satisfy, with the
//! limit read off the MODEL and the rejected value never echoed. The kinds left to
//! the framework's clause are the ones whose sentence this API has not been
//! observed to state (a member the request never carried, a value outside an
//! enumerated set, a repeated element), rather than being given wording this
//! service has not been seen to use.
//!
//! # The body such a refusal is carried in
//!
//! `ValidationException` requires THREE members, not one:
//! `smithy_query(query="shape",shape="ValidationException")` reports `Message`
//! (`jsonName` "message"), `Reason` (`jsonName` "reason", a
//! `ValidationExceptionReason`) and `FieldList` (`jsonName` "fieldList", a list of
//! `ValidationExceptionField{Name, Message}`) all `required`. So a refusal of a
//! modelled constraint carries the same three members a refusal a handler raises
//! carries ([`super::field_validation_exception`]):
//! [`constraint_validation_exception`] builds that shape from the violations, and
//! [`crate::service::modelled_refusals`] is what answers with it — the framework's
//! own pre-dispatch envelope can carry a code and a message and nothing else.
//!
//! `reason` names the CLASS of failure from the model's own enum: a value that was
//! present and broke a rule is [`super::FIELD_VALIDATION_FAILED`] ("The input is
//! present and parsable, but it is otherwise invalid"), while a `@required` member
//! the request never carried is [`super::MISSING_INPUT`] ("The required input is
//! missing").
//!
//! # The one modelled bound a handler has to check itself
//!
//! The boundary walk checks a collection's `@length` against the schema of the
//! member that holds it, and codegen emits no per-element schema, so the `@length`
//! an ELEMENT shape declares goes unchecked wherever the elements are themselves
//! collections. A caller may not tell the difference, so the operation that reads
//! such a list checks that bound itself and states it through
//! [`element_min_length_exception`], which words it exactly as the walk would have.

use aws_smithy_schema_server::constraints::{path, Violation, ViolationKind};
use smithy_server_runtime::{Refusal, Refused};

use super::{FIELD_VALIDATION_FAILED, MISSING_INPUT};

/// The error code every refusal of a bad member value carries: this service's own
/// `ValidationException` shape, which every operation of this model declares.
pub const VALIDATION_EXCEPTION_CODE: &str = "ValidationException";

/// The HTTP status that shape declares (`@httpError` 400).
pub const VALIDATION_EXCEPTION_STATUS: u16 = 400;

/// The segment the framework's path spelling writes for a step from a collection
/// into one of its elements (`aws_smithy_schema_server::constraints::path`), with
/// the element's 1-based position — or a map entry's key — in the segment before
/// it.
const COLLECTION_STEP: &str = "member";

/// The sentence a member whose value is outside the pattern its model declares is
/// refused with: the member name in single quotes, the fixed phrase, then the
/// pattern exactly as the model writes it.
///
/// `member` is the modelled member name and `pattern` the regular expression from
/// the model; the value the request sent is never echoed.
pub fn pattern_refusal(member: &str, pattern: &str) -> String {
    format!("'{member}' must match regex {pattern}")
}

/// The member path as the MODEL spells it, from the path a violation carries.
///
/// A violation path is lowerCamel (`fileName`) while this model spells every
/// member in UpperCamel (`FileName`), so each member segment's first letter is
/// raised. A step into a collection is not a member: the framework spells one as
/// the element's 1-BASED position followed by [`COLLECTION_STEP`]
/// (`deviceIds.2.member`), and this API names an element of a list member by that
/// member followed by the element's ZERO-BASED index in square brackets
/// (`DeviceIds[1]`), so the pair collapses onto the member that holds it. A MAP
/// entry's step carries a key the caller chose rather than a position, and names
/// no member of the request, so such an entry is reported at the map member
/// itself.
pub fn modelled_member_path(path: &str) -> String {
    let mut named: Vec<String> = Vec::new();
    // The last segment read, which is a member name unless the NEXT segment turns
    // out to be the collection step — in which case it was an element's position
    // or an entry's key.
    let mut pending: Option<&str> = None;
    for segment in path.split('.') {
        if segment == COLLECTION_STEP {
            // A step whose preceding segment is no element position is a MAP entry,
            // whose key is the caller's rather than a member name: such an entry is
            // reported at the map member itself, so nothing is appended.
            if let Some(index) = pending.take().and_then(element_index) {
                match named.last_mut() {
                    Some(holder) => holder.push_str(&format!("[{index}]")),
                    // A path that opens with a collection step names no holding
                    // member to subscript, so the subscript stands alone rather
                    // than being dropped.
                    None => named.push(format!("[{index}]")),
                }
            }
            continue;
        }
        if let Some(member) = pending.replace(segment) {
            named.push(raised(member));
        }
    }
    if let Some(member) = pending {
        named.push(raised(member));
    }
    named.join(".")
}

/// The ZERO-based index of the element a collection step's preceding segment
/// names, or `None` when that segment is not an element position at all — a map
/// entry's key, which the caller chose.
fn element_index(segment: &str) -> Option<usize> {
    // The framework counts elements from 1, so a `0` segment is not a position it
    // wrote and is left to the map-entry reading.
    segment.parse::<usize>().ok()?.checked_sub(1)
}

/// One path segment with its first letter raised to the case the model spells a
/// member in. A segment that does not start with a lowercase letter is left
/// exactly as the walk wrote it.
fn raised(segment: &str) -> String {
    let mut characters = segment.chars();
    match characters.next() {
        Some(first) if first.is_ascii_lowercase() => {
            first.to_ascii_uppercase().to_string() + characters.as_str()
        }
        _ => segment.to_string(),
    }
}

/// The subject a refusal's SENTENCE quotes: the offending member's own name, which
/// is the deepest member of its path — `Location` for a member of a nested
/// structure, `DeviceIds[1]` for the second element of a list member.
///
/// The sentence names the member that failed, while the structured `fieldList`
/// entry names where in the request it sits
/// ([`modelled_member_path`]), so the two carry different text for a member below
/// the input's own.
pub fn quoted_member(path: &str) -> String {
    let named = modelled_member_path(path);
    match named.split('.').next_back() {
        Some(leaf) if !leaf.is_empty() => leaf.to_string(),
        _ => named,
    }
}

/// The sentence a string or a collection longer than the maximum its model declares
/// is refused with: the member name in single quotes, then the length it has to be
/// inside. Public so a handler that enforces the same bound ITSELF — a maximum the
/// request boundary does not refuse before the handler runs — states it in this one
/// wording rather than a second one.
pub fn max_length_refusal(member: &str, max: impl ::std::fmt::Display) -> String {
    format!("'{member}' must have length at most {max}")
}

/// The sentence this service words for one violation, or `None` for a violation
/// kind it states no sentence of its own for.
///
/// One form per BOUND a member can break, each naming the member and the limit the
/// MODEL declares for it and echoing no value the request sent: the expression a
/// value must match ([`pattern_refusal`]), the length a string or a collection must
/// be inside, and the range a number must be inside — the range form reading "must
/// not be greater/less than", the same phrasing this service's own handlers state a
/// bound with (`super::map_tiles`'s zoom ceiling).
fn sentence_for(violation: &Violation) -> Option<String> {
    let member = quoted_member(&violation.path);
    Some(match &violation.kind {
        ViolationKind::Pattern(pattern) => pattern_refusal(&member, pattern),
        ViolationKind::MinLength(min) => format!("'{member}' must have length at least {min}"),
        ViolationKind::MaxLength(max) => max_length_refusal(&member, max),
        ViolationKind::MinValue(min) => format!("'{member}' must not be less than {min}"),
        ViolationKind::MaxValue(max) => format!("'{member}' must not be greater than {max}"),
        // A member the request never carried, a value outside an enumerated set and
        // a repeated element keep the framework's own clause: this API has not been
        // observed to state a sentence of its own for them.
        _ => return None,
    })
}

/// The sentence one violation is STATED with, whoever worded it: this service's own
/// where it words one, else the clause the framework words for that violation kind.
fn stated(violation: &Violation) -> String {
    sentence_for(violation).unwrap_or_else(|| violation.message())
}

/// `violation` restated about the member as the MODEL spells it
/// ([`modelled_member_path`]).
///
/// The one change is the path: the framework spells a position in its own form
/// (lowerCamel members, a collection step carrying a 1-based position), and every
/// sentence of a refusal names the member the way the request's own model does, so
/// the clause a violation kind this service states no sentence of its own for
/// names it that way too.
fn as_modelled(violation: &Violation) -> Violation {
    Violation {
        path: modelled_member_path(&violation.path),
        ..violation.clone()
    }
}

/// The `ValidationExceptionReason` a refusal of `violations` reports, from the
/// model's own enum: a `@required` member the request never carried is missing
/// input, and a value that was there and broke a rule is a field validation
/// failure. A refusal that is both is reported as the field failure, because a
/// field of the request did fail.
fn reason_for(violations: &[Violation]) -> &'static str {
    let every_one_absent = violations
        .iter()
        .all(|violation| matches!(violation.kind, ViolationKind::MissingRequiredMember));
    if every_one_absent {
        MISSING_INPUT
    } else {
        FIELD_VALIDATION_FAILED
    }
}

/// The `ValidationException` this service answers the violations of a modelled
/// constraint with, or `None` when there is nothing to refuse.
///
/// `message` is the ONE sentence this service words when a single violation is
/// worded by it, and otherwise the clause the framework states for the set — a
/// violation kind this service words no sentence of its own for keeps that clause
/// rather than being given one this API has not been observed to state. `fieldList`
/// names one entry per violation, in the order the walk found them, each naming
/// where in the request the value sat and repeating that violation's own sentence;
/// two violations that would state the identical entry state it once.
pub fn constraint_validation_exception(
    violations: &[Violation],
) -> Option<crate::ops::types::ValidationException> {
    if violations.is_empty() {
        return None;
    }
    // Every violation restated about the member as the model spells it, so one body
    // names one member one way whichever of its sentences states it.
    let named: Vec<Violation> = violations.iter().map(as_modelled).collect();
    let message = match named.as_slice() {
        [only] => sentence_for(only),
        _ => None,
    }
    .or_else(|| aws_smithy_schema_server::envelope(&named))?;
    let mut field_list: Vec<crate::ops::types::ValidationExceptionField> = Vec::new();
    for violation in &named {
        let entry = crate::ops::types::ValidationExceptionField {
            name: violation.path.clone(),
            message: stated(violation),
        };
        if !field_list
            .iter()
            .any(|held| held.name == entry.name && held.message == entry.message)
        {
            field_list.push(entry);
        }
    }
    Some(crate::ops::types::ValidationException {
        message,
        reason: reason_for(violations).to_string(),
        field_list,
    })
}

/// The `ValidationException` ONE element of a list is refused with when it is
/// shorter than the `@length` MINIMUM its element shape declares.
///
/// `member` is the path to the list member as the MODEL spells it
/// (`["FilterGeometry", "Polygon"]`), `index` the element's zero-based position in
/// it, and `minimum` the bound the model declares on the element shape.
///
/// Such a bound is modelled, but the boundary walk cannot reach it: it checks a
/// collection's own `@length` against the schema of the member that holds it, and
/// codegen emits no per-element schema, so a list whose elements are THEMSELVES
/// collections arrives at a handler with its elements' own bound unchecked
/// (`aws_smithy_schema_server::constraints`' list walk states exactly that). A
/// caller may not tell the difference, so the bound is enforced where the list is
/// read and the refusal is worded here — as one violation of that element, spelled
/// in the framework's own path form and then stated by the same two functions every
/// other constraint refusal of this service goes through, so one bound reads the
/// same whoever caught it.
pub fn element_min_length_exception(
    member: &[&str],
    index: usize,
    minimum: usize,
) -> crate::ops::types::ValidationException {
    let mut segments: Vec<String> = member.iter().copied().map(path::member).collect();
    // The framework counts a collection's elements from 1.
    segments.push(path::element(index + 1));
    one_violation(&Violation {
        path: path::join(&segments),
        kind: ViolationKind::MinLength(i64::try_from(minimum).unwrap_or(i64::MAX)),
        // No constraint refusal of this service echoes a value the request sent.
        value: None,
        sensitive: true,
    })
}

/// The body ONE violation is refused with: the sentence this service states about
/// it, the reason naming its class, and the single `fieldList` entry naming where in
/// the request it sat — the same three members
/// [`constraint_validation_exception`] builds for a whole set.
fn one_violation(violation: &Violation) -> crate::ops::types::ValidationException {
    let named = as_modelled(violation);
    let sentence = stated(&named);
    crate::ops::types::ValidationException {
        message: sentence.clone(),
        reason: reason_for(::std::slice::from_ref(violation)).to_string(),
        field_list: vec![crate::ops::types::ValidationExceptionField {
            name: named.path,
            message: sentence,
        }],
    }
}

/// How this service states `refusal`, or `None` to keep the framework's own
/// wording.
///
/// One sentence names ONE member, so a refusal carrying several violations keeps
/// the framework's clause rather than being collapsed into a sentence that would
/// name only one of them.
pub fn refused_constraint(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let [violation] = violations.as_slice() else {
        return None;
    };
    Some(Refused {
        code: VALIDATION_EXCEPTION_CODE.to_string(),
        message: sentence_for(violation)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pattern violation at `path`, the violation class this service words a
    /// sentence of its own for.
    fn pattern_violation(path: &str) -> Violation {
        Violation {
            path: path.to_string(),
            kind: ViolationKind::Pattern(r"^[-._\w]+$".to_string()),
            value: Some("bad name!".to_string()),
            sensitive: false,
        }
    }

    /// RULE: a violation's path names the member the way the model spells it, with
    /// a list element named by its zero-based index in square brackets. The rows
    /// span what the rendering generalises over: a one-word member, a multi-word
    /// one, a nested path, a list element, a member of a list element, a map entry
    /// (whose key names no member), a deeper subscript and a segment that is
    /// already upper case.
    #[test]
    fn a_violation_path_names_the_modelled_member() {
        let rows: [(&str, &str, &str); 10] = [
            ("key", "Key", "Key"),
            ("fileName", "FileName", "FileName"),
            ("configuration.style", "Configuration.Style", "Style"),
            ("deviceIds.2.member", "DeviceIds[1]", "DeviceIds[1]"),
            ("deviceIds.1.member", "DeviceIds[0]", "DeviceIds[0]"),
            ("updates.1.member.deviceId", "Updates[0].DeviceId", "DeviceId"),
            (
                "multiPolygon.2.member.1.member",
                "MultiPolygon[1][0]",
                "MultiPolygon[1][0]",
            ),
            ("tags.env.member", "Tags", "Tags"),
            (
                "outputOptions.location",
                "OutputOptions.Location",
                "Location",
            ),
            ("FileName", "FileName", "FileName"),
        ];
        for (path, expected_path, expected_subject) in rows {
            let named = modelled_member_path(path);
            assert_eq!(
                named, expected_path,
                "case {path:?}: expected {expected_path:?}, got {named:?}"
            );
            let quoted = quoted_member(path);
            assert_eq!(
                quoted, expected_subject,
                "case {path:?}: expected the sentence to quote {expected_subject:?}, \
                 got {quoted:?}"
            );
        }
    }

    /// RULE: every BOUND a member can break takes this service's own sentence —
    /// naming the member and the limit the model declares, and echoing no value the
    /// request sent — while a kind this API states no sentence for keeps the
    /// framework's clause. The rows span the four bound kinds plus one of each
    /// unworded kind.
    #[test]
    fn every_bound_kind_takes_this_services_sentence() {
        let rows: [(&str, ViolationKind, Option<&str>); 7] = [
            (
                "a pattern",
                ViolationKind::Pattern(r"^sprites(@2x)?\.(png|json)$".to_string()),
                Some(r"'FileName' must match regex ^sprites(@2x)?\.(png|json)$"),
            ),
            (
                "a length minimum",
                ViolationKind::MinLength(1),
                Some("'FileName' must have length at least 1"),
            ),
            (
                "a length maximum",
                ViolationKind::MaxLength(100),
                Some("'FileName' must have length at most 100"),
            ),
            (
                "a range minimum",
                ViolationKind::MinValue("1".to_string()),
                Some("'FileName' must not be less than 1"),
            ),
            (
                "a range maximum",
                ViolationKind::MaxValue("20".to_string()),
                Some("'FileName' must not be greater than 20"),
            ),
            ("an absent member", ViolationKind::MissingRequiredMember, None),
            (
                "a value outside an enumerated set",
                ViolationKind::EnumValue(vec!["Parquet".to_string()]),
                None,
            ),
        ];
        for (case, kind, expected) in rows {
            let violation = Violation {
                path: "fileName".to_string(),
                kind,
                value: Some("unknown.png".to_string()),
                sensitive: false,
            };
            let chosen = refused_constraint(&Refusal::Invalid(vec![violation]));
            let expected = expected.map(|message| Refused {
                code: VALIDATION_EXCEPTION_CODE.to_string(),
                message: message.to_string(),
            });
            assert_eq!(
                chosen, expected,
                "case {case:?}: expected {expected:?}, got {chosen:?}"
            );
        }
    }

    /// RULE: one sentence names ONE member, so a refusal naming several members at
    /// once keeps the framework's clause — and a caller the request never
    /// authenticated is no constraint refusal at all.
    #[test]
    fn a_refusal_of_several_members_keeps_the_frameworks_clause() {
        let pattern = pattern_violation("fileName");
        let missing = Violation {
            path: "mapName".to_string(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        };
        for (case, refusal) in [
            (
                "several members at once",
                Refusal::Invalid(vec![pattern, missing]),
            ),
            ("an unauthenticated caller", Refusal::Unauthenticated),
        ] {
            let chosen = refused_constraint(&refusal);
            assert_eq!(
                chosen, None,
                "case {case:?}: expected the framework's own wording, got {chosen:?}"
            );
        }
    }

    /// RULE: the body of a refusal carries all three members the model requires —
    /// the sentence, the reason naming the failure's class, and one `fieldList`
    /// entry per offending member, whose own message repeats that member's
    /// sentence.
    #[test]
    fn a_refusal_body_carries_the_reason_and_the_field_list() {
        let refused = constraint_validation_exception(&[pattern_violation("name")])
            .expect("one violation is a refusal");
        assert_eq!(
            refused.message, r"'Name' must match regex ^[-._\w]+$",
            "case \"one pattern violation\": expected this service's sentence, got {:?}",
            refused.message
        );
        assert_eq!(
            refused.reason, FIELD_VALIDATION_FAILED,
            "case \"one pattern violation\": expected the field-failure reason, got {:?}",
            refused.reason
        );
        let entries: Vec<(&str, &str)> = refused
            .field_list
            .iter()
            .map(|entry| (entry.name.as_str(), entry.message.as_str()))
            .collect();
        assert_eq!(
            entries,
            vec![("Name", r"'Name' must match regex ^[-._\w]+$")],
            "case \"one pattern violation\": expected one entry naming the member, \
             got {entries:?}"
        );
    }

    /// RULE: the sentence quotes the offending member's own name while the
    /// `fieldList` entry names where in the request it sits — the two differ for a
    /// member below the input's own.
    #[test]
    fn a_nested_member_is_quoted_by_name_and_reported_by_path() {
        let refused = constraint_validation_exception(&[pattern_violation("outputOptions.location")])
            .expect("one violation is a refusal");
        assert_eq!(
            refused.message, r"'Location' must match regex ^[-._\w]+$",
            "case \"a nested member\": expected the leaf member quoted, got {:?}",
            refused.message
        );
        assert_eq!(
            refused
                .field_list
                .first()
                .map(|entry| entry.name.as_str()),
            Some("OutputOptions.Location"),
            "case \"a nested member\": expected the dotted path in fieldList, got {:?}",
            refused.field_list
        );
    }

    /// RULE: a refusal of members the request never carried reports the reason the
    /// model has for missing input, keeps the clause the framework words for the
    /// set, and still names every absent member in `fieldList`.
    #[test]
    fn absent_required_members_are_reported_as_missing_input() {
        let absent = |member: &str| Violation {
            path: member.to_string(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        };
        let refused = constraint_validation_exception(&[absent("name"), absent("outputOptions")])
            .expect("two violations are a refusal");
        assert_eq!(
            refused.reason, MISSING_INPUT,
            "case \"two absent members\": expected the missing-input reason, got {:?}",
            refused.reason
        );
        let named: Vec<&str> = refused
            .field_list
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(
            named,
            vec!["Name", "OutputOptions"],
            "case \"two absent members\": expected both members named, got {named:?}"
        );
        assert_eq!(
            refused.message,
            aws_smithy_schema_server::envelope(&[absent("Name"), absent("OutputOptions")])
                .unwrap_or_default(),
            "case \"two absent members\": expected the framework's own clause about the \
             members as the model spells them, got {:?}",
            refused.message
        );
    }

    /// RULE: nothing refused is no refusal at all.
    #[test]
    fn no_violation_is_no_refusal() {
        let refused = constraint_validation_exception(&[]);
        assert!(
            refused.is_none(),
            "case \"no violation\": expected no refusal, got {refused:?}"
        );
    }
}
