// SPDX-License-Identifier: CC0-1.0

//! The cases pinning what [`super`] states for a refusal: the envelope, the clause of each
//! constraint class, the orders an enumerated set is stated in and the grouped clause a
//! collection's elements earn.
//!
//! Moved out of the module body so the renderer and its cases each sit in a file of their
//! own; every case is the one it was, and `use super::…` reaches the same items.

use super::{
    api_parameter_path, array_too_short, aws_validation_refusal,
    aws_validation_refusal_over_elements,
    aws_validation_refusal_over_elements_stating_withholding, aws_validation_refusal_with,
    aws_validation_refusal_withholding, aws_validation_refusal_withholding_violations,
    aws_validation_refusal_withholding_with, element_set_requirement, enum_value_bucket,
    enum_value_not_found,
    envelope_over, float_value_text, hashed_enum_order, in_float_value_rendering,
    in_hashed_enum_order, in_member_path_order, in_pattern_first_order, in_stated_enum_order,
    instance_type_mismatch, map_key_refusal,
    map_key_refusal_quoting, map_key_requirements_refusal, must_be_at_least, must_be_at_most,
    must_be_one_of,
    must_match_pattern, parameter_pattern_mismatch, parameter_pattern_refusal,
    parameter_value_mismatch, parameters_value_mismatch, pattern_constraint_report,
    pattern_mismatch, pattern_requirement_unstated, property_count_refusal,
    quoting_the_submitted_collection, quoting_the_whole_submitted_value, requirement,
    stated_enum_value_set, stated_length, string_too_long, string_too_short,
    StatedEnumValueSets,
};
use crate::validation::{rendered_blob, rendered_list, unanchored_grouping_alternation,
    SubmittedEcho};
use aws_smithy_schema::{Schema, ShapeId, ShapeType, TraitMap};
use aws_smithy_schema_server::constraints::{
    ElementConstraintsTrait, LengthTrait, PatternTrait,
};
use aws_smithy_schema_server::{envelope, Violation, ViolationKind};
use smithy_server_runtime::Refusal;
use std::sync::LazyLock;

/// One violation of `kind` at `path`, for the value a request sent.
fn violation(path: &str, kind: ViolationKind, value: &str) -> Violation {
    Violation {
        path: path.to_owned(),
        kind,
        value: Some(value.to_owned()),
        sensitive: false,
    }
}

