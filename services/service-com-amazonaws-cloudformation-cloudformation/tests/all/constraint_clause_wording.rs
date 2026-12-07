// SPDX-License-Identifier: CC0-1.0

//! The REQUIREMENT half of a constraint-violation clause, end to end over the awsQuery wire.
//!
//! Two rules are under test here, one table each.
//!
//! 1. **A `@pattern` requirement quotes the EXPRESSION, never the model's wrapping of it.**
//!    CloudFormation states `Member must satisfy regular expression pattern: <expression>`
//!    with the expression as it publishes it — for the shapes below, the model's text without
//!    the `^`…`$` pair a model wraps a whole-value expression in — so a client comparing the
//!    sentence character for character matches. The shapes this API publishes WITH that pair
//!    are the other half of the same rule and are tabled in
//!    `hook_result_pattern_clauses.rs`. The CHECK is the model's pattern as written either way: only
//!    the rendering drops the pair, which is why the table spans members whose expressions
//!    differ in shape (two ARN forms, a three-part extension name ending in an optional
//!    group, a one-class run, a bounded run, a prefix form of nested alternatives, a
//!    publisher id) across the operations that carry them — including members this service
//!    words the clause for ITSELF, away from the request boundary, since the rule is the
//!    service's and not one layer's.
//!
//! 2. **An enum requirement lists the value set as the SERVICE states it.** `Visibility` is
//!    listed with the extensions an account registered itself first — not in the order the
//!    model declares the enum — and the list is part of the sentence, so it is asserted
//!    whole. `scan_and_registry_reads.rs` is the table for which enums of this service are
//!    stated in their own order and which keep the model's declaration order; the rows here
//!    hold the one member the recordings pin, over several values outside the set so the
//!    sentence is not fitted to one of them, and beside a clause of the other class so a
//!    request breaking both is stated with both.
//!
//! Every expected expression below is the model's own text for that member, less the pair —
//! the model is cited per row — and every call goes through the real request path
//! (form-encoded body in, XML envelope out), so what is asserted is what a client sees.

use service_com_amazonaws_cloudformation_cloudformation::state::registry;

use crate::generated_templates::error_code;
use crate::harness::{member, router, xml_text};
use crate::stack_lifecycle::call;

/// The code CloudFormation publishes for a request it refuses on input grounds, which is what
/// every row here is refused under.
const VALIDATION_ERROR: &str = "ValidationError";

/// One row: the request, the member a clause names it at, and the expression that clause
/// quotes.
struct PatternRow {
    case: &'static str,
    action: &'static str,
    /// The request's members, the refused one among them.
    members: Vec<(&'static str, &'static str)>,
    /// The dotted member path the clause names, as the validating walk spells it.
    path: &'static str,
    /// The value the clause echoes back, which is the one the request sent.
    value: &'static str,
    /// The expression the clause states: the model's, less its wrapping pair.
    expression: &'static str,
}

/// A JSON document the `Configuration` member admits, for the rows about another member of
/// `SetTypeConfiguration`: that member is `@required`, so a request without it is refused for
/// its absence instead.
const A_CONFIGURATION: &str = "{}";

