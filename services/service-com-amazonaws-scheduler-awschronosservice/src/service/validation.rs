// SPDX-License-Identifier: CC0-1.0

//! The WORDS of this service's input-validation refusal: how the constraint violations the
//! framework's own boundary walk found become the `message` a 400 `ValidationException`
//! carries.
//!
//! [`crate::service`] owns the SEAM — which requests are validated, and how the violations
//! are collected with the values the caller submitted — and this module owns the sentence,
//! so the clause rules live in one place instead of in each operation that trips them. What
//! is ENFORCED is always the model's: every violation handed to [`refusal`] comes from the
//! framework's own walk, and nothing here accepts or refuses anything.
//!
//! The rules, each holding for every member of every operation rather than for the members
//! one report happened to cite:
//!
//! 1. the envelope is AWS's `<N> validation error(s) detected: ` over one clause per
//!    violation, joined with `; `;
//! 2. a clause states the value as SUBMITTED, the member's dotted path and the requirement
//!    it failed, in the framework's own words — the value in full, since the message is the
//!    only place the service reports the offending input back and a caller that compares the
//!    echo against what it sent has to see its own bytes. A member holding a COLLECTION
//!    states that collection the way a collection reads — a list as `[<element>, …]`, a
//!    structure element as `<ShapeName>(<member>=<value>, …)`, a map element as
//!    `{<key>=<value>, …}`, an empty list as `[]` — rather than the count summary the
//!    framework's walk has in place of a value it cannot render;
//! 3. a reported `@pattern` is the expression without the `^`/`$` anchors a model writes to
//!    demand a whole-string match (`service_common::validation::unanchored`), with the ARN
//!    PARTITION stated the way this service's own validator prints it
//!    ([`PRINTED_PARTITION`]);
//! 4. an enum's value set is listed in the order the front door's own TABLE of those values
//!    is walked, which for several of this service's enums is not the order the public model
//!    declares them in — the shared derivation
//!    (`service_common::validation_message::in_hashed_enum_order`), applied to EVERY
//!    enumerated type of this model rather than to a table of the ones a report happened to
//!    cite;
//! 5. a constraint broken by a list ELEMENT is stated once at the LIST member — no position
//!    and no `member` step — quoting the list the caller sent and nesting the ELEMENT
//!    shape's WHOLE declared constraint set inside `Member must satisfy constraint: [ … ]`.
//!    The set is the element shape's, not just the bound that happened to trip, so a clause
//!    tells a caller what every element of that member has to satisfy; it is read off the
//!    MODEL ([`stated_element_set`]), because a violation carries only what failed;
//! 6. the clauses of ONE message state the requirements of a member in the order this
//!    service's refusals of THAT position are recorded in: the order the request-validation
//!    pass evaluated them — a member's BOUND requirement (`@length`, `@range`) before that
//!    member's `@pattern` requirement — everywhere but the positions recorded the other way
//!    round, which are held as data beside this module
//!    ([`super::clause_order`]). The members themselves stay in the order the walk found
//!    them, which is the order the operation's input shape declares them
//!    (`service_common::unapplied_patterns::stated_together_keeping_clause_order`, applied
//!    where the violations are collected rather than here).
//!
//! Rules 1, 2 and 5 are the shared renderer's
//! (`service_common::validation_message::aws_validation_refusal_over_elements_stating_quoting_withholding`),
//! which owns AWS's envelope, the clause and the nesting; this module states only the parts
//! that are this service's — rules 3 and 4, and the collection a clause quotes. Rule 6 is
//! about the violations rather than about a clause and is applied where they are collected
//! ([`crate::service`]), which is also the only layer that knows WHICH operation was
//! refused.
//!
//! The status (400) and the error code ([`VALIDATION_EXCEPTION`]) are what the framework
//! already answers a constraint failure with on this `restJson1` service and are restated,
//! not changed: a chosen [`Refused`] replaces the code and the message together.