/// RULE: the length a `@length` clause states is the size the check counted — a
/// string's characters, a collection's elements, a blob's bytes — read off the walk's
/// own rendering of the value or off the value re-read from the request; no other
/// constraint class states one, and neither does a value nothing at hand measures.
///
/// The rows span what that generalises over: the kind of shape the length was counted
/// on, which bound was broken, where the number is read from, and the values no length
/// can be stated for.
#[test]
fn a_length_clause_states_the_size_the_check_counted() {
    /// One row: the case it names, the constraint it broke, the value the walk holds,
    /// how a clause can state that value, and the length stated for it.
    type LengthRow = (
        &'static str,
        ViolationKind,
        Option<String>,
        SubmittedEcho,
        Option<usize>,
    );

    // (case, kind, the value the walk holds, the echo, the length stated)
    let rows: Vec<LengthRow> = vec![
        (
            "a string over its maximum, re-read from the request",
            ViolationKind::MaxLength(64),
            Some("n".repeat(65)),
            SubmittedEcho::Rendered("n".repeat(65)),
            Some(65),
        ),
        (
            "a string under its minimum",
            ViolationKind::MinLength(1),
            Some(String::new()),
            SubmittedEcho::Rendered(String::new()),
            Some(0),
        ),
        (
            "a string of multi-byte characters, counted in characters",
            ViolationKind::MaxLength(3),
            Some("\u{e9}\u{e9}\u{e9}\u{e9}".to_owned()),
            SubmittedEcho::Rendered("\u{e9}\u{e9}\u{e9}\u{e9}".to_owned()),
            Some(4),
        ),
        (
            "a sensitive string, whose summary the walk withheld",
            ViolationKind::MaxLength(128),
            None,
            SubmittedEcho::Rendered("t".repeat(129)),
            Some(129),
        ),
        (
            "a list over its element maximum",
            ViolationKind::MaxLength(10),
            Some("11 items".to_owned()),
            SubmittedEcho::Rendered(rendered_list(&["a", "b"])),
            Some(11),
        ),
        (
            "an empty list under its minimum",
            ViolationKind::MinLength(1),
            Some("0 items".to_owned()),
            SubmittedEcho::Rendered("[]".to_owned()),
            Some(0),
        ),
        (
            "a map over its entry maximum",
            ViolationKind::MaxLength(50),
            Some("51 entries".to_owned()),
            SubmittedEcho::Unrendered,
            Some(51),
        ),
        (
            "a blob rendering: its own byte count, not the width of the summary",
            ViolationKind::MinLength(1),
            None,
            SubmittedEcho::Rendered(rendered_blob(0)),
            Some(0),
        ),
        (
            "a large blob, whose summary the walk kept",
            ViolationKind::MaxLength(1024),
            Some("1048576 bytes".to_owned()),
            SubmittedEcho::Unrendered,
            Some(1_048_576),
        ),
        (
            "a value elided past the ceiling the collecting walk states",
            ViolationKind::MaxLength(64),
            Some("nnn... [20000 bytes]".to_owned()),
            SubmittedEcho::Unrendered,
            None,
        ),
        (
            "a collection reached with no size beside it",
            ViolationKind::MaxLength(10),
            None,
            SubmittedEcho::Rendered(rendered_list(&["a", "b"])),
            None,
        ),
        (
            "a member that was absent altogether",
            ViolationKind::MinLength(1),
            None,
            SubmittedEcho::Absent,
            None,
        ),
    ];

    for (case, kind, stored, echo, expected) in rows {
        let held = Violation {
            path: "member".to_owned(),
            kind,
            value: stored,
            sensitive: false,
        };
        let actual = stated_length(&held, &echo);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // Every OTHER constraint class states no length, whatever value is at hand.
    for kind in [
        ViolationKind::MissingRequiredMember,
        ViolationKind::MaxValue("100".to_owned()),
        ViolationKind::MinValue("1".to_owned()),
        ViolationKind::Pattern("^[a-z]+$".to_owned()),
        ViolationKind::EnumValue(vec!["NUMERIC".to_owned()]),
        ViolationKind::UniqueItems,
    ] {
        let held = violation("member", kind.clone(), "abcdef");
        let actual = stated_length(&held, &SubmittedEcho::Rendered("abcdef".to_owned()));
        assert_eq!(
            actual, None,
            "case {kind:?}: only a length clause states a length, got {actual:?}"
        );
    }
}

/// RULE: the clauses come out with the members in the order the walk found them, and
/// within one member its `@pattern` requirement before that member's others.
///
/// The rows span what the order generalises over: a member whose pattern was reported
/// after another of its requirements and one where it came first, a member with no
/// pattern at all, several members interleaved, and the empty refusal.
#[test]
fn a_members_pattern_requirement_is_stated_before_its_others() {
    /// The `(path, is a pattern)` pairs one ordering produced, as a reader sees them.
    fn stated(violations: &[Violation]) -> Vec<(&str, bool)> {
        in_pattern_first_order(violations)
            .into_iter()
            .map(|violation| {
                (
                    violation.path.as_str(),
                    matches!(violation.kind, ViolationKind::Pattern(_)),
                )
            })
            .collect()
    }

    let pattern = |path: &str| {
        violation(
            path,
            ViolationKind::Pattern("^[a-z]+$".to_owned()),
            "NOPE",
        )
    };
    let length = |path: &str| violation(path, ViolationKind::MinLength(1), "");
    let range = |path: &str| violation(path, ViolationKind::MaxValue("1".to_owned()), "2.5");

    /// One row: the case, the violations the walk collected, and the order they come
    /// out in.
    type Row = (&'static str, Vec<Violation>, Vec<(&'static str, bool)>);

    let cases: [Row; 5] = [
        (
            "a member whose length was reported before its pattern",
            vec![length("name"), pattern("name")],
            vec![("name", true), ("name", false)],
        ),
        (
            "a member whose pattern was reported first already",
            vec![pattern("name"), length("name")],
            vec![("name", true), ("name", false)],
        ),
        (
            "a member with no pattern at all",
            vec![range("threshold")],
            vec![("threshold", false)],
        ),
        (
            "two members, each with two requirements",
            vec![
                length("first"),
                range("second"),
                pattern("second"),
                pattern("first"),
            ],
            vec![
                ("first", true),
                ("first", false),
                ("second", true),
                ("second", false),
            ],
        ),
        ("no violation at all", Vec::new(), Vec::new()),
    ];

    for (case, violations, expected) in cases {
        let actual = stated(&violations);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the order {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: the clauses come out ordered by the member path each is stated at, with two
/// requirements of one member in the order the walk collected them.
///
/// The rows span what the order generalises over: two members the walk reported in the
/// wrong order and in the right one, a nested path against a top-level one, a member with
/// two requirements, and the empty refusal.
#[test]
fn the_clauses_come_out_ordered_by_member_path() {
    /// The `(path, is a pattern)` pairs one ordering produced, as a reader sees them.
    fn stated(violations: &[Violation]) -> Vec<(&str, bool)> {
        in_member_path_order(violations)
            .into_iter()
            .map(|violation| {
                (
                    violation.path.as_str(),
                    matches!(violation.kind, ViolationKind::Pattern(_)),
                )
            })
            .collect()
    }

    let pattern = |path: &str| violation(path, ViolationKind::Pattern("^[a-z]+$".to_owned()), "NOPE");
    let length = |path: &str| violation(path, ViolationKind::MinLength(1), "");

    /// One row: the case, the violations the walk collected, and the order they come out
    /// in.
    type Row = (&'static str, Vec<Violation>, Vec<(&'static str, bool)>);

    let cases: [Row; 5] = [
        (
            "two members the walk reported in the other order",
            vec![length("name"), pattern("accountId")],
            vec![("accountId", true), ("name", false)],
        ),
        (
            "the same two in the order the paths already sort",
            vec![pattern("accountId"), length("name")],
            vec![("accountId", true), ("name", false)],
        ),
        (
            "a nested member beside a top-level one",
            vec![length("resourceId"), pattern("filterCriteria.comparison")],
            vec![("filterCriteria.comparison", true), ("resourceId", false)],
        ),
        (
            "two requirements of one member, which keep the walk's order",
            vec![length("name"), pattern("name")],
            vec![("name", false), ("name", true)],
        ),
        ("no violation at all", Vec::new(), Vec::new()),
    ];

    for (case, violations, expected) in cases {
        let actual = stated(&violations);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the order {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: a floating-point value is quoted back with a fractional part or an exponent,
/// in scientific notation outside the plain-decimal band.
///
/// The rows differ along what the rule generalises over: the magnitude (far below the
/// band, just below it, inside it, at and past its upper end), the sign, whether the
/// value is whole or fractional, how many digits it carries, and zero.
#[test]
fn a_floating_point_value_is_quoted_the_way_a_service_writes_one() {
    let rows: [(f64, &str); 14] = [
        (0.0, "0.0"),
        (1.0, "1.0"),
        (-5.0, "-5.0"),
        (0.5, "0.5"),
        (1.000001, "1.000001"),
        (-0.000001, "-1.0E-6"),
        (-1.5e-7, "-1.5E-7"),
        (0.001, "0.001"),
        (-0.0009, "-9.0E-4"),
        (9999999.0, "9999999.0"),
        (1e7, "1.0E7"),
        (12345678.0, "1.2345678E7"),
        (-1e30, "-1.0E30"),
        (2.5e-12, "2.5E-12"),
    ];
    for (value, expected) in rows {
        let rendered = float_value_text(value);
        assert_eq!(
            rendered, expected,
            "case {value}: expected {expected:?}, got {rendered:?}"
        );
    }
}

/// RULE: the value half of a clause about a COLLECTION is replaced by the collection
/// the caller submitted, and only there: a clause whose stored value is already the
/// caller's own bytes, and a collection the walk could not render, keep what they had.
///
/// The rows span both collection summaries the walk writes, both `@length` bounds, a
/// value that is not a summary at all, a violation of another class, and an echo the
/// walk could not produce.
#[test]
fn a_clause_about_a_collection_quotes_the_collection_that_was_submitted() {
    use crate::validation::SubmittedEcho;

    // (case, the violation's kind, its stored value, the echo, the value stated)
    let rows: [(&str, ViolationKind, &str, SubmittedEcho, &str); 6] = [
        (
            "a list over its maximum",
            ViolationKind::MaxLength(1),
            "2 items",
            SubmittedEcho::Rendered("[a, b]".to_string()),
            "[a, b]",
        ),
        (
            "an empty list under its minimum",
            ViolationKind::MinLength(1),
            "0 items",
            SubmittedEcho::Rendered("[]".to_string()),
            "[]",
        ),
        (
            "a map over its maximum",
            ViolationKind::MaxLength(1),
            "2 entries",
            SubmittedEcho::Rendered("{a=1, b=2}".to_string()),
            "{a=1, b=2}",
        ),
        (
            "a value that is the caller's own bytes",
            ViolationKind::MaxLength(1),
            "a-name",
            SubmittedEcho::Rendered("a-name".to_string()),
            "a-name",
        ),
        (
            "a violation of another class",
            ViolationKind::Pattern("[a-z]+".to_string()),
            "2 items",
            SubmittedEcho::Rendered("[a, b]".to_string()),
            "2 items",
        ),
        (
            "a collection the walk could not render",
            ViolationKind::MaxLength(1),
            "2 items",
            SubmittedEcho::Unrendered,
            "2 items",
        ),
    ];

    for (case, kind, stored, echo, expected) in rows {
        let stated = quoting_the_submitted_collection(violation("tags", kind, stored), echo);
        assert_eq!(
            stated.value.as_deref(),
            Some(expected),
            "case {case:?}: expected {expected:?}, got {:?}",
            stated.value
        );
    }
}

/// RULE: a clause whose value half the framework ELIDED states the whole value the
/// caller submitted, and only there: a clause the framework wrote from something else
/// keeps what it had.
///
/// The rows span the forms the framework's rendering takes — the value itself, a prefix
/// plus the marker naming its byte count — beside the ones that are not that rendering
/// at all: a collection's size summary, an echo the walk could not produce, and a stored
/// value that is a prefix of the submitted one WITHOUT the marker.
#[test]
fn a_clause_the_framework_elided_quotes_the_whole_submitted_value() {
    use crate::validation::SubmittedEcho;

    let long = "x".repeat(300);
    let elided = format!("{}... [{} bytes]", &long[..256], long.len());
    // (case, the violation's stored value, the echo, the value stated)
    let rows: [(&str, &str, SubmittedEcho, &str); 5] = [
        (
            "a value the framework elided",
            elided.as_str(),
            SubmittedEcho::Rendered(long.clone()),
            long.as_str(),
        ),
        (
            "a value short enough to be stored whole",
            "a-name",
            SubmittedEcho::Rendered("a-name".to_string()),
            "a-name",
        ),
        (
            "a collection's size summary, which is no elision of a value",
            "2 items",
            SubmittedEcho::Rendered("[a, b]".to_string()),
            "2 items",
        ),
        (
            "an echo the walk could not produce",
            elided.as_str(),
            SubmittedEcho::Unrendered,
            elided.as_str(),
        ),
        (
            "a prefix carrying no byte-count marker",
            "xxx",
            SubmittedEcho::Rendered(long.clone()),
            "xxx",
        ),
    ];

    for (case, stored, echo, expected) in rows {
        let stated = quoting_the_whole_submitted_value(
            violation("description", ViolationKind::MaxLength(8), stored),
            &echo,
        );
        assert_eq!(
            stated.value.as_deref(),
            Some(expected),
            "case {case:?}: expected a value of {} bytes, got {:?} bytes",
            expected.len(),
            stated.value.as_deref().map(str::len)
        );
    }
}

/// RULE: the rendering reaches a clause only for a member the CALLER says is floating
/// point, and only the value half of that clause changes.
#[test]
fn only_a_floating_point_members_clause_is_requoted() {
    let float = violation(
        "inferenceConfig.topP",
        ViolationKind::MinValue("0".to_owned()),
        "-0.000001",
    );
    let integral = violation("maxResults", ViolationKind::MinValue("1".to_owned()), "0");
    let is_float = |path: &str| path == "inferenceConfig.topP";
    let requoted = in_float_value_rendering(&float, is_float);
    assert_eq!(
        requoted.message(),
        "Value '-1.0E-6' at 'inferenceConfig.topP' failed to satisfy constraint: Member \
             must have value greater than or equal to 0",
        "expected the float member's value requoted, got {:?}",
        requoted.message()
    );
    let untouched = in_float_value_rendering(&integral, is_float);
    assert_eq!(
        untouched.message(),
        integral.message(),
        "expected an integral member's clause untouched, got {:?}",
        untouched.message()
    );
}

/// RULE: a refusal about a map's KEY is the framework's envelope over a clause that
/// names the map MEMBER, states no value (a map has no scalar rendering) and lists
/// what a key has to satisfy, in the framework's own requirement sentences.
///
/// The rows differ along the member path and along the bounds and pattern the key
/// shape declares, so nothing of one caller's shape is baked into the rendering.
#[test]
fn a_map_key_refusal_states_what_a_key_must_satisfy() {
    // (case, member path, minimum, maximum, pattern, the message stated)
    let rows: [(&str, &str, i64, i64, &str, &str); 2] = [
        (
            "a top-level map member",
            "parameters",
            1,
            192,
            "^[.$a-zA-Z0-9_-]+$",
            "1 validation error detected: Value at 'parameters' failed to satisfy \
                 constraint: Map keys must satisfy constraint: [Member must have length less \
                 than or equal to 192, Member must have length greater than or equal to 1, \
                 Member must satisfy regular expression pattern: ^[.$a-zA-Z0-9_-]+$]",
        ),
        (
            "a map nested under a list element",
            "entries.2.member.tags",
            0,
            128,
            "[a-z]+",
            "1 validation error detected: Value at 'entries.2.member.tags' failed to \
                 satisfy constraint: Map keys must satisfy constraint: [Member must have \
                 length less than or equal to 128, Member must have length greater than or \
                 equal to 0, Member must satisfy regular expression pattern: [a-z]+]",
        ),
    ];

    for (case, member_path, min, max, pattern, expected) in rows {
        let stated = map_key_refusal(member_path, min, max, pattern);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE: the same refusal QUOTES the map the key was held in for the service whose
/// recordings show that half, and lists the `@pattern` only where the key shape
/// declares one — everything else (the envelope, the member path, the requirement
/// sentences) is the same rendering.
///
/// The rows differ along whether the map is quoted, how many entries it holds and
/// whether the key shape carries a pattern, so neither half is baked into the other.
#[test]
fn a_quoted_map_key_refusal_states_the_map_it_refused() {
    /// One row: the member path, the map as quoted (`None` for the valueless clause),
    /// the key shape's `@length` bounds and its `@pattern`, and the message stated.
    struct Row {
        case: &'static str,
        member_path: &'static str,
        value: Option<&'static str>,
        min: i64,
        max: i64,
        pattern: Option<&'static str>,
        expected: &'static str,
    }

    let rows = [
        Row {
            case: "a key shape with a pattern, quoting the map",
            member_path: "roles",
            value: Some("{nonsense=arn:aws:iam::000000000000:role/R}"),
            min: 1,
            max: 128,
            pattern: Some("(un)?authenticated"),
            expected: "1 validation error detected: Value \
                           '{nonsense=arn:aws:iam::000000000000:role/R}' at 'roles' failed to \
                           satisfy constraint: Map keys must satisfy constraint: [Member must \
                           have length less than or equal to 128, Member must have length \
                           greater than or equal to 1, Member must satisfy regular expression \
                           pattern: (un)?authenticated]",
        },
        Row {
            case: "a key shape with no pattern, quoting a two-entry map",
            member_path: "principalTags",
            value: Some("{a=sub, b=aud}"),
            min: 1,
            max: 128,
            pattern: None,
            expected: "1 validation error detected: Value '{a=sub, b=aud}' at \
                           'principalTags' failed to satisfy constraint: Map keys must satisfy \
                           constraint: [Member must have length less than or equal to 128, \
                           Member must have length greater than or equal to 1]",
        },
        Row {
            case: "no map quoted at all",
            member_path: "principalTags",
            value: None,
            min: 1,
            max: 128,
            pattern: None,
            expected: "1 validation error detected: Value at 'principalTags' failed to \
                           satisfy constraint: Map keys must satisfy constraint: [Member must \
                           have length less than or equal to 128, Member must have length \
                           greater than or equal to 1]",
        },
    ];

    for row in rows {
        let stated = map_key_refusal_quoting(
            row.member_path,
            row.value,
            row.min,
            row.max,
            row.pattern,
        );
        assert_eq!(
            stated, row.expected,
            "case {:?}: expected {:?}, got {stated:?}",
            row.case, row.expected
        );
    }
}

/// RULE: the requirements a key clause lists are the CALLER's where the key shape's
/// constraint is one the bounds-and-pattern parameters cannot express — an enumerated
/// value set — and everything else about the message is the same body
/// [`map_key_refusal_quoting`] runs.
///
/// The rows differ along the constraint class the key shape declares, how many
/// requirements it states and whether the map is quoted.
#[test]
fn a_map_key_refusal_states_the_requirements_it_was_given() {
    /// One row: the member path, the map as quoted (`None` for the valueless clause),
    /// the requirements the key shape declares, and the message stated.
    struct Row {
        case: &'static str,
        member_path: &'static str,
        value: Option<&'static str>,
        requirements: Vec<String>,
        expected: &'static str,
    }

    let enum_set = requirement(ViolationKind::EnumValue(vec![
        "INDEX_SLOW_LOGS".to_owned(),
        "AUDIT_LOGS".to_owned(),
    ]));
    let length = requirement(ViolationKind::MaxLength(128));
    let rows = [
        Row {
            case: "an enumerated key set, quoting the map",
            member_path: "logPublishingOptions",
            value: Some("{ACCESS_LOGS=Option(enabled=true)}"),
            requirements: vec![enum_set.clone()],
            expected: "1 validation error detected: Value \
                           '{ACCESS_LOGS=Option(enabled=true)}' at 'logPublishingOptions' \
                           failed to satisfy constraint: Map keys must satisfy constraint: \
                           [Member must satisfy enum value set: [INDEX_SLOW_LOGS, AUDIT_LOGS]]",
        },
        Row {
            case: "the same set with no map quoted",
            member_path: "logPublishingOptions",
            value: None,
            requirements: vec![enum_set.clone()],
            expected: "1 validation error detected: Value at 'logPublishingOptions' failed \
                           to satisfy constraint: Map keys must satisfy constraint: [Member \
                           must satisfy enum value set: [INDEX_SLOW_LOGS, AUDIT_LOGS]]",
        },
        Row {
            case: "two requirements, in the order they were given",
            member_path: "tags",
            value: Some("{k=v}"),
            requirements: vec![length.clone(), enum_set.clone()],
            expected: "1 validation error detected: Value '{k=v}' at 'tags' failed to \
                           satisfy constraint: Map keys must satisfy constraint: [Member must \
                           have length less than or equal to 128, Member must satisfy enum \
                           value set: [INDEX_SLOW_LOGS, AUDIT_LOGS]]",
        },
    ];

    for row in rows {
        let stated =
            map_key_requirements_refusal(row.member_path, row.value, &row.requirements);
        assert_eq!(
            stated, row.expected,
            "case {:?}: expected {:?}, got {stated:?}",
            row.case, row.expected
        );
    }
}

#[test]
fn a_constraint_refusal_is_stated_as_aws_states_it() {
    let refusal = Refusal::Invalid(vec![violation(
        "identifiers.1.member.featureGroupName",
        ViolationKind::Pattern(r"^([a-zA-Z0-9]([-_]*[a-zA-Z0-9]){0,63})$".to_owned()),
        "not a valid name!!",
    )]);
    let stated = aws_validation_refusal(&refusal).expect("a constraint refusal is stated");
    assert_eq!(
        stated.code, "ValidationException",
        "expected the JSON protocols' own refusal code, got {:?}",
        stated.code
    );
    assert_eq!(
        stated.message,
        "1 validation error detected: Value 'not a valid name!!' at \
             'identifiers.1.member.featureGroupName' failed to satisfy constraint: Member must \
             satisfy regular expression pattern: ([a-zA-Z0-9]([-_]*[a-zA-Z0-9]){0,63})",
        "expected the AWS envelope with the pattern quoted unanchored, got {:?}",
        stated.message
    );
}

/// RULE: a COLLECTION member that broke its `@length` is stated with NO value —
/// `Value at '<path>' failed to satisfy constraint: <requirement>` — while a SCALAR
/// member keeps the value it submitted.
#[test]
fn a_collection_length_clause_states_no_value_and_a_scalar_one_does() {
    // (case, path, the broken bound, the echo the validating walk rendered, the clause
    // the refusal must state). The echoes are the framework's own: `<n> items` for a
    // list, `<n> entries` for a map, and the caller's own bytes for a string.
    let rows: [(&str, &str, ViolationKind, &str, &str); 8] = [
        (
            "a list one element over its maximum",
            "queries",
            ViolationKind::MaxLength(1),
            "2 items",
            "Value at 'queries' failed to satisfy constraint: Member must have length less \
                 than or equal to 1",
        ),
        (
            "a list far over a much larger maximum",
            "sources",
            ViolationKind::MaxLength(1000),
            "4096 items",
            "Value at 'sources' failed to satisfy constraint: Member must have length less \
                 than or equal to 1000",
        ),
        (
            "an empty list under its minimum",
            "sources",
            ViolationKind::MinLength(1),
            "0 items",
            "Value at 'sources' failed to satisfy constraint: Member must have length \
                 greater than or equal to 1",
        ),
        (
            "a nested list, reported under its element path",
            "entries.1.member.values",
            ViolationKind::MaxLength(5),
            "6 items",
            "Value at 'entries.1.member.values' failed to satisfy constraint: Member must \
                 have length less than or equal to 5",
        ),
        (
            "a map over its maximum",
            "tags",
            ViolationKind::MaxLength(200),
            "201 entries",
            "Value at 'tags' failed to satisfy constraint: Member must have length less than \
                 or equal to 200",
        ),
        (
            "an empty map under its minimum",
            "tags",
            ViolationKind::MinLength(1),
            "0 entries",
            "Value at 'tags' failed to satisfy constraint: Member must have length greater \
                 than or equal to 1",
        ),
        (
            "a string over its maximum keeps the value it submitted",
            "name",
            ViolationKind::MaxLength(3),
            "abcd",
            "Value 'abcd' at 'name' failed to satisfy constraint: Member must have length \
                 less than or equal to 3",
        ),
        (
            "an empty string under its minimum keeps the value it submitted",
            "nextToken",
            ViolationKind::MinLength(1),
            "",
            "Value '' at 'nextToken' failed to satisfy constraint: Member must have length \
                 greater than or equal to 1",
        ),
    ];

    for (case, path, kind, stored, clause) in rows {
        let refusal = Refusal::Invalid(vec![violation(path, kind, stored)]);
        for (entry_point, stated) in [
            ("the default rendering", aws_validation_refusal(&refusal)),
            (
                "the grouping rendering",
                aws_validation_refusal_with(&refusal, unanchored_grouping_alternation),
            ),
        ] {
            let stated = stated.expect("a constraint refusal is stated");
            assert_eq!(
                stated.code, "ValidationException",
                "case {case:?} under {entry_point}: expected the JSON protocols' refusal \
                     code, got {:?}",
                stated.code
            );
            let expected = format!("1 validation error detected: {clause}");
            assert_eq!(
                stated.message, expected,
                "case {case:?} under {entry_point}: expected {expected:?}, got {:?}",
                stated.message
            );
        }
    }
}

/// RULE, over a refusal carrying SEVERAL clauses: each clause is stated by its own
/// shape's rule — the collection's without a value, the scalars' with one — inside the
/// framework's counting envelope.
#[test]
fn an_envelope_states_each_clause_by_its_own_shapes_rule() {
    let refusal = Refusal::Invalid(vec![
        violation("queries", ViolationKind::MaxLength(1), "2 items"),
        violation("tags", ViolationKind::MinLength(1), "0 entries"),
        violation("maxResults", ViolationKind::MinValue("1".to_owned()), "0"),
    ]);
    let stated = aws_validation_refusal(&refusal).expect("a constraint refusal is stated");
    let expected = "3 validation errors detected: Value at 'queries' failed to satisfy \
                        constraint: Member must have length less than or equal to 1; Value at \
                        'tags' failed to satisfy constraint: Member must have length greater \
                        than or equal to 1; Value '0' at 'maxResults' failed to satisfy \
                        constraint: Member must have value greater than or equal to 1";
    assert_eq!(
        stated.message, expected,
        "expected {expected:?}, got {:?}",
        stated.message
    );
}

/// RULE: only a `@length` violation of a collection loses its value — a collection's
/// OTHER constraint classes, and a member whose value the walk could not render,
/// keep the framework's clause.
#[test]
fn nothing_but_a_collection_length_clause_loses_its_value() {
    // (case, the violation, the clause the refusal must state)
    let rows: [(&str, Violation, &str); 3] = [
        (
            "a list with a repeated element",
            violation("values", ViolationKind::UniqueItems, "duplicate"),
            "Value 'duplicate' at 'values' failed to satisfy constraint: Member must have \
                 unique values",
        ),
        (
            "an absent required member",
            Violation {
                path: "queries".to_owned(),
                kind: ViolationKind::MissingRequiredMember,
                value: None,
                sensitive: false,
            },
            "Value null at 'queries' failed to satisfy constraint: Member must not be null",
        ),
        (
            "an absent member carrying a length bound",
            Violation {
                path: "sources".to_owned(),
                kind: ViolationKind::MinLength(1),
                value: None,
                sensitive: false,
            },
            "Value null at 'sources' failed to satisfy constraint: Member must have length \
                 greater than or equal to 1",
        ),
    ];

    for (case, violation, clause) in rows {
        let stated = aws_validation_refusal(&Refusal::Invalid(vec![violation]))
            .expect("a constraint refusal is stated");
        let expected = format!("1 validation error detected: {clause}");
        assert_eq!(
            stated.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            stated.message
        );
    }
}

/// RULE: a member the caller WITHHOLDS the value of is stated with no value half at
/// all, whichever half the framework wrote and whatever the constraint was — and the
/// members it does not withhold keep theirs, in the same envelope.
#[test]
fn a_withheld_members_clause_states_no_value() {
    // (case, the violation, the clause the refusal must state for the withheld member)
    let rows: [(&str, Violation, &str); 4] = [
        (
            "a withheld member that was absent",
            Violation {
                path: "secret".to_owned(),
                kind: ViolationKind::MissingRequiredMember,
                value: None,
                sensitive: false,
            },
            "Value at 'secret' failed to satisfy constraint: Member must not be null",
        ),
        (
            "a withheld member shorter than its minimum",
            violation("secret", ViolationKind::MinLength(4), "ab"),
            "Value at 'secret' failed to satisfy constraint: Member must have length \
                 greater than or equal to 4",
        ),
        (
            "a withheld member longer than its maximum",
            violation("secret", ViolationKind::MaxLength(8), "abcdefghij"),
            "Value at 'secret' failed to satisfy constraint: Member must have length less \
                 than or equal to 8",
        ),
        (
            "a withheld member outside its pattern",
            violation(
                "secret",
                ViolationKind::Pattern("^[a-z]+$".to_owned()),
                "A B",
            ),
            "Value at 'secret' failed to satisfy constraint: Member must satisfy regular \
                 expression pattern: [a-z]+",
        ),
    ];

    for (case, offending, clause) in rows {
        let refusal = Refusal::Invalid(vec![offending]);
        let stated = aws_validation_refusal_withholding(&refusal, |path| path == "secret")
            .expect("a constraint refusal is stated");
        let expected = format!("1 validation error detected: {clause}");
        assert_eq!(
            stated.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            stated.message
        );
        // The same refusal, with nothing withheld, keeps the framework's value half:
        // the suppression is the caller's decision and nothing else about the clause.
        let kept = aws_validation_refusal(&refusal).expect("a constraint refusal is stated");
        assert_ne!(
            kept.message, expected,
            "case {case:?}: withholding nothing must keep the value half, got {:?}",
            kept.message
        );
    }

    // One envelope over both kinds of member: only the withheld one loses its value.
    let refusal = Refusal::Invalid(vec![
        violation("secret", ViolationKind::MinLength(4), "ab"),
        violation("name", ViolationKind::MinLength(2), "a"),
    ]);
    let stated = aws_validation_refusal_withholding(&refusal, |path| path == "secret")
        .expect("a constraint refusal is stated");
    let expected = "2 validation errors detected: Value at 'secret' failed to satisfy \
                        constraint: Member must have length greater than or equal to 4; Value \
                        'a' at 'name' failed to satisfy constraint: Member must have length \
                        greater than or equal to 2";
    assert_eq!(
        stated.message, expected,
        "expected {expected:?}, got {:?}",
        stated.message
    );
}

/// RULE: the value half is dropped for a whole CONSTRAINT CLASS when the caller decides
/// withholding from the violation — here the `@pattern` class — and every other class of
/// the same refusal, and the same member, keeps the framework's value half.
#[test]
fn a_withheld_class_states_no_value_for_that_class_alone() {
    // The decision a service whose recordings state a pattern requirement over the
    // expression alone passes: the CLASS, not the member.
    let withholds = |violation: &Violation| matches!(violation.kind, ViolationKind::Pattern(_));
    // (case, the violations, the message stated)
    let rows: [(&str, Vec<Violation>, &str); 3] = [
        (
            "one member outside its pattern",
            vec![violation(
                "name",
                ViolationKind::Pattern("^[a-z]+$".to_owned()),
                "A B",
            )],
            "1 validation error detected: Value at 'name' failed to satisfy constraint: \
                 Member must satisfy regular expression pattern: [a-z]+",
        ),
        (
            "another class keeps its value half",
            vec![violation("name", ViolationKind::MinLength(4), "ab")],
            "1 validation error detected: Value 'ab' at 'name' failed to satisfy \
                 constraint: Member must have length greater than or equal to 4",
        ),
        (
            "one member breaking both classes",
            vec![
                violation("name", ViolationKind::MinLength(4), "A B"),
                violation("name", ViolationKind::Pattern("^[a-z]+$".to_owned()), "A B"),
            ],
            "2 validation errors detected: Value 'A B' at 'name' failed to satisfy \
                 constraint: Member must have length greater than or equal to 4; Value at \
                 'name' failed to satisfy constraint: Member must satisfy regular expression \
                 pattern: [a-z]+",
        ),
    ];

    for (case, violations, expected) in rows {
        let refusal = Refusal::Invalid(violations);
        let stated = aws_validation_refusal_withholding_violations(&refusal, withholds)
            .expect("a constraint refusal is stated");
        assert_eq!(
            stated.code, "ValidationException",
            "case {case:?}: unexpected code, got {:?}",
            stated.code
        );
        assert_eq!(
            stated.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            stated.message
        );
    }

    for (case, refusal) in [
        ("an unauthenticated caller", Refusal::Unauthenticated),
        ("no violation at all", Refusal::Invalid(Vec::new())),
    ] {
        assert!(
            aws_validation_refusal_withholding_violations(&refusal, withholds).is_none(),
            "case {case:?}: expected the framework's own wording"
        );
    }
}

/// RULE: the entry point that takes BOTH choices applies both — the caller's
/// `@pattern` rendering and its withholding — over the one envelope every other entry
/// point here renders.
///
/// The rows differ in which of the two choices each clause exercises: a withheld
/// member outside its pattern loses its value half AND keeps the expression as the
/// caller quotes it, while a member neither choice touches keeps both halves.
#[test]
fn both_choices_apply_over_the_one_envelope() {
    // The rendering a service whose recordings quote the model's expression verbatim
    // passes, anchors included.
    let as_written = |pattern: &str| pattern.to_owned();
    // (case, the violations, the message stated)
    let rows: [(&str, Vec<Violation>, &str); 3] = [
        (
            "a withheld member outside its pattern",
            vec![violation(
                "secret",
                ViolationKind::Pattern("^[a-z]+$".to_owned()),
                "A B",
            )],
            "1 validation error detected: Value at 'secret' failed to satisfy constraint: \
                 Member must satisfy regular expression pattern: ^[a-z]+$",
        ),
        (
            "a member neither choice touches",
            vec![violation(
                "name",
                ViolationKind::Pattern("^[a-z]+$".to_owned()),
                "A B",
            )],
            "1 validation error detected: Value 'A B' at 'name' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: ^[a-z]+$",
        ),
        (
            "both in one envelope",
            vec![
                violation("secret", ViolationKind::MinLength(4), "ab"),
                violation(
                    "name",
                    ViolationKind::Pattern("^[a-z]+$".to_owned()),
                    "A B",
                ),
            ],
            "2 validation errors detected: Value at 'secret' failed to satisfy constraint: \
                 Member must have length greater than or equal to 4; Value 'A B' at 'name' \
                 failed to satisfy constraint: Member must satisfy regular expression pattern: \
                 ^[a-z]+$",
        ),
    ];

    for (case, violations, expected) in rows {
        let stated = aws_validation_refusal_withholding_with(
            &Refusal::Invalid(violations),
            as_written,
            |path| path == "secret",
        )
        .expect("a constraint refusal is stated");
        assert_eq!(
            stated.code, "ValidationException",
            "case {case:?}: expected the JSON protocols' own refusal code, got {:?}",
            stated.code
        );
        assert_eq!(
            stated.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            stated.message
        );
    }
}

#[test]
fn a_pattern_requirement_is_quoted_by_the_one_renderer_this_crate_owns() {
    // Each row is (case, the model's pattern, the expression the clause must state) —
    // exactly what `crate::validation::unanchored` renders, which is the single
    // implementation of that rule and is table-tested in its own module. These rows
    // only pin that this restatement goes THROUGH it: an outer pair is dropped, and
    // anything else (a lone anchor, an alternation's own interior anchors) stays
    // verbatim.
    let rows: [(&str, &str, &str); 5] = [
        (
            "a wrapping pair",
            r"^[a-zA-Z0-9]([-_]*[a-zA-Z0-9]){0,63}$",
            r"[a-zA-Z0-9]([-_]*[a-zA-Z0-9]){0,63}",
        ),
        ("a leading anchor only", r"^arn:aws.*", r"^arn:aws.*"),
        ("a trailing anchor only", r"[0-9]{12}$", r"[0-9]{12}$"),
        (
            "an alternation whose branches carry the anchors",
            r"(^a$)|(^b$)",
            r"(^a$)|(^b$)",
        ),
        // The row this one previously stated as unchanged: without the parentheses the
        // branches SHARE the outer pair, which the rule drops positionally.
        (
            "an alternation sharing the outer pair",
            r"^a$|^b$",
            r"a$|^b",
        ),
    ];
    for (case, pattern, expected) in rows {
        let refusal = Refusal::Invalid(vec![violation(
            "name",
            ViolationKind::Pattern(pattern.to_owned()),
            "x",
        )]);
        let stated = aws_validation_refusal(&refusal).expect("a constraint refusal is stated");
        let reported = stated
            .message
            .rsplit("regular expression pattern: ")
            .next()
            .unwrap_or_default();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected {pattern:?} to be stated as {expected:?}, got \
                 {reported:?}"
        );
    }
}

#[test]
fn a_requirement_that_is_not_a_pattern_keeps_the_frameworks_wording() {
    let refusal = Refusal::Invalid(vec![violation(
        "maxResults",
        ViolationKind::MaxValue("100".to_owned()),
        "1000",
    )]);
    let stated = aws_validation_refusal(&refusal).expect("a constraint refusal is stated");
    assert!(
        stated.message.contains("at 'maxResults'")
            && stated
                .message
                .contains("Member must have value less than or equal to 100")
            && !stated.message.contains("regular expression pattern"),
        "expected the framework's own numeric-bound requirement, got {:?}",
        stated.message
    );
}

/// RULE: the chosen rendering is the ONLY thing that differs between the two entry
/// points — same code, same envelope, same clause around a differently quoted
/// expression — and a caller that passes the grouping rendering gets it.
#[test]
fn the_chosen_pattern_rendering_is_the_only_difference_between_the_two_entry_points() {
    // (case, the model's pattern, what the default states, what the grouping rendering
    // states). The expressions are `crate::validation`'s own table rows: a wrapping
    // pair, and a pair the branches of a top-level alternation share.
    let rows: [(&str, &str, &str, &str); 3] = [
        (
            "a wrapping pair, where the two renderings agree",
            r"^[0-9]{12}$",
            r"[0-9]{12}",
            r"[0-9]{12}",
        ),
        (
            "a top-level alternation of two groups",
            r"^(arn:[^:]+:x)|([a-f0-9]{8})$",
            r"(arn:[^:]+:x)|([a-f0-9]{8})",
            r"((arn:[^:]+:x)|([a-f0-9]{8}))",
        ),
        (
            "a bare top-level alternation",
            r"^a|b$",
            r"a|b",
            r"(a|b)",
        ),
    ];
    for (case, pattern, plain, grouped) in rows {
        let refusal = Refusal::Invalid(vec![violation(
            "name",
            ViolationKind::Pattern(pattern.to_owned()),
            "x",
        )]);
        for (rendering, expected, stated) in [
            ("the default", plain, aws_validation_refusal(&refusal)),
            (
                "the grouping rendering",
                grouped,
                aws_validation_refusal_with(&refusal, unanchored_grouping_alternation),
            ),
        ] {
            let stated = stated.expect("a constraint refusal is stated");
            assert_eq!(
                stated.code, "ValidationException",
                "case {case:?} under {rendering}: expected the JSON protocols' refusal \
                     code, got {:?}",
                stated.code
            );
            let one = format!(
                "1 validation error detected: Value 'x' at 'name' failed to satisfy \
                     constraint: Member must satisfy regular expression pattern: {expected}"
            );
            assert_eq!(
                stated.message, one,
                "case {case:?} under {rendering}: expected {one:?}, got {:?}",
                stated.message
            );
        }
    }
}

#[test]
fn a_refusal_that_is_not_a_constraint_keeps_the_frameworks_wording() {
    assert!(
        aws_validation_refusal(&Refusal::Unauthenticated).is_none(),
        "expected an unauthenticated caller to keep the framework's 403 wording"
    );
    assert!(
        aws_validation_refusal(&Refusal::Invalid(Vec::new())).is_none(),
        "expected no violations to state nothing"
    );
    assert!(
        aws_validation_refusal_with(&Refusal::Unauthenticated, unanchored_grouping_alternation)
            .is_none(),
        "expected the chosen rendering not to change which refusals are stated"
    );
}

/// RULE: the two string findings state the value the caller submitted as it was
/// submitted — the expression and the string for a pattern, the string and both
/// lengths for a maximum — with nothing of the member or the envelope around them.
///
/// The rows differ along what the sentences generalise over: the form of the
/// expression, and the value's length, charset and content (including one carrying the
/// quotes and braces the sentence itself uses).
#[test]
fn the_string_findings_state_the_submitted_value_and_the_schemas_own_bound() {
    // (case, the expression, the value, the finding expected)
    let patterns: [(&str, &str, &str, &str); 3] = [
        (
            "an anchored expression",
            r"^[\.\-_A-Za-z0-9]+$",
            "bad@name",
            r#"ECMA 262 regex "^[\.\-_A-Za-z0-9]+$" does not match input string "bad@name""#,
        ),
        (
            "an alternation",
            r"^smk://host:[0-9]{1,5}|arn:.+$",
            "https://host/queue",
            r#"ECMA 262 regex "^smk://host:[0-9]{1,5}|arn:.+$" does not match input string "https://host/queue""#,
        ),
        (
            "a value carrying the sentence's own punctuation",
            r"^[a-z]+$",
            r#"{"a": "b"}"#,
            r#"ECMA 262 regex "^[a-z]+$" does not match input string "{"a": "b"}""#,
        ),
    ];
    for (case, pattern, value, expected) in patterns {
        let actual = pattern_mismatch(pattern, value);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // (case, the value, the length the constraint counted, the maximum)
    let lengths: [(&str, &str, usize, i64); 3] = [
        ("one character past the maximum", "xxx", 3, 2),
        // `@length` counts CHARACTERS, so the length is the one that was checked and
        // not the byte count of the value.
        ("a unicode value", "ééé", 3, 2),
        ("a maximum of zero", "x", 1, 0),
    ];
    for (case, value, length, max) in lengths {
        let expected =
            format!(r#"string "{value}" is too long (length: {length}, maximum allowed: {max})"#);
        let actual = string_too_long(value, length, max);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // The same rows against the MINIMUM bound: (case, the value, the length the
    // constraint counted, the minimum).
    let minimums: [(&str, &str, usize, i64); 3] = [
        ("one character short of the minimum", "x", 1, 2),
        ("the empty string", "", 0, 1),
        ("a unicode value", "é", 1, 2),
    ];
    for (case, value, length, min) in minimums {
        let expected = format!(
            r#"string "{value}" is too short (length: {length}, required minimum: {min})"#
        );
        let actual = string_too_short(value, length, min);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // (case, the type the instance has, the types the schema admits, the finding)
    let types: [(&str, &str, &[&str], &str); 3] = [
        (
            "an array where an object is admitted",
            "array",
            &["object"],
            "instance type (array) does not match any allowed primitive type (allowed: \
                 [\"object\"])",
        ),
        (
            "a number where a string is admitted",
            "integer",
            &["string"],
            "instance type (integer) does not match any allowed primitive type (allowed: \
                 [\"string\"])",
        ),
        (
            "two admitted types",
            "null",
            &["string", "array"],
            "instance type (null) does not match any allowed primitive type (allowed: \
                 [\"string\",\"array\"])",
        ),
    ];
    for (case, found, allowed, expected) in types {
        let actual = instance_type_mismatch(found, allowed);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }

    // (case, the elements the instance carries, the minimum the schema declares)
    let arrays: [(&str, usize, i64); 2] = [
        ("an empty array where one element is required", 0, 1),
        ("one element short of the minimum", 2, 3),
    ];
    for (case, found, min) in arrays {
        let expected = format!(
            "array is too short: must have at least {min} elements but instance has {found} \
                 elements"
        );
        let actual = array_too_short(found, min);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: the pattern report lists one finding per member outside its `@pattern`,
/// inside ONE pair of brackets and in the order the walk found them, and declines a
/// refusal holding any other constraint class.
///
/// The rows span what the report generalises over: how many members broke a pattern,
/// the expressions and values they carried, a withheld (`@sensitive`) value, the other
/// constraint classes, a mixed refusal, and the empty one.
#[test]
fn the_pattern_report_brackets_one_finding_per_member_outside_its_pattern() {
    let one = violation(
        "name",
        ViolationKind::Pattern(r"^[A-Za-z0-9]+$".to_owned()),
        "bad name",
    );
    let another = violation(
        "clientToken",
        ViolationKind::Pattern(r"^[A-Za-z0-9_.-]{0,63}$".to_owned()),
        "bad token",
    );
    let withheld = Violation {
        value: None,
        sensitive: true,
        ..one.clone()
    };

    // (case, the violations, the report expected — `None` keeps the framework's)
    let rows: [(&str, Vec<Violation>, Option<String>); 7] = [
        (
            "one member outside its pattern",
            vec![one.clone()],
            Some(
                r#"[ECMA 262 regex "^[A-Za-z0-9]+$" does not match input string "bad name"]"#
                    .to_owned(),
            ),
        ),
        (
            "two members, in the order the walk found them",
            vec![one.clone(), another.clone()],
            Some(
                r#"[ECMA 262 regex "^[A-Za-z0-9]+$" does not match input string "bad name", ECMA 262 regex "^[A-Za-z0-9_.-]{0,63}$" does not match input string "bad token"]"#
                    .to_owned(),
            ),
        ),
        (
            "the same two the other way round",
            vec![another.clone(), one.clone()],
            Some(
                r#"[ECMA 262 regex "^[A-Za-z0-9_.-]{0,63}$" does not match input string "bad token", ECMA 262 regex "^[A-Za-z0-9]+$" does not match input string "bad name"]"#
                    .to_owned(),
            ),
        ),
        (
            "a withheld value states the expression alone",
            vec![withheld],
            Some(
                r#"[ECMA 262 regex "^[A-Za-z0-9]+$" does not match input string ""]"#
                    .to_owned(),
            ),
        ),
        (
            "another constraint class on its own",
            vec![violation("name", ViolationKind::MinLength(2), "a")],
            None,
        ),
        (
            "a pattern mixed with another class",
            vec![violation("name", ViolationKind::MinLength(2), "a"), one],
            None,
        ),
        ("no violation at all", Vec::new(), None),
    ];
    for (case, violations, expected) in rows {
        let actual = pattern_constraint_report(&violations);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: the enumerated-set finding states the value the caller submitted and every
/// value the schema admits, in the order they were declared, with nothing of the member
/// or the envelope around them.
///
/// The rows differ along what the sentence generalises over: how many values the set
/// holds, their order, and the form of the value that missed it (another spelling, a
/// different case, the empty string).
#[test]
fn the_enumerated_set_finding_states_the_submitted_value_and_every_admitted_one() {
    // (case, the value, the values the schema admits, the finding expected)
    let rows: [(&str, &str, &[&str], &str); 5] = [
        (
            "a value of no admitted spelling",
            "NOTAVALIDTYPE",
            &["IPV4", "DUALSTACK"],
            r#"instance value ("NOTAVALIDTYPE") not found in enum (possible values: ["IPV4","DUALSTACK"])"#,
        ),
        (
            "an admitted value in another case",
            "ipv4",
            &["IPV4", "DUALSTACK"],
            r#"instance value ("ipv4") not found in enum (possible values: ["IPV4","DUALSTACK"])"#,
        ),
        (
            "a set of three, in its declared order",
            "MAYBE",
            &["ATLEAST", "AND", "OR"],
            r#"instance value ("MAYBE") not found in enum (possible values: ["ATLEAST","AND","OR"])"#,
        ),
        (
            "a set of one",
            "ARCHIVE",
            &["EXPIRE"],
            r#"instance value ("ARCHIVE") not found in enum (possible values: ["EXPIRE"])"#,
        ),
        (
            "the empty string",
            "",
            &["IPV4", "DUALSTACK"],
            r#"instance value ("") not found in enum (possible values: ["IPV4","DUALSTACK"])"#,
        ),
    ];
    for (case, value, permitted, expected) in rows {
        let actual = enum_value_not_found(value, permitted);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: a value set a service publishes an order of its own for is stated in that
/// order wherever it is reported — restated on the violation and restated inside an
/// already-worded sentence alike — while every other set keeps the order it arrived in.
///
/// The rows differ along what the statement generalises over: the order the declared
/// set is presented in, whether the service's half lists every declared value, which
/// of several published enums the set belongs to, and a set with no row at all.
#[test]
fn a_published_value_set_is_stated_in_the_services_own_order() {
    // Two published sets: one listing the declared values in the service's own order,
    // one listing FEWER values than the model declares.
    const REORDERED_DECLARED: [&str; 3] = ["custom", "managed", "shared"];
    const REORDERED_STATED: [&str; 3] = ["managed", "shared", "custom"];
    const LAGGING_DECLARED: [&str; 3] = ["ssml", "text", "markdown"];
    const LAGGING_STATED: [&str; 2] = ["text", "ssml"];
    const PUBLISHED: &StatedEnumValueSets<'static> = &[
        (&REORDERED_DECLARED, &REORDERED_STATED),
        (&LAGGING_DECLARED, &LAGGING_STATED),
    ];

    /// One row: the case, the set as it was presented, and the values stated for it.
    type Row = (&'static str, &'static [&'static str], Option<&'static [&'static str]>);

    let rows: [Row; 6] = [
        (
            "a published set, in declared order",
            &REORDERED_DECLARED,
            Some(&REORDERED_STATED),
        ),
        (
            "the same set, presented in another order",
            &["shared", "custom", "managed"],
            Some(&REORDERED_STATED),
        ),
        (
            "a published set the service lists fewer values of",
            &LAGGING_DECLARED,
            Some(&LAGGING_STATED),
        ),
        ("a set with no row", &["IPV4", "DUALSTACK"], None),
        (
            "a published set missing one value is another set",
            &["custom", "managed"],
            None,
        ),
        ("no values at all", &[], None),
    ];
    for (case, presented, stated) in rows {
        let declared: Vec<String> = presented.iter().map(|v| (*v).to_owned()).collect();
        let found = stated_enum_value_set(&declared, PUBLISHED);
        assert_eq!(
            found, stated,
            "case {case:?}: expected {stated:?}, got {found:?}"
        );

        // On the violation: only the values move, and the clause is the framework's.
        let reported = violation("policyType", ViolationKind::EnumValue(declared), "nope");
        let restated = in_stated_enum_order(&reported, PUBLISHED);
        let expected = match stated {
            Some(stated) => ViolationKind::EnumValue(
                stated.iter().map(|v| (*v).to_owned()).collect(),
            ),
            None => reported.kind.clone(),
        };
        assert_eq!(
            restated.kind, expected,
            "case {case:?}: wrong value set on the violation, got {:?}",
            restated.kind
        );
        assert_eq!(
            (restated.path.as_str(), restated.value.as_deref()),
            ("policyType", Some("nope")),
            "case {case:?}: nothing but the value set may move"
        );
    }

    // Two sets in one refusal, each stated on its own terms, and every other
    // violation kind left alone.
    let reported = [
        violation(
            "policyType",
            ViolationKind::EnumValue(
                REORDERED_DECLARED.iter().map(|v| (*v).to_owned()).collect(),
            ),
            "nope",
        ),
        violation(
            "addressType",
            ViolationKind::EnumValue(vec!["IPV4".to_owned(), "DUALSTACK".to_owned()]),
            "other",
        ),
        violation("name", ViolationKind::MinLength(1), ""),
    ];
    let stated: Vec<String> = reported
        .iter()
        .map(|reported| in_stated_enum_order(reported, PUBLISHED).message())
        .collect();
    let expected: Vec<String> = [
        violation(
            "policyType",
            ViolationKind::EnumValue(
                REORDERED_STATED.iter().map(|v| (*v).to_owned()).collect(),
            ),
            "nope",
        ),
        violation(
            "addressType",
            ViolationKind::EnumValue(vec!["IPV4".to_owned(), "DUALSTACK".to_owned()]),
            "other",
        ),
        violation("name", ViolationKind::MinLength(1), ""),
    ]
    .iter()
    .map(Violation::message)
    .collect();
    assert_eq!(
        stated, expected,
        "each clause must state its own enum's set, got {stated:?}"
    );
}

/// RULE: a front door that holds an enumerated type's admissible values in a hash
/// table keyed on each value's own text states them in the order that table is walked
/// — ascending bucket, a shared bucket read from the head each value was pushed onto —
/// which belongs to the TYPE and so does not depend on the order the values reached
/// the clause in, nor on the member, operation or depth that carried the bad value.
#[test]
fn a_hashed_value_set_is_stated_in_the_order_its_table_is_walked() {
    // (case, the values as declared, the order the table is walked in). The first row
    // is a set a refusal is known to state: `ProcessorType` of
    // `com.amazonaws.firehose` (`smithy_query(query="shape", shape="ProcessorType")`),
    // whose six values fall in six distinct buckets.
    let rows: &[(&str, &[&str], &[&str])] = &[
        (
            "six values in six buckets",
            &[
                "RecordDeAggregation",
                "Decompression",
                "CloudWatchLogProcessing",
                "Lambda",
                "MetadataExtraction",
                "AppendDelimiterToRecord",
            ],
            &[
                "Decompression",
                "Lambda",
                "RecordDeAggregation",
                "MetadataExtraction",
                "AppendDelimiterToRecord",
                "CloudWatchLogProcessing",
            ],
        ),
        // Two values of ONE bucket: the chain is read from its head, so the later of
        // the two is stated first. This row is a set a recorded refusal shows a
        // collision in: `com.amazonaws.acm-pca#ValidityPeriodType`, where `ABSOLUTE`
        // and `DAYS` share a bucket and the later-declared `DAYS` is stated first.
        (
            "a declared set with a collision",
            &["END_DATE", "ABSOLUTE", "DAYS", "MONTHS", "YEARS"],
            &["END_DATE", "MONTHS", "YEARS", "DAYS", "ABSOLUTE"],
        ),
        // Two values of ONE bucket: the chain is read from its head, so the later of
        // the two is stated first. `RoleArn` and `Delimiter` are both values of
        // `com.amazonaws.firehose#ProcessorParameterName` and their hashes agree in
        // the low bits.
        (
            "two values sharing a bucket",
            &["RoleArn", "Delimiter"],
            &["Delimiter", "RoleArn"],
        ),
        (
            "the same two, declared the other way round",
            &["Delimiter", "RoleArn"],
            &["RoleArn", "Delimiter"],
        ),
        ("one value", &["GZIP"], &["GZIP"]),
        ("no values at all", &[], &[]),
    ];

    assert_eq!(
        enum_value_bucket("RoleArn"),
        enum_value_bucket("Delimiter"),
        "the collision rows need two values of ONE bucket, got {} and {}",
        enum_value_bucket("RoleArn"),
        enum_value_bucket("Delimiter")
    );

    for (case, declared, expected) in rows {
        let actual = hashed_enum_order(declared);
        assert_eq!(
            actual,
            expected.to_vec(),
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );

        // A set is RE-ORDERED, never changed.
        let mut sorted_actual = actual.clone();
        sorted_actual.sort_unstable();
        let mut sorted_declared = declared.to_vec();
        sorted_declared.sort_unstable();
        assert_eq!(
            sorted_actual, sorted_declared,
            "case {case:?}: the stated set is the declared one re-ordered, got {actual:?}"
        );

        // On the violation: only the values move, and the clause is the framework's.
        let values: Vec<String> = declared.iter().map(|v| (*v).to_owned()).collect();
        let reported = violation("processorType", ViolationKind::EnumValue(values), "nope");
        let restated = in_hashed_enum_order(&reported);
        assert_eq!(
            restated.kind,
            ViolationKind::EnumValue(
                expected.iter().map(|v| (*v).to_owned()).collect()
            ),
            "case {case:?}: wrong value set on the violation, got {:?}",
            restated.kind
        );
        assert_eq!(
            (restated.path.as_str(), restated.value.as_deref()),
            ("processorType", Some("nope")),
            "case {case:?}: nothing but the value set may move"
        );
    }

    // Every other violation kind is returned unchanged.
    let other = violation("name", ViolationKind::MinLength(1), "");
    assert_eq!(
        in_hashed_enum_order(&other).message(),
        other.message(),
        "a violation that is not an enum value set must be left alone"
    );
}

/// RULE: a MAP member over its `@length` maximum is stated as the schema layer's
/// property-count finding, built from the entry count the request carried and the
/// maximum the model declares — and nothing else is read as one.
#[test]
fn a_map_over_its_length_maximum_is_stated_as_a_property_count_finding() {
    // (case, the stored echo the walk rendered, the `@length` maximum, the whole
    // message expected, or `None` to keep the per-member envelope). The echoes are
    // the framework's own renderings: `<n> entries` for a map, `<n> items` for a
    // list, and the caller's own bytes for a string.
    let rows: [(&str, &str, i64, Option<&str>); 7] = [
        (
            "one entry past the maximum",
            "201 entries",
            200,
            Some("[object has too many properties (found 201 but schema requires at most 200)]"),
        ),
        (
            "far past a much smaller maximum",
            "4096 entries",
            50,
            Some("[object has too many properties (found 4096 but schema requires at most 50)]"),
        ),
        (
            "one entry past a maximum of zero",
            "1 entries",
            0,
            Some("[object has too many properties (found 1 but schema requires at most 0)]"),
        ),
        ("a list, not an object", "7 items", 5, None),
        ("a string the caller sent", "entries", 3, None),
        ("a string that only looks like a count", "lots entries", 3, None),
        // The accepted collision `map_entry_count` documents: a string whose value
        // IS the map rendering cannot be told apart from a map here, so it is stated
        // as a property-count finding. No emulated member's `@length` maximum is low
        // enough for a request to reach it.
        (
            "a string whose own value is the map rendering",
            "7 entries",
            3,
            Some("[object has too many properties (found 7 but schema requires at most 3)]"),
        ),
    ];

    for (case, stored, max, expected) in rows {
        let refusal = Refusal::Invalid(vec![violation(
            "tags",
            ViolationKind::MaxLength(max),
            stored,
        )]);
        let stated = property_count_refusal(&refusal);
        match expected {
            Some(message) => {
                let stated = stated
                    .unwrap_or_else(|| panic!("case {case:?}: expected {message:?}, got none"));
                assert_eq!(
                    stated.code, "ValidationException",
                    "case {case:?}: expected the JSON protocols' refusal code, got {:?}",
                    stated.code
                );
                assert_eq!(
                    stated.message, message,
                    "case {case:?}: expected {message:?}, got {:?}",
                    stated.message
                );
            }
            None => assert!(
                stated.is_none(),
                "case {case:?}: expected the per-member envelope to stand, got {stated:?}"
            ),
        }
    }
}

/// RULE: only a length MAXIMUM on a map is that finding — a map under a `@length`
/// MINIMUM, and a refusal that is no constraint failure at all, are not.
#[test]
fn nothing_but_a_map_over_its_maximum_is_a_property_count_finding() {
    assert!(
        property_count_refusal(&Refusal::Invalid(vec![violation(
            "tags",
            ViolationKind::MinLength(1),
            "0 entries",
        )]))
        .is_none(),
        "expected a map UNDER its minimum to keep the per-member envelope"
    );
    assert!(
        property_count_refusal(&Refusal::Unauthenticated).is_none(),
        "expected an unauthenticated caller to keep the framework's 403 wording"
    );
    assert!(
        property_count_refusal(&Refusal::Invalid(Vec::new())).is_none(),
        "expected no violations to state nothing"
    );
}

// A collection member carrying its element shape's own constraints, written the way
// codegen writes one: the element's `@length`/`@pattern` live in an
// `ElementConstraintsTrait` wrapper on the COLLECTION member's schema, which also
// carries the collection's own `@length` over the element count.
static ELEMENT_TRAITS: LazyLock<TraitMap> = LazyLock::new(|| {
    let mut traits = TraitMap::new();
    traits.insert(Box::new(LengthTrait::new(Some(1), Some(128))));
    traits.insert(Box::new(PatternTrait::new(r"^[0-9]+$")));
    traits
});
static MEMBER_TRAITS: LazyLock<TraitMap> = LazyLock::new(|| {
    let mut traits = TraitMap::new();
    traits.insert(Box::new(LengthTrait::new(Some(1), Some(1000))));
    traits.insert(Box::new(ElementConstraintsTrait::new(&ELEMENT_TRAITS)));
    traits
});
static COLLECTION_MEMBER: Schema = Schema::new_member(
    ShapeId::from_static("test#Input$Numbers", "test", "Numbers"),
    ShapeType::List,
    "Numbers",
    0,
)
.with_traits(&MEMBER_TRAITS);
static SCALAR_MEMBER: Schema = Schema::new_member(
    ShapeId::from_static("test#Input$Name", "test", "Name"),
    ShapeType::String,
    "Name",
    1,
);
static INPUT: Schema = Schema::new_struct(
    ShapeId::from_static("test#Input", "test", "Input"),
    ShapeType::Structure,
    &[&COLLECTION_MEMBER, &SCALAR_MEMBER],
);

/// The element shape's whole set, as the clause nests it.
const ELEMENT_SET: &str = "Member must satisfy constraint: [Member must have length less \
                               than or equal to 128, Member must have length greater than or \
                               equal to 1, Member must satisfy regular expression pattern: \
                               ^[0-9]+$]";

/// RULE: a constraint broken by a collection's ELEMENTS is stated once at the
/// collection member — no element position, no `member` step and no value — with the
/// element shape's whole declared set nested inside `Member must satisfy constraint:
/// [ … ]`, whichever of those constraints the request actually broke and however many
/// elements broke them.
#[test]
fn an_element_constraint_is_stated_at_the_collection_member() {
    // (case, the violations one request produced, the message expected)
    let rows: Vec<(&str, Vec<Violation>, String)> = vec![
        (
            "one element outside the element shape's pattern",
            vec![violation(
                "numbers.1.member",
                ViolationKind::Pattern(r"^[0-9]+$".to_owned()),
                "not-a-number",
            )],
            format!(
                "1 validation error detected: Value at 'numbers' failed to satisfy \
                     constraint: {ELEMENT_SET}"
            ),
        ),
        (
            "one element breaking a bound the set also declares",
            vec![violation(
                "numbers.3.member",
                ViolationKind::MinLength(1),
                "",
            )],
            format!(
                "1 validation error detected: Value at 'numbers' failed to satisfy \
                     constraint: {ELEMENT_SET}"
            ),
        ),
        (
            "two elements, each breaking a different one",
            vec![
                violation(
                    "numbers.1.member",
                    ViolationKind::Pattern(r"^[0-9]+$".to_owned()),
                    "x",
                ),
                violation("numbers.2.member", ViolationKind::MaxLength(128), "9999"),
            ],
            format!(
                "1 validation error detected: Value at 'numbers' failed to satisfy \
                     constraint: {ELEMENT_SET}"
            ),
        ),
        (
            // The collection's OWN `@length` is not an element constraint: it keeps
            // its own clause, with the value half a collection has no rendering for
            // dropped.
            "the collection's own length, beside an element's",
            vec![
                violation("numbers", ViolationKind::MaxLength(1000), "1001 items"),
                violation(
                    "numbers.9.member",
                    ViolationKind::Pattern(r"^[0-9]+$".to_owned()),
                    "x",
                ),
            ],
            format!(
                "2 validation errors detected: Value at 'numbers' failed to satisfy \
                     constraint: Member must have length less than or equal to 1000; Value at \
                     'numbers' failed to satisfy constraint: {ELEMENT_SET}"
            ),
        ),
        (
            // A member the schemas declare no element constraints for keeps the
            // framework's own clause, path and echo.
            "a scalar member of the same request",
            vec![violation(
                "name",
                ViolationKind::Pattern(r"^[a-z]+$".to_owned()),
                "NOPE",
            )],
            "1 validation error detected: Value 'NOPE' at 'name' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: ^[a-z]+$"
                .to_owned(),
        ),
    ];

    for (case, violations, expected) in rows {
        let stated = aws_validation_refusal_over_elements(
            &Refusal::Invalid(violations),
            &[&INPUT],
            str::to_string,
        )
        .unwrap_or_else(|| panic!("case {case:?}: expected {expected:?}, got none"));
        assert_eq!(
            stated.code, "ValidationException",
            "case {case:?}: expected the JSON protocols' refusal code, got {:?}",
            stated.code
        );
        assert_eq!(
            stated.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            stated.message
        );
    }
}

/// A MAP member carrying its VALUE shape's constraints, written the way codegen writes
/// one: the value shape's `@length` lives in an `ElementConstraintsTrait` wrapper on the
/// MAP member's schema, which is where a map member's element constraints are hung (a
/// map's KEY constraints are not captured there at all).
static MAP_VALUE_TRAITS: LazyLock<TraitMap> = LazyLock::new(|| {
    let mut traits = TraitMap::new();
    traits.insert(Box::new(LengthTrait::new(Some(0), Some(256))));
    traits
});
static MAP_MEMBER_TRAITS: LazyLock<TraitMap> = LazyLock::new(|| {
    let mut traits = TraitMap::new();
    traits.insert(Box::new(ElementConstraintsTrait::new(&MAP_VALUE_TRAITS)));
    traits
});
static MAP_MEMBER: Schema = Schema::new_member(
    ShapeId::from_static("test#MapInput$Tags", "test", "Tags"),
    ShapeType::Map,
    "Tags",
    0,
)
.with_traits(&MAP_MEMBER_TRAITS);
static MAP_INPUT: Schema = Schema::new_struct(
    ShapeId::from_static("test#MapInput", "test", "MapInput"),
    ShapeType::Structure,
    &[&MAP_MEMBER, &COLLECTION_MEMBER, &SCALAR_MEMBER],
);

/// RULE: which clause a violation at `<member>.<segment>.member` earns follows what the
/// MODEL declares that member to be — a LIST's element groups at the member with the
/// element shape's set, a MAP's entry keeps its own clause — and never the text of the
/// middle segment, which for a map is the key the caller chose and may be spelled like a
/// position.
///
/// The rows differ along what the rule generalises over: the kind of member (map, list,
/// one no shape in hand declares), and how the middle segment is spelled (digits only,
/// letters, both mixed, one far longer than any position fits in).
#[test]
fn a_map_entrys_clause_does_not_follow_the_spelling_of_its_key() {
    // (case, the member path a violation names, the clause expected for it)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a map key written in digits",
            "tags.1234567890123456789012345678901234567890.member".to_owned(),
            "Value '1234567890123456789012345678901234567890' at \
             'tags.1234567890123456789012345678901234567890.member' failed to satisfy \
             constraint: Member must have length less than or equal to 128"
                .to_owned(),
        ),
        (
            "a map key written in letters",
            "tags.abcdef.member".to_owned(),
            "Value 'abcdef' at 'tags.abcdef.member' failed to satisfy constraint: Member \
             must have length less than or equal to 128"
                .to_owned(),
        ),
        (
            "a map key mixing digits and letters",
            "tags.12ab34.member".to_owned(),
            "Value '12ab34' at 'tags.12ab34.member' failed to satisfy constraint: Member \
             must have length less than or equal to 128"
                .to_owned(),
        ),
        (
            // Longer than any `usize` holds: a position this long names no element, and
            // the clause is the entry's own either way.
            "a map key of more digits than a position fits in",
            format!("tags.{}.member", "9".repeat(64)),
            format!(
                "Value '{digits}' at 'tags.{digits}.member' failed to satisfy constraint: \
                 Member must have length less than or equal to 128",
                digits = "9".repeat(64)
            ),
        ),
        (
            // The LIST member of the same request: its element's position IS a position,
            // and the clause is the grouped one at the member.
            "a list element's position",
            "numbers.2.member".to_owned(),
            format!("Value at 'numbers' failed to satisfy constraint: {ELEMENT_SET}"),
        ),
        (
            // A member none of the shapes in hand declares keeps the positional reading:
            // there is no set to state at it, so the framework's own clause stands.
            "a member no shape in hand declares",
            "elsewhere.2.member".to_owned(),
            "Value '2' at 'elsewhere.2.member' failed to satisfy constraint: Member \
             must have length less than or equal to 128"
                .to_owned(),
        ),
    ];

    for (case, path, expected) in rows {
        // The value a clause echoes is the segment itself for a map entry, which is what
        // makes the two spellings tell apart in the message as well as in the path.
        let echoed = path
            .strip_suffix(".member")
            .and_then(|head| head.rsplit_once('.'))
            .map(|(_member, segment)| segment.to_owned())
            .unwrap_or_default();
        let stated = aws_validation_refusal_over_elements(
            &Refusal::Invalid(vec![violation(
                &path,
                ViolationKind::MaxLength(128),
                &echoed,
            )]),
            &[&MAP_INPUT],
            str::to_string,
        )
        .unwrap_or_else(|| panic!("case {case:?}: expected {expected:?}, got none"));
        let expected = format!("1 validation error detected: {expected}");
        assert_eq!(
            stated.message, expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            stated.message
        );
    }
}

/// RULE: the two choices the caller-stating entry point takes COMPOSE — a violation at
/// a collection ELEMENT is stated at the member the caller's set names, and the value
/// half of every OTHER clause is dropped where the caller withholds it, including the
/// `null` an absent member is otherwise stated with.
///
/// The rows span what the composition generalises over: an element of a NESTED
/// collection (the member path a caller-stated set is asked for), a scalar in another
/// class, an absent required member, and the same refusal with nothing withheld.
#[test]
fn a_stated_element_set_and_a_withheld_value_compose() {
    let nested_set = element_set_requirement(&[
        requirement(ViolationKind::MaxLength(2048)),
        requirement(ViolationKind::Pattern("[a-z]+".to_owned())),
    ]);
    let refusal = Refusal::Invalid(vec![
        violation(
            "entries.1.member.recordIds.2.member",
            ViolationKind::Pattern("^[a-z]+$".to_owned()),
            "NOPE",
        ),
        violation("maxResults", ViolationKind::MaxValue("20".to_owned()), "21"),
        Violation {
            path: "entries".to_owned(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        },
    ]);
    // The set is asked for by the member path the clause is stated at, which is the
    // nested one a caller looks its own shapes up by.
    let element_set = |collection: &str| {
        (collection == "entries.1.member.recordIds").then(|| nested_set.clone())
    };

    let withheld = aws_validation_refusal_over_elements_stating_withholding(
        &refusal,
        crate::validation::unanchored,
        |_| true,
        element_set,
    )
    .expect("a constraint refusal is stated");
    assert_eq!(
        withheld.message,
        format!(
            "3 validation errors detected: Value at 'entries.1.member.recordIds' failed \
                 to satisfy constraint: {nested_set}; Value at 'maxResults' failed to satisfy \
                 constraint: Member must have value less than or equal to 20; Value at \
                 'entries' failed to satisfy constraint: Member must not be null"
        ),
        "expected every clause to name its member and its requirement alone, got {:?}",
        withheld.message
    );

    let quoted = aws_validation_refusal_over_elements_stating_withholding(
        &refusal,
        crate::validation::unanchored,
        |_| false,
        element_set,
    )
    .expect("a constraint refusal is stated");
    assert_eq!(
        quoted.message,
        format!(
            "3 validation errors detected: Value at 'entries.1.member.recordIds' failed \
                 to satisfy constraint: {nested_set}; Value '21' at 'maxResults' failed to \
                 satisfy constraint: Member must have value less than or equal to 20; Value \
                 null at 'entries' failed to satisfy constraint: Member must not be null"
        ),
        "expected a grouped clause to state no value while the others keep theirs, got {:?}",
        quoted.message
    );
    assert!(
        aws_validation_refusal_over_elements_stating_withholding(
            &Refusal::Unauthenticated,
            crate::validation::unanchored,
            |_| true,
            element_set,
        )
        .is_none(),
        "expected an unauthenticated caller to keep the framework's 403 wording"
    );
}

/// RULE: with no element set to read, nothing is grouped — the refusal is the one
/// [`aws_validation_refusal_with`] states, clause for clause.
#[test]
fn an_element_whose_set_is_unknown_keeps_the_ungrouped_refusal() {
    let refusal = Refusal::Invalid(vec![
        violation(
            "numbers.1.member",
            ViolationKind::Pattern(r"^[0-9]+$".to_owned()),
            "x",
        ),
        violation("name", ViolationKind::MinLength(3), "ab"),
    ]);
    let grouped = aws_validation_refusal_over_elements(&refusal, &[], str::to_string)
        .expect("a constraint refusal is stated");
    let ungrouped = aws_validation_refusal_with(&refusal, str::to_string)
        .expect("a constraint refusal is stated");
    assert_eq!(
        grouped, ungrouped,
        "expected the ungrouped refusal, got {grouped:?}"
    );
    assert!(
        aws_validation_refusal_over_elements(&Refusal::Unauthenticated, &[], str::to_string)
            .is_none(),
        "expected an unauthenticated caller to keep the framework's 403 wording"
    );
    assert!(
        aws_validation_refusal_over_elements(
            &Refusal::Invalid(Vec::new()),
            &[&INPUT],
            str::to_string
        )
        .is_none(),
        "expected no violations to state nothing"
    );
}

/// RULE: the envelope a grouped refusal is stated in is the framework's own — the same
/// count word and the same separator it renders over the same number of violations.
#[test]
fn the_envelope_is_the_frameworks_own() {
    for count in 1..=4usize {
        let clauses: Vec<String> = (0..count)
            .map(|index| format!("Value at 'member{index}' failed to satisfy constraint: X"))
            .collect();
        let violations: Vec<Violation> = clauses
            .iter()
            .enumerate()
            .map(|(index, _)| Violation {
                path: format!("member{index}"),
                kind: ViolationKind::MissingRequiredMember,
                value: None,
                sensitive: false,
            })
            .collect();
        // The framework's envelope over the same number of clauses, with its own
        // clause text swapped for the stated one so only the envelope is compared.
        let mut expected = envelope(&violations).expect("a violation renders");
        for (index, clause) in clauses.iter().enumerate() {
            expected = expected.replace(&violations[index].message(), clause);
        }
        let actual = envelope_over(&clauses).expect("a clause renders");
        assert_eq!(
            actual, expected,
            "case {count} clauses: expected {expected:?}, got {actual:?}"
        );
    }
    assert!(
        envelope_over(&[]).is_none(),
        "expected no clause to state nothing"
    );
}

/// RULE: a service that answers an error OF ITS OWN for a value one of its patterns
/// does not admit states the parameter and the pattern that value had to match, in its
/// own code; a refusal that is even partly about another constraint keeps the
/// framework's envelope.
///
/// The rows span what that generalises over: which pattern a violation carries (claimed
/// or not), which constraint class the violation is, how many violations the refusal
/// holds, and whether the rendering restates the expression or passes it through.
#[test]
fn a_claimed_patterns_refusal_names_the_parameter_and_its_pattern() {
    /// The rendering one service chooses: the expression with its one bounded field
    /// restated, which is what a service passes in.
    fn stated(pattern: &str) -> String {
        pattern.replace("[^:]+", "[a-z]+")
    }

    let rows: Vec<(&str, Refusal, Option<&str>)> = vec![
        (
            "a claimed pattern, restated",
            Refusal::Invalid(vec![violation(
                "resourceArn",
                ViolationKind::Pattern("^arn:aws:thing:[^:]+:x$".to_owned()),
                "not-an-arn",
            )]),
            Some(
                "The value supplied for parameter 'resourceArn' is not valid. resourceArn \
                     must match pattern ^arn:aws:thing:[a-z]+:x$",
            ),
        ),
        (
            "a claimed pattern the rendering leaves alone",
            Refusal::Invalid(vec![violation(
                "otherArn",
                ViolationKind::Pattern("^arn:aws:thing:x$".to_owned()),
                "x",
            )]),
            Some(
                "The value supplied for parameter 'otherArn' is not valid. otherArn must \
                     match pattern ^arn:aws:thing:x$",
            ),
        ),
        (
            "two claimed patterns: the first parameter is named",
            Refusal::Invalid(vec![
                violation(
                    "firstArn",
                    ViolationKind::Pattern("^arn:aws:thing:x$".to_owned()),
                    "x",
                ),
                violation(
                    "secondArn",
                    ViolationKind::Pattern("^arn:aws:thing:y$".to_owned()),
                    "y",
                ),
            ]),
            Some(
                "The value supplied for parameter 'firstArn' is not valid. firstArn must \
                     match pattern ^arn:aws:thing:x$",
            ),
        ),
        (
            "a pattern the service does not claim",
            Refusal::Invalid(vec![violation(
                "version",
                ViolationKind::Pattern(r"^[0-9]+$".to_owned()),
                "x",
            )]),
            None,
        ),
        (
            "a constraint that is not a pattern",
            Refusal::Invalid(vec![violation("name", ViolationKind::MinLength(3), "ab")]),
            None,
        ),
        (
            "one claimed pattern beside another constraint",
            Refusal::Invalid(vec![
                violation(
                    "resourceArn",
                    ViolationKind::Pattern("^arn:aws:thing:x$".to_owned()),
                    "x",
                ),
                violation("name", ViolationKind::MinLength(3), "ab"),
            ]),
            None,
        ),
        ("no violations at all", Refusal::Invalid(Vec::new()), None),
        ("an unauthenticated caller", Refusal::Unauthenticated, None),
    ];

    for (case, refusal, expected) in &rows {
        let answered = parameter_pattern_refusal(
            refusal,
            "InvalidParameterValueException",
            |pattern| pattern.starts_with("^arn:aws:thing:"),
            stated,
        );
        match expected {
            Some(message) => {
                let stated = answered
                    .unwrap_or_else(|| panic!("case {case:?}: expected a stated refusal"));
                assert_eq!(
                    stated.code, "InvalidParameterValueException",
                    "case {case:?}: expected the service's own code, got {:?}",
                    stated.code
                );
                assert_eq!(
                    stated.message, *message,
                    "case {case:?}: expected {message:?}, got {:?}",
                    stated.message
                );
            }
            None => assert!(
                answered.is_none(),
                "case {case:?}: expected the framework's own wording, got {answered:?}"
            ),
        }
    }
}

/// RULE: a member path is spelled the way the API addresses the parameter — a
/// collection element as a zero-based bracket index on the member that holds it, every
/// other segment as the walk spelled it.
///
/// The rows span what the spelling generalises over: depth, how many collections one
/// path steps through, where in the path the element sits, and a position that is not an
/// element step at all.
#[test]
fn a_member_path_is_spelled_the_way_the_api_addresses_it() {
    // (case, the walk's path, the parameter the API names)
    let rows = [
        ("a top-level member", "semanticVersion", "semanticVersion"),
        (
            "a member of a structure member",
            "imageTestsConfiguration.timeoutMinutes",
            "imageTestsConfiguration.timeoutMinutes",
        ),
        (
            "a member inside a list element",
            "distributions.1.member.amiDistributionConfiguration.name",
            "distributions[0].amiDistributionConfiguration.name",
        ),
        (
            "a later element of a list",
            "blockDeviceMappings.4.member.ebs.volumeSize",
            "blockDeviceMappings[3].ebs.volumeSize",
        ),
        (
            "a scalar element of a list",
            "supportedOsVersions.2.member",
            "supportedOsVersions[1]",
        ),
        (
            "an element inside an element",
            "distributions.1.member.launchTemplateConfigurations.2.member.accountId",
            "distributions[0].launchTemplateConfigurations[1].accountId",
        ),
        ("a map entry's value", "amiTags.owner.member", "amiTags.owner"),
        (
            "a member whose name is a number but no element step",
            "filters.1",
            "filters.1",
        ),
    ];

    for (case, path, expected) in rows {
        let actual = api_parameter_path(path);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the parameter {expected:?}, got {actual:?}"
        );
    }
}

/// RULE: one sentence states every parameter refusal — the parameter (or the
/// combination), then the requirement its value had to satisfy — and the requirement
/// clause names the member and what the model admits.
///
/// The rows span the constraint classes a requirement is stated for and the two forms of
/// the sentence.
#[test]
fn a_parameter_refusal_states_the_parameter_and_its_requirement() {
    // (case, the sentence, what it must read)
    let enum_values = [
        "Self".to_owned(),
        "Shared".to_owned(),
        "Amazon".to_owned(),
    ];
    let rows = [
        (
            "a pattern",
            parameter_value_mismatch(
                "semanticVersion",
                &must_match_pattern("semanticVersion", r"^[0-9]+\.[0-9]+\.[0-9]+$"),
            ),
            "The value supplied for parameter 'semanticVersion' is not valid. \
                 semanticVersion must match pattern ^[0-9]+\\.[0-9]+\\.[0-9]+$",
        ),
        (
            "a pattern whose expression is not stated",
            parameter_value_mismatch(
                "distributionConfigurationArn",
                &pattern_requirement_unstated("distributionConfigurationArn"),
            ),
            "The value supplied for parameter 'distributionConfigurationArn' is not \
                 valid. distributionConfigurationArn does not match the required pattern",
        ),
        (
            "an upper bound",
            parameter_value_mismatch(
                "imageTestsConfiguration.timeoutMinutes",
                &must_be_at_most("imageTestsConfiguration.timeoutMinutes", "1440"),
            ),
            "The value supplied for parameter 'imageTestsConfiguration.timeoutMinutes' \
                 is not valid. imageTestsConfiguration.timeoutMinutes must be smaller than \
                 or equal to 1440",
        ),
        (
            "a lower bound",
            parameter_value_mismatch("maxResults", &must_be_at_least("maxResults", "1")),
            "The value supplied for parameter 'maxResults' is not valid. maxResults \
                 must be greater than or equal to 1",
        ),
        (
            "an enumerated value set",
            parameter_value_mismatch("owner", &must_be_one_of("owner", &enum_values)),
            "The value supplied for parameter 'owner' is not valid. owner must be one \
                 of ['Self', 'Shared', 'Amazon']",
        ),
        (
            "a requirement over two members together",
            parameters_value_mismatch(
                &["data", "uri"],
                "You must specify either data or a uri.",
            ),
            "The value supplied for parameter 'data' and 'uri' is not valid. You must \
                 specify either data or a uri.",
        ),
        (
            "a requirement over three members together",
            parameters_value_mismatch(&["a", "b", "c"], "Pick one."),
            "The value supplied for parameter 'a', 'b' and 'c' is not valid. Pick one.",
        ),
    ];

    for (case, stated, expected) in &rows {
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The pattern sentence a service states through the whole-refusal entry point and
    // the one built from the clauses are the SAME sentence.
    let composed = parameter_value_mismatch("arn", &must_match_pattern("arn", "^arn:"));
    let stated = parameter_pattern_mismatch("arn", "^arn:");
    assert_eq!(
        stated, composed,
        "case \"one sentence for one requirement\": expected {composed:?}, got {stated:?}"
    );
}