fn pattern_rows() -> Vec<PatternRow> {
    vec![
        PatternRow {
            // The recorded case: an ARN member of the extension-configuration write.
            // `TypeArn` is modelled
            // `^arn:aws[A-Za-z0-9-]{0,64}:cloudformation:[A-Za-z0-9-]{1,64}:([0-9]{12})?:type/.+$`
            // (`smithy_query(query="operation", operation="SetTypeConfiguration")`).
            case: "an ARN that is no extension ARN at all",
            action: "SetTypeConfiguration",
            members: vec![
                ("TypeArn", "not-a-cloudformation-type-arn"),
                ("Configuration", A_CONFIGURATION),
            ],
            path: "typeArn",
            value: "not-a-cloudformation-type-arn",
            expression: "arn:aws[A-Za-z0-9-]{0,64}:cloudformation:[A-Za-z0-9-]{1,64}:\
                         ([0-9]{12})?:type/.+",
        },
        PatternRow {
            // The OTHER ARN form of the same registry, which pins the account segment:
            // `PrivateTypeArn` is modelled
            // `^arn:aws[A-Za-z0-9-]{0,64}:cloudformation:[A-Za-z0-9-]{1,64}:[0-9]{12}:type/.+$`
            // (`smithy_query(query="operation", operation="DeactivateType")`).
            case: "a private-extension ARN of another shape",
            action: "DeactivateType",
            members: vec![("Arn", "arn:aws:cloudformation:us-east-1:type/resource")],
            path: "arn",
            value: "arn:aws:cloudformation:us-east-1:type/resource",
            expression: "arn:aws[A-Za-z0-9-]{0,64}:cloudformation:[A-Za-z0-9-]{1,64}:\
                         [0-9]{12}:type/.+",
        },
        PatternRow {
            // An expression whose last element is an OPTIONAL GROUP, so the pair is the only
            // thing around it: `TypeName` is modelled
            // `^[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}(::MODULE){0,1}$`
            // (`smithy_query(query="operation", operation="TestType")`).
            case: "an extension name that is not three parts",
            action: "TestType",
            members: vec![("Type", "RESOURCE"), ("TypeName", "NotAThreePartName")],
            path: "typeName",
            value: "NotAThreePartName",
            expression: "[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}::[A-Za-z0-9]{2,64}\
                         (::MODULE){0,1}",
        },
        PatternRow {
            // A one-class run: `TypeVersionId` is modelled `^[A-Za-z0-9-]+$`
            // (`smithy_query(query="operation", operation="TestType")`).
            case: "a version id carrying a character the class does not admit",
            action: "TestType",
            members: vec![("VersionId", "not a version id")],
            path: "versionId",
            value: "not a version id",
            expression: "[A-Za-z0-9-]+",
        },
        PatternRow {
            // A BOUNDED run: `TypeConfigurationAlias` is modelled `^[a-zA-Z0-9]{1,256}$`
            // (`smithy_query(query="operation", operation="SetTypeConfiguration")`).
            case: "a configuration alias carrying a space",
            action: "SetTypeConfiguration",
            members: vec![
                ("ConfigurationAlias", "not an alias"),
                ("Configuration", A_CONFIGURATION),
            ],
            path: "configurationAlias",
            value: "not an alias",
            expression: "[a-zA-Z0-9]{1,256}",
        },
        PatternRow {
            // A NESTED member, whose expression is a run of optional groups:
            // `TypeFilters$TypeNamePrefix` is modelled
            // `^([A-Za-z0-9]{2,64}::){0,2}([A-Za-z0-9]{2,64}:?){0,1}$`
            // (`smithy_query(query="shape", shape="TypeFilters")`).
            case: "a type-name prefix carrying a space",
            action: "ListTypes",
            members: vec![("Filters.TypeNamePrefix", "bad prefix")],
            path: "filters.typeNamePrefix",
            value: "bad prefix",
            expression: "([A-Za-z0-9]{2,64}::){0,2}([A-Za-z0-9]{2,64}:?){0,1}",
        },
        PatternRow {
            // A member whose clause this SERVICE words itself, because the publisher of
            // Amazon Web Services' own published extensions is named by an id outside the
            // modelled form (`state::registry::publisher_id_refusal`): the same expression,
            // quoted the same way, from the other renderer. `PublisherId` is modelled
            // `^[0-9a-zA-Z]{12,40}$` (`smithy_query(query="shape", shape="TypeFilters")`).
            case: "a publisher id the service holds to the modelled form itself",
            action: "DescribePublisher",
            members: vec![("PublisherId", "not a publisher id")],
            path: "publisherId",
            value: "not a publisher id",
            expression: "[0-9a-zA-Z]{12,40}",
        },
        PatternRow {
            // ...and the same member nested under a listing's filters, so the path is the
            // nested one and the expression is still the expression.
            case: "a publisher id in a listing's filters",
            action: "ListTypes",
            members: vec![("Filters.PublisherId", "not a publisher id")],
            path: "filters.publisherId",
            value: "not a publisher id",
            expression: "[0-9a-zA-Z]{12,40}",
        },
    ]
}

/// The clause a pattern violation states.
fn pattern_clause(value: &str, path: &str, expression: &str) -> String {
    format!(
        "Value '{value}' at '{path}' failed to satisfy constraint: Member must satisfy regular \
         expression pattern: {expression}"
    )
}