use std::collections::HashMap;

use ::aws_smithy_schema::Schema;
use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::service_common::validation_message::{
    aws_validation_refusal_over_elements_stating_quoting_withholding, element_constraint_set,
    element_set_requirement, in_hashed_enum_order, requirement,
};
use ::smithy_server_runtime::{Refusal, Refused};

/// The error code a constraint failure is named by: the modelled `ValidationException`,
/// which every operation that can be refused declares with `@httpError 400`. It is also the
/// framework's own default code for a refusal, restated here because a chosen [`Refused`]
/// carries both halves — a message without its matching code is worse than leaving both
/// alone.
pub(super) const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The order an enumerated type's admissible values are LISTED in when a refusal states the
/// set (rule 4): the shared derivation, computed from the values themselves.
///
/// A listing is the order the table of those values is walked — each value's bucket
/// ascending, the bucket being the low bits of the value's own string hash, and two values
/// sharing a bucket read from the head each was pushed onto, so the later-declared of the two
/// comes first (`service_common::validation_message::hashed_enum_order`). Because it is
/// computed from the values, it belongs to the enumerated TYPE rather than to a member, an
/// operation or a nesting depth: every member targeting one enum is listed alike, and an enum
/// this model gains is listed without a row anywhere. It reproduces this service's recorded
/// listings — `ActionAfterCompletion` as `[DELETE, NONE]`, `LaunchType` as
/// `[FARGATE, EXTERNAL, EC2]`, `PlacementConstraintType` as
/// `[memberOf, distinctInstance]`, `FlexibleTimeWindowMode` as `[FLEXIBLE, OFF]`, and
/// `ScheduleState` / `AssignPublicIp` as the model's own `[ENABLED, DISABLED]` — which the
/// tests below pin against the model rather than against a second hand list.
///
/// Only the LISTED order is this; which values a request may carry stays the model's, which
/// is what the boundary walk enforces.
fn listed_value_set(violation: &Violation) -> Violation {
    in_hashed_enum_order(violation)
}

/// How the MODEL writes the partition of an ARN-valued member's `@pattern`: the optional
/// `-<suffix>` group every ARN pattern of this model carries
/// (`smithy_query(query="shape", shape="com.amazonaws.scheduler#DeadLetterConfig")` and the
/// other ARN members).
const MODELLED_PARTITION: &str = "aws(-[a-z]+)?";

/// How this service's own validator PRINTS that same partition: the character class its
/// refusals echo for every ARN member it reports a pattern for, which is not the spelling the
/// public model declares. The expression admits the same partitions either way — what differs
/// is the text the service states, and the echoed expression is the only machine-readable
/// part of a constraint refusal, so it is reported as the service prints it.
const PRINTED_PARTITION: &str = "aws[a-z-]*";

/// The shapes a nested collection member's element constraints are read off, beside the
/// operation input shape a refusal came through (rule 5).
///
/// Codegen attaches a collection member's element constraints to THAT member's own schema,
/// so a list declared inside a structure carries them on the structure's schema rather than
/// on the operation input's — and a clause is stated at the member's whole dotted path, under
/// which no operation input declares it. Such a member is therefore looked up by its own
/// name on the shape that declares it, which is what these are.
///
/// `AwsVpcConfiguration` is the one shape of this model that declares a list of constrained
/// SCALARS below the top level (`Subnets`, `SecurityGroups`, both `length 1..1000` on the
/// element). Every other nested list of this model holds STRUCTURES or MAPS, which declare
/// no element constraints of their own and whose members keep their own paths, so a list
/// missing from here is not a wrong clause — only a clause stated at the offending element.
fn nested_collection_shapes() -> [&'static Schema; 1] {
    [crate::ops::types::AWS_VPC_CONFIGURATION_SCHEMA]
}