/// The envelope one clause is stated in.
fn one_clause(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// Hold a refused call to this service's input refusal — HTTP 400 `ValidationError` — carrying
/// exactly `expected`.
fn assert_refused(case: &str, status_code: u16, body: &str, expected: &str) {
    assert_eq!(
        status_code, 400,
        "case {case:?}: expected the call refused with 400, got {status_code} {body}"
    );
    assert_eq!(
        error_code(case, body),
        VALIDATION_ERROR,
        "case {case:?}: expected the input refusal, got {body}"
    );
    let message = xml_text(body, "Message");
    assert_eq!(
        message.as_deref(),
        Some(expected),
        "case {case:?}: expected the message {expected:?}, got {message:?}"
    );
}

#[tokio::test]
async fn a_pattern_requirement_quotes_the_expression_without_the_models_wrapping() {
    let router = router();

    for PatternRow {
        case,
        action,
        members,
        path,
        value,
        expression,
    } in pattern_rows()
    {
        let members: Vec<(String, String)> = members
            .iter()
            .map(|(key, value)| member(key, value))
            .collect();
        let (status_code, body) = call(&router, action, &members).await;
        assert_refused(
            case,
            status_code,
            &body,
            &one_clause(&pattern_clause(value, path, expression)),
        );
        // And nothing of the model's wrapping survives anywhere in the sentence: a clause
        // carrying either anchor is the divergence this rule is about.
        let message = xml_text(&body, "Message").unwrap_or_default();
        assert!(
            !message.contains('^') && !message.contains('$'),
            "case {case:?}: expected no anchor in the sentence, got {message:?}"
        );
    }
}

/// The expression a clause quotes is the one the SERVICE publishes, whichever layer words the
/// clause: the constant this crate holds that form in is read through the same rendering, so a
/// member the request boundary refuses and one a handler refuses cannot quote it differently.
#[test]
fn the_service_states_one_rendering_of_an_expression_it_publishes() {
    let stated = registry::stated_publisher_id_pattern();
    assert_eq!(
        stated, "[0-9a-zA-Z]{12,40}",
        "expected the publisher-id expression without the model's wrapping, got {stated:?}"
    );
    assert_eq!(
        registry::PUBLISHER_ID_PATTERN, "^[0-9a-zA-Z]{12,40}$",
        "expected the modelled pattern to keep its wrapping, got {:?}",
        registry::PUBLISHER_ID_PATTERN
    );
}

/// The value set `Visibility` is listed with, which the model does not declare it in: the
/// extensions an account registered itself, then the ones the registry publishes to everybody.
const VISIBILITY_VALUE_SET: &str = "[PRIVATE, PUBLIC]";

#[tokio::test]
async fn an_enum_requirement_lists_the_value_set_the_service_states() {
    let router = router();

    // Several values outside the set, so the sentence is not fitted to one of them: a value of
    // the right shape, one differing only in case, an empty one and a digit.
    for supplied in ["NOT_A_REAL_VISIBILITY", "private", "", "0"] {
        let case = format!("a visibility {supplied:?}");
        let (status_code, body) = call(&router, "ListTypes", &[member("Visibility", supplied)]).await;
        let clause = format!(
            "Value '{supplied}' at 'visibility' failed to satisfy constraint: Member must \
             satisfy enum value set: {VISIBILITY_VALUE_SET}"
        );
        assert_refused(&case, status_code, &body, &one_clause(&clause));
    }
}

/// A request breaking BOTH classes at once is stated with both restated: the enum's value set
/// as the service lists it, and the expression without the model's wrapping, in one envelope
/// whose count is the number of clauses.
#[tokio::test]
async fn a_request_breaking_both_classes_is_stated_with_both_restated() {
    let router = router();

    let (status_code, body) = call(
        &router,
        "ListTypes",
        &[
            member("Visibility", "NOT_A_REAL_VISIBILITY"),
            member("Filters.TypeNamePrefix", "bad prefix"),
        ],
    )
    .await;
    let case = "a visibility outside its set beside a prefix outside its pattern";
    assert_eq!(
        status_code, 400,
        "case {case:?}: expected the call refused with 400, got {status_code} {body}"
    );
    assert_eq!(
        error_code(case, &body),
        VALIDATION_ERROR,
        "case {case:?}: expected the input refusal, got {body}"
    );
    let message = xml_text(&body, "Message").unwrap_or_default();
    assert!(
        message.starts_with("2 validation errors detected: "),
        "case {case:?}: expected both clauses counted, got {message:?}"
    );
    let value_set = format!(
        "Value 'NOT_A_REAL_VISIBILITY' at 'visibility' failed to satisfy constraint: Member \
         must satisfy enum value set: {VISIBILITY_VALUE_SET}"
    );
    assert!(
        message.contains(&value_set),
        "case {case:?}: expected the clause {value_set:?}, got {message:?}"
    );
    let expression = pattern_clause(
        "bad prefix",
        "filters.typeNamePrefix",
        "([A-Za-z0-9]{2,64}::){0,2}([A-Za-z0-9]{2,64}:?){0,1}",
    );
    assert!(
        message.contains(&expression),
        "case {case:?}: expected the clause {expression:?}, got {message:?}"
    );
}