/// This service's wording for the violations the framework found, or `None` when there is
/// nothing to word (no violations), which keeps the framework's own.
///
/// `input_schema` is the refused operation's own input shape, which rule 5 reads the
/// top-level element constraint sets off; `None` for a refusal that reached no operation,
/// which falls back to the nested shapes alone. `lists` carries every list of scalars the
/// request held, keyed by the member path a clause names that list at and already rendered
/// (`service_common::validation::refusing_violations_with_mapped_echoes_over`) — the value a
/// clause states AT a list member, which no violation carries.
pub(super) fn refusal(
    violations: &[Violation],
    input_schema: Option<&'static Schema>,
    lists: &HashMap<String, String>,
) -> Option<Refused> {
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: message(violations, input_schema, lists)?,
    })
}

/// The `message` for a set of violations: the count, then one clause per violation, with the
/// renderings this module's rules state.
///
/// Rule 4 is applied to the VIOLATIONS before any clause is rendered, so the clause itself,
/// its member path and the words around a value set stay the framework's; rules 1, 2 and 5
/// are the shared renderer's, over the three choices this service makes — how a `@pattern` is
/// quoted, which collection a grouped clause quotes, and what an element shape's constraint
/// set reads as. The ORDER the clauses are stated in (rule 6) is the order the violations
/// arrive in, settled where they are collected ([`crate::service`]).
fn message(
    violations: &[Violation],
    input_schema: Option<&'static Schema>,
    lists: &HashMap<String, String>,
) -> Option<String> {
    let reported: Vec<Violation> = violations
        .iter()
        .map(listed_value_set)
        .collect();
    aws_validation_refusal_over_elements_stating_quoting_withholding(
        &Refusal::Invalid(reported),
        as_printed_expression,
        |collection| lists.get(collection).cloned(),
        // Nothing is withheld: this model marks no member `@sensitive`
        // (`grep 'smithy.api#sensitive' smithy-model/*.json` finds none), so every clause
        // states the value the caller submitted.
        |_| false,
        |collection| stated_element_set(collection, input_schema),
    )
    .map(|refused| refused.message)
}

/// A `@pattern` as this service prints it (rule 3): the expression without the whole-value
/// anchors the model writes around it, and the partition of an ARN expression in the
/// service's own spelling ([`PRINTED_PARTITION`]).
fn as_printed_expression(pattern: &str) -> String {
    ::service_common::validation::unanchored(pattern).replace(MODELLED_PARTITION, PRINTED_PARTITION)
}

/// The requirement a clause stated at the collection member `collection` nests (rule 5): the
/// element shape's whole declared constraint set inside `Member must satisfy constraint:
/// [ … ]`, or `None` where no shape at hand declares a constraint on that member's elements —
/// which leaves the clause the framework's own, stated at the offending element.
///
/// A member of the operation INPUT is looked up by its whole dotted path, and one declared
/// inside a structure by its own member name on the shapes this model nests
/// ([`nested_collection_shapes`]), since that is the schema codegen attached its element
/// constraints to. The constraints are the shared reading of those schemas, the model's
/// constraint for constraint, and the nesting is the shared renderer's; what this adds is the
/// two renderings this service states a requirement with wherever it states one (rules 3 and
/// 4), so a requirement nested in a collection's clause and the same requirement on a member
/// of its own read alike.
fn stated_element_set(collection: &str, input_schema: Option<&'static Schema>) -> Option<String> {
    let declared = input_schema
        .and_then(|schema| element_constraint_set(std::slice::from_ref(&schema), collection))
        .or_else(|| {
            let nested = collection.rsplit('.').next()?;
            element_constraint_set(&nested_collection_shapes(), nested)
        })?;
    let requirements: Vec<String> = declared.into_iter().map(stated_requirement).collect();
    Some(element_set_requirement(&requirements))
}

/// One constraint of an element shape as this service states that requirement: the
/// framework's own sentence over the two renderings this service chooses — the expression
/// without the model's whole-value anchors (rule 3), and an enumerated set in the order rule
/// 4 lists it.
fn stated_requirement(kind: ViolationKind) -> String {
    requirement(as_reported(&kind))
}

/// A violated constraint as this service reports it: a `@pattern` as this service prints it
/// (rule 3), an enum value set as this service's own validator lists it (rule 4), and every
/// other class exactly as the framework describes it.
///
/// Both renderings are routed through the one statement of each — [`as_printed_expression`]
/// and [`listed_value_set`] — so a requirement nested inside a collection's clause cannot
/// drift from the same requirement stated at a member of its own.
fn as_reported(kind: &ViolationKind) -> ViolationKind {
    match kind {
        ViolationKind::Pattern(pattern) => ViolationKind::Pattern(as_printed_expression(pattern)),
        ViolationKind::EnumValue(_) => {
            listed_value_set(&Violation {
                path: String::new(),
                kind: kind.clone(),
                value: None,
                sensitive: false,
            })
            .kind
        }
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    //! The clause rules this module owns, each over a SET of inputs rather than the one
    //! recorded case. The same rules are pinned on the wire, through real requests, in
    //! `tests/all/validation_message_rendering.rs`,
    //! `tests/all/schedule_definition_rules.rs` and `tests/all/reserved_schedule_group.rs`.

    use super::*;

    use ::service_common::validation_message::hashed_enum_order;

    /// This service's Smithy model, as it ships beside this crate. Read at test time rather
    /// than embedded: it is megabytes of JSON that no non-test build needs.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-scheduler-awschronosservice.json"
    );

    /// Every enum this model declares, as (shape id, the values it declares).
    ///
    /// A `@enum`-trait string is how this model spells an enum
    /// (`"traits": {"smithy.api#enum": [{"value": …}]}`), which is also the form the
    /// framework's schema carries into a [`ViolationKind::EnumValue`] set.
    fn modelled_enums() -> Vec<(String, Vec<String>)> {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        let model: ::serde_json::Value =
            ::serde_json::from_str(&model).expect("the model that generated this crate is JSON");
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes")
            .clone();
        shapes
            .into_iter()
            .filter_map(|(id, shape)| {
                let values = shape["traits"]["smithy.api#enum"].as_array()?;
                let values: Vec<String> = values
                    .iter()
                    .filter_map(|entry| entry["value"].as_str().map(str::to_string))
                    .collect();
                Some((id, values))
            })
            .collect()
    }

    /// Whether `values` holds exactly the values `expected` does, in any order.
    fn is_set_of(values: &[String], expected: &[&str]) -> bool {
        values.len() == expected.len()
            && expected
                .iter()
                .all(|wanted| values.iter().any(|value| value == wanted))
    }

    /// The order this service is RECORDED listing each enumerated type of this model in
    /// (rule 4), as (the shape, the values the model declares, the values as a refusal lists
    /// them).
    ///
    /// Written out here rather than derived, so [`listed_value_set`] is checked against the
    /// listings themselves instead of against itself: four of them are not the model's own
    /// declaration order, and three are. The declared halves come from
    /// `smithy_query(query="shape", shape="com.amazonaws.scheduler#<Enum>")` and are pinned
    /// against the model by
    /// [`a_listed_value_set_holds_the_values_the_model_declares`].
    #[allow(clippy::type_complexity)]
    const RECORDED_LISTINGS: &[(&str, &[&str], &[&str])] = &[
        (
            "ActionAfterCompletion",
            &["NONE", "DELETE"],
            &["DELETE", "NONE"],
        ),
        (
            "LaunchType",
            &["EC2", "FARGATE", "EXTERNAL"],
            &["FARGATE", "EXTERNAL", "EC2"],
        ),
        (
            "PlacementConstraintType",
            &["distinctInstance", "memberOf"],
            &["memberOf", "distinctInstance"],
        ),
        (
            "FlexibleTimeWindowMode",
            &["OFF", "FLEXIBLE"],
            &["FLEXIBLE", "OFF"],
        ),
        (
            "PlacementStrategyType",
            &["random", "spread", "binpack"],
            &["binpack", "random", "spread"],
        ),
        // The three whose listing IS the model's own order, so the rule cannot pass for one
        // that moves every set.
        (
            "ScheduleState",
            &["ENABLED", "DISABLED"],
            &["ENABLED", "DISABLED"],
        ),
        (
            "AssignPublicIp",
            &["ENABLED", "DISABLED"],
            &["ENABLED", "DISABLED"],
        ),
        (
            "ScheduleGroupState",
            &["ACTIVE", "DELETING"],
            &["ACTIVE", "DELETING"],
        ),
        (
            "PropagateTags",
            &["TASK_DEFINITION"],
            &["TASK_DEFINITION"],
        ),
    ];

    /// RULE 4 over every enumerated type this model declares: the set is listed in the order
    /// the shared derivation computes from the values themselves, which is the order this
    /// service is recorded listing each of them in.
    #[test]
    fn every_enum_of_the_model_is_listed_in_the_recorded_order() {
        for (case, declared, listed) in RECORDED_LISTINGS {
            let declared: Vec<String> = declared.iter().map(|value| (*value).to_string()).collect();
            let listed: Vec<String> = listed.iter().map(|value| (*value).to_string()).collect();
            assert_eq!(
                as_reported(&ViolationKind::EnumValue(declared.clone())),
                ViolationKind::EnumValue(listed.clone()),
                "case {case:?}: expected the set listed as {listed:?}"
            );
            // The same derivation, asked for the values rather than for a violation, so a
            // clause nested in a collection's cannot list one set differently.
            assert_eq!(
                hashed_enum_order(&declared),
                listed.iter().map(String::as_str).collect::<Vec<&str>>(),
                "case {case:?}: expected the shared derivation to give {listed:?}"
            );
        }
    }

    /// A listed set holds exactly the values the MODEL declares — the order is the listing's,
    /// the membership is the model's — and every enum of this model is covered by a row
    /// above, so one the model gains is listed deliberately rather than by accident.
    #[test]
    fn a_listed_value_set_holds_the_values_the_model_declares() {
        let enums = modelled_enums();
        assert!(
            enums.len() >= 9,
            "case the model's enums: expected this service's enums, got {enums:?}"
        );

        for (shape, values) in &enums {
            let rows: Vec<&(&str, &[&str], &[&str])> = RECORDED_LISTINGS
                .iter()
                .filter(|(_, declared, _)| is_set_of(values, declared))
                .collect();
            assert!(
                !rows.is_empty(),
                "case {shape}: every enum of this model is covered by a recorded listing, \
                 and this one declares {values:?}"
            );
            for (case, declared, listed) in rows {
                assert!(
                    is_set_of(
                        &listed.iter().map(|value| (*value).to_string()).collect::<Vec<String>>(),
                        declared
                    ),
                    "case {case:?}: a listing may reorder the model's values, never change \
                     them, got {listed:?}"
                );
            }
        }
    }

    /// Every other class is worded exactly as the framework words it, and a set whose listing
    /// IS the model's declaration order is left as the model declares it.
    #[test]
    fn a_class_this_service_does_not_restate_keeps_the_frameworks_wording() {
        let untouched = [
            ViolationKind::MissingRequiredMember,
            ViolationKind::MinLength(1),
            ViolationKind::MaxLength(512),
            ViolationKind::MinValue("1".to_string()),
            ViolationKind::MaxValue("1440".to_string()),
            ViolationKind::EnumValue(vec!["ENABLED".to_string(), "DISABLED".to_string()]),
            ViolationKind::UniqueItems,
        ];
        for kind in untouched {
            assert_eq!(
                as_reported(&kind),
                kind,
                "case {kind:?}: expected the framework's own description, unchanged"
            );
        }
    }

    /// A `@pattern` loses the whole-value anchors the model spells the total match with, and
    /// an ARN expression's partition is stated the way this service prints it.
    #[test]
    fn a_pattern_is_reported_without_its_whole_value_anchors() {
        // (case, modelled pattern, reported pattern). Source: `smithy_query(query="shape",
        // shape="com.amazonaws.scheduler#<Shape>")` for each.
        let rows: [(&str, &str, &str); 7] = [
            ("ScheduleGroupName", r"^[0-9a-zA-Z-_.]+$", r"[0-9a-zA-Z-_.]+"),
            ("ClientToken", r"^[a-zA-Z0-9-_]+$", r"[a-zA-Z0-9-_]+"),
            // An ARN member's partition is stated the way the service prints it, whichever
            // service the ARN names.
            (
                "RoleArn",
                r"^arn:aws(-[a-z]+)?:iam::\d{12}:role\/[\w+=,.@\/-]+$",
                r"arn:aws[a-z-]*:iam::\d{12}:role\/[\w+=,.@\/-]+",
            ),
            (
                "DeadLetterConfig$Arn",
                r"^arn:aws(-[a-z]+)?:sqs:[a-z0-9\-]+:\d{12}:[a-zA-Z0-9\-_]+$",
                r"arn:aws[a-z-]*:sqs:[a-z0-9\-]+:\d{12}:[a-zA-Z0-9\-_]+",
            ),
            // A pattern already written with the partition the service prints keeps it.
            (
                "TagResource$ResourceArn",
                r"^arn:aws[a-z-]*:scheduler:[a-z0-9\-]+:\d{12}:schedule-group\/[0-9a-zA-Z-_.]+$",
                r"arn:aws[a-z-]*:scheduler:[a-z0-9\-]+:\d{12}:schedule-group\/[0-9a-zA-Z-_.]+",
            ),
            (
                "KmsKeyArn",
                r"^arn:aws(-[a-z]+)?:kms:[a-z0-9\-]+:\d{12}:(key|alias)\/[0-9a-zA-Z-_]*$",
                r"arn:aws[a-z-]*:kms:[a-z0-9\-]+:\d{12}:(key|alias)\/[0-9a-zA-Z-_]*",
            ),
            // An expression with no anchors at all is reported as written.
            ("an unanchored expression", r"[a-z]+", r"[a-z]+"),
        ];

        for (case, modelled, reported) in rows {
            assert_eq!(
                as_reported(&ViolationKind::Pattern(modelled.to_string())),
                ViolationKind::Pattern(reported.to_string()),
                "case {case:?}: expected the expression reported as {reported:?}"
            );
        }
    }

    /// The envelope counts the clauses and joins them AWS's way, over violations this
    /// module words rather than over text handed in.
    #[test]
    fn the_envelope_counts_and_joins_the_clauses() {
        let one = Violation {
            path: "name".to_string(),
            kind: ViolationKind::MaxLength(64),
            value: Some("x".to_string()),
            sensitive: false,
        };
        let other = Violation {
            path: "clientToken".to_string(),
            kind: ViolationKind::MinLength(1),
            value: Some(String::new()),
            sensitive: false,
        };

        assert_eq!(
            message(&[], None, &HashMap::new()),
            None,
            "case \"nothing to word\": expected no message at all"
        );
        assert_eq!(
            message(std::slice::from_ref(&one), None, &HashMap::new()).as_deref(),
            Some(
                "1 validation error detected: Value 'x' at 'name' failed to satisfy \
                 constraint: Member must have length less than or equal to 64"
            ),
            "case \"one clause\": expected AWS's single-error envelope"
        );
        assert_eq!(
            message(&[one, other], None, &HashMap::new()).as_deref(),
            Some(
                "2 validation errors detected: Value 'x' at 'name' failed to satisfy \
                 constraint: Member must have length less than or equal to 64; Value '' at \
                 'clientToken' failed to satisfy constraint: Member must have length greater \
                 than or equal to 1"
            ),
            "case \"two clauses\": expected AWS's counted envelope joined with \"; \""
        );
    }

    /// RULE 6 over the one member that declares both classes: the clauses about one member
    /// are stated in the order they ARRIVE in — settled for the refused operation's own
    /// position by [`super::super::clause_order`] — so this module states them without
    /// reordering either way.
    #[test]
    fn the_clauses_about_one_member_are_stated_in_the_order_they_arrive() {
        let length = Violation {
            path: "clientToken".to_string(),
            kind: ViolationKind::MinLength(1),
            value: Some(String::new()),
            sensitive: false,
        };
        let pattern = Violation {
            path: "clientToken".to_string(),
            kind: ViolationKind::Pattern(r"^[a-zA-Z0-9-_]+$".to_string()),
            value: Some(String::new()),
            sensitive: false,
        };
        let bound_clause = "Value '' at 'clientToken' failed to satisfy constraint: Member \
                            must have length greater than or equal to 1";
        let pattern_clause = "Value '' at 'clientToken' failed to satisfy constraint: Member \
                              must satisfy regular expression pattern: [a-zA-Z0-9-_]+";

        // (case, the order the violations arrive in, the clauses in the order stated)
        let rows = [
            (
                "the bound evaluated first, as the validating walk evaluates it",
                vec![length.clone(), pattern.clone()],
                format!("2 validation errors detected: {bound_clause}; {pattern_clause}"),
            ),
            (
                "the expression first",
                vec![pattern, length],
                format!("2 validation errors detected: {pattern_clause}; {bound_clause}"),
            ),
        ];
        for (case, collected, expected) in rows {
            let actual = message(&collected, None, &HashMap::new());
            assert_eq!(
                actual.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE 5 for a list declared inside a STRUCTURE: the clause is stated at the list's
    /// whole dotted path, quotes the list the request carried and nests the element shape's
    /// whole set — both bounds, not the one that tripped.
    #[test]
    fn a_nested_lists_element_constraint_set_is_read_off_the_model() {
        const LIST: &str =
            "target.ecsParameters.networkConfiguration.awsvpcConfiguration.securityGroups";

        let violation = Violation {
            path: format!("{LIST}.1.member"),
            kind: ViolationKind::MinLength(1),
            value: Some(String::new()),
            sensitive: false,
        };
        let lists = HashMap::from([(LIST.to_string(), "[]".to_string())]);
        let actual = message(std::slice::from_ref(&violation), None, &lists);
        assert_eq!(
            actual.as_deref(),
            Some(
                format!(
                    "1 validation error detected: Value '[]' at '{LIST}' failed to satisfy \
                     constraint: Member must satisfy constraint: [Member must have length \
                     less than or equal to 1000, Member must have length greater than or \
                     equal to 1]"
                )
                .as_str()
            ),
            "case \"an over-short security group entry\": expected the clause at the list, \
             got {actual:?}"
        );

        // The same rule, on the sibling list no report cited: `Subnets`, whose element
        // declares the same bounds.
        const SUBNETS: &str =
            "target.ecsParameters.networkConfiguration.awsvpcConfiguration.subnets";
        let too_long = Violation {
            path: format!("{SUBNETS}.2.member"),
            kind: ViolationKind::MaxLength(1000),
            value: Some("s".to_string()),
            sensitive: false,
        };
        let lists = HashMap::from([(SUBNETS.to_string(), "[a, s]".to_string())]);
        let actual = message(std::slice::from_ref(&too_long), None, &lists);
        assert_eq!(
            actual.as_deref(),
            Some(
                format!(
                    "1 validation error detected: Value '[a, s]' at '{SUBNETS}' failed to \
                     satisfy constraint: Member must satisfy constraint: [Member must have \
                     length less than or equal to 1000, Member must have length greater than \
                     or equal to 1]"
                )
                .as_str()
            ),
            "case \"an over-long subnet entry\": expected the clause at the list, got \
             {actual:?}"
        );
    }
}
