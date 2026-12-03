// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the two halves of a constraint refusal that come from the
//! REQUEST and from the MODEL rather than from the framework's own rendering of a
//! violation: the COLLECTION a clause about a collection member quotes, and the `@pattern`
//! expression a clause states.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, via the
//! harness `inference_deployment_lifecycle` declares, so what these tests exercise is what
//! a real SDK client gets.
//!
//! The RULES under test, each asserted over a TABLE of inputs rather than one call:
//!
//! 1. a clause about a COLLECTION member quotes the collection the request carried — a map
//!    as `{<key>=<value>, …}` and `{}` when it holds nothing, a list as `[<element>, …]`
//!    and `[]` when it holds nothing, each element rendered as its own value (a modelled
//!    structure as `<Shape>(<member>=<value>, …)`) — never a count of what it held;
//! 2. a `@pattern` violation states the expression the WHOLE value must satisfy: an end the
//!    model anchors loses its anchor, and an end the model leaves open is spelled with the
//!    unconstrained run (`.*`) that end admits.

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{error_code, message, Emulator, ACCOUNT};
use crate::rejection_fidelity::{clause, pattern_requirement, violations};

/// The `ValidationException` envelope around exactly one clause, as this service words it.
fn one_violation(stated: &str) -> String {
    violations(&[stated.to_string()])
}

/// The requirement a collection shorter than its modelled minimum fails.
fn length_at_least(minimum: usize) -> String {
    format!("Member must have length greater than or equal to {minimum}")
}

/// The requirement a collection longer than its modelled maximum fails.
fn length_at_most(maximum: usize) -> String {
    format!("Member must have length less than or equal to {maximum}")
}

/// A `StopInferenceExperiment` body naming `name`, with `extra`'s members written over it.
///
/// `Name` and `ModelVariantActions` are the two members the model marks required
/// (`smithy_query(query="operation",operation="StopInferenceExperiment")`).
fn stop_body(name: &str, extra: Value) -> Value {
    let mut body = json!({ "Name": name });
    for (member, value) in extra.as_object().expect("a JSON object of members") {
        body[member] = value.clone();
    }
    body
}

/// A `Search` body for `resource` carrying `expression` as its `SearchExpression`.
fn search_body(resource: &str, expression: Value) -> Value {
    json!({ "Resource": resource, "SearchExpression": expression })
}

/// One `Filter` on `ExperimentName`, as the request writes it.
fn filter(operator: &str, value: &str) -> Value {
    json!({ "Name": "ExperimentName", "Operator": operator, "Value": value })
}

/// The same filter as a clause RENDERS it: the shape's name over the members that were
/// set, each `<lowerCamel member>=<value>` — the form the AWS SDKs print a modelled
/// structure in.
fn rendered_filter(operator: &str, value: &str) -> String {
    format!("Filter(name=ExperimentName, operator={operator}, value={value})")
}

/// RULE: a clause about a COLLECTION member quotes the collection the request carried, in
/// the form AWS quotes one, never a count of what it held.
#[tokio::test]
async fn a_collection_clause_quotes_the_collection_the_request_carried() {
    let emulator = Emulator::new();

    // The two modelled collections an over- or under-filled member can be reported at
    // here: `ModelVariantActionMap` (a map, `@length 1..2`) and `ModelVariantConfigList`
    // (a list, `@length 1..2`) on `StopInferenceExperiment`, and `FilterList` (a list of
    // `Filter` structures, `@length 1..20`) nested in a `Search` expression. Rows differ
    // along the collection KIND (map, list of structures), its SIZE (empty, one past the
    // maximum), the bound broken (the minimum, the maximum), the element kind (an enum
    // value, a structure) and the member's DEPTH in the request (a top-level member, one
    // nested inside a structure).
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "an empty map",
            "StopInferenceExperiment",
            stop_body("stop-probe-empty-map", json!({ "ModelVariantActions": {} })),
            one_violation(&clause("{}", "modelVariantActions", &length_at_least(1))),
        ),
        (
            "a map one entry past its maximum",
            "StopInferenceExperiment",
            stop_body(
                "stop-probe-full-map",
                json!({ "ModelVariantActions": {
                    "varianta": "Retain",
                    "variantb": "Promote",
                    "variantc": "Remove",
                } }),
            ),
            one_violation(&clause(
                "{varianta=Retain, variantb=Promote, variantc=Remove}",
                "modelVariantActions",
                &length_at_most(2),
            )),
        ),
        (
            "an empty list beside a well-formed map",
            "StopInferenceExperiment",
            stop_body(
                "stop-probe-empty-list",
                json!({
                    "ModelVariantActions": { "varianta": "Retain" },
                    "DesiredModelVariants": [],
                }),
            ),
            one_violation(&clause("[]", "desiredModelVariants", &length_at_least(1))),
        ),
        (
            "an empty list nested inside a structure",
            "Search",
            search_body("Experiment", json!({ "Filters": [] })),
            one_violation(&clause(
                "[]",
                "searchExpression.filters",
                &length_at_least(1),
            )),
        ),
    ];

    for (case, target, body, expected) in rows {
        let (status, refused) = emulator.call(target, &body).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {refused}"
        );
        assert_eq!(
            message(&refused),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            message(&refused)
        );
    }
}

/// RULE: a constraint broken by a MAP's VALUES is stated at the MAP member, quoting the
/// whole map the request carried and nesting the value shape's complete constraint set, so
/// one offending map is ONE validation error however many of its entries offend.
#[tokio::test]
async fn a_map_value_constraint_is_stated_at_the_map_member() {
    let emulator = Emulator::new();

    // The value shape is `ModelVariantAction`
    // (`smithy_query(query="shape",shape="ModelVariantActionMap")`), an enum whose three
    // members are the whole set a value has to satisfy. Rows differ along how many entries
    // offend, how many the map holds, and which of its entries is the offending one — the
    // clause is the same sentence for all of them, because it is about the member.
    let set = format!(
        "Map value must satisfy constraint: [Member must satisfy enum value set: [{}], \
         Member must not be null]",
        "Promote, Remove, Retain"
    );
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "one offending entry",
            json!({ "shadowvariant": "Discard" }),
            "{shadowvariant=Discard}".to_string(),
        ),
        (
            "two offending entries, which is one validation error",
            json!({ "shadowvariant": "Discard", "variantb": "Drop" }),
            "{shadowvariant=Discard, variantb=Drop}".to_string(),
        ),
        (
            "one offending entry beside an acceptable one",
            json!({ "shadowvariant": "Discard", "variantb": "Retain" }),
            "{shadowvariant=Discard, variantb=Retain}".to_string(),
        ),
    ];

    for (case, actions, quoted) in rows {
        let (status, refused) = emulator
            .call(
                "StopInferenceExperiment",
                &stop_body(
                    &format!("stop-probe-{}", case.len()),
                    json!({ "ModelVariantActions": actions }),
                ),
            )
            .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {refused}"
        );
        assert_eq!(
            message(&refused),
            one_violation(&clause(&quoted, "modelVariantActions", &set)),
            "case {case:?}: expected the clause stated at the map, got {:?}",
            message(&refused)
        );
    }
}

/// RULE: the same rule over a list the request fills PAST its maximum — every submitted
/// element is quoted, in request order, each rendered as its own value.
#[tokio::test]
async fn a_list_past_its_maximum_quotes_every_element_the_request_sent() {
    let emulator = Emulator::new();

    // One past `FilterList`'s modelled maximum of 20
    // (`smithy_query(query="shape",shape="FilterList")`), and the rows below differ along
    // the operator and the value each element carries, so the rendering cannot be one
    // repeated element.
    let operators = ["Equals", "NotEquals"];
    let submitted: Vec<Value> = (0..21)
        .map(|position| filter(operators[position % 2], &format!("probe-{position}")))
        .collect();
    let rendered: Vec<String> = (0..21)
        .map(|position| rendered_filter(operators[position % 2], &format!("probe-{position}")))
        .collect();

    let (status, refused) = emulator
        .call(
            "Search",
            &search_body("Experiment", json!({ "Filters": submitted })),
        )
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ValidationException"),
        "case \"21 filters\": expected 400 ValidationException, got {status} with {refused}"
    );
    assert_eq!(
        message(&refused),
        one_violation(&clause(
            &format!("[{}]", rendered.join(", ")),
            "searchExpression.filters",
            &length_at_most(20),
        )),
        "case \"21 filters\": expected every submitted filter quoted in request order, got \
         {:?}",
        message(&refused)
    );

    // The control: the same expression one filter SHORT of the bound is inside it, so no
    // clause is stated at all.
    let inside: Vec<Value> = (0..20)
        .map(|position| filter("Equals", &format!("probe-{position}")))
        .collect();
    let (status, answered) = emulator
        .call(
            "Search",
            &search_body("Experiment", json!({ "Filters": inside })),
        )
        .await;
    assert_eq!(
        status, 200,
        "case \"20 filters\": a list inside its bound is searched, got {status} with \
         {answered}"
    );
}

/// RULE: the same rule on an operation no recording of it covers — the reach is the
/// MODEL's (any operation whose input declares a collection member), not the set of
/// operations a recording happened to exercise.
#[tokio::test]
async fn a_collection_clause_is_stated_for_an_operation_no_recording_covers() {
    let emulator = Emulator::new();

    // `AddTags` declares `Tags`, a list of `Tag` structures bounded `@length 0..50`
    // (`smithy_query(query="operation",operation="AddTags")`), and one past that maximum is
    // quoted element by element, each rendered as its own value.
    let submitted: Vec<Value> = (0..51)
        .map(|position| json!({ "Key": format!("key{position}"), "Value": format!("value{position}") }))
        .collect();
    let rendered: Vec<String> = (0..51)
        .map(|position| format!("Tag(key=key{position}, value=value{position})"))
        .collect();
    let resource = format!("arn:aws:sagemaker:us-east-1:{ACCOUNT}:experiment/tagged");

    let (status, refused) = emulator
        .call(
            "AddTags",
            &json!({ "ResourceArn": resource, "Tags": submitted }),
        )
        .await;
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ValidationException"),
        "case \"51 tags\": expected 400 ValidationException, got {status} with {refused}"
    );
    assert_eq!(
        message(&refused),
        one_violation(&clause(
            &format!("[{}]", rendered.join(", ")),
            "tags",
            &length_at_most(50),
        )),
        "case \"51 tags\": expected every submitted tag quoted in request order, got {:?}",
        message(&refused)
    );
}

/// RULE: a `@pattern` violation states the expression the WHOLE value must satisfy — an
/// anchored end loses its anchor, an open end is spelled with the run it admits — whatever
/// member and whatever operation it is on.
#[tokio::test]
async fn a_pattern_clause_states_the_expression_the_whole_value_must_satisfy() {
    let emulator = Emulator::new();

    // Rows differ along what the rule generalises over: which end the model anchors, the
    // member's depth in the request, and the operation. Sources:
    // `smithy_query(query="operation",operation="StartSession")` —
    // `^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:.*\/`, anchored at the start only;
    // `smithy_query(query="shape",shape="SecretArn")` —
    // `^arn:aws[a-z\-]*:secretsmanager:[a-z0-9\-]*:[0-9]{12}:secret:`, likewise;
    // `smithy_query(query="shape",shape="ExperimentEntityName")` —
    // `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,119}$`, anchored at both ends;
    // `smithy_query(query="shape",shape="EntityName")` —
    // `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`.
    let secret_arn_probe = format!("arn:aws:ssm:us-east-1:{ACCOUNT}:parameter/probe");
    let rows: Vec<(&str, &str, Value, &str, &str, &str)> = vec![
        (
            "a session resource identifier, anchored at the start only",
            "StartSession",
            json!({ "ResourceIdentifier": "probe-space-name" }),
            "probe-space-name",
            "resourceIdentifier",
            r"arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:.*\/.*",
        ),
        (
            "a git secret ARN nested in a structure, anchored at the start only",
            "CreateCodeRepository",
            json!({
                "CodeRepositoryName": "probe-repository",
                "GitConfig": {
                    "RepositoryUrl": "https://example.test/sim2real/model-training.git",
                    "SecretArn": secret_arn_probe.clone(),
                },
            }),
            secret_arn_probe.as_str(),
            "gitConfig.secretArn",
            r"arn:aws[a-z\-]*:secretsmanager:[a-z0-9\-]*:[0-9]{12}:secret:.*",
        ),
        (
            "a trial component display name, anchored at both ends",
            "CreateTrialComponent",
            json!({ "TrialComponentName": "probe-component", "DisplayName": "実験-component" }),
            "実験-component",
            "displayName",
            r"[a-zA-Z0-9](-*[a-zA-Z0-9]){0,119}",
        ),
        (
            "a model package group name, anchored at both ends",
            "CreateModelPackageGroup",
            json!({ "ModelPackageGroupName": "not a group name" }),
            "not a group name",
            "modelPackageGroupName",
            r"[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}",
        ),
    ];

    for (case, operation, body, rejected, path, expression) in rows {
        let (status, refused) = emulator.call(operation, &body).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} with {refused}"
        );
        assert_eq!(
            message(&refused),
            one_violation(&clause(rejected, path, &pattern_requirement(expression))),
            "case {case:?}: expected the whole-value expression, got {:?}",
            message(&refused)
        );
        assert!(
            !message(&refused).contains("pattern: ^"),
            "case {case:?}: a stated expression carries no start anchor, got {:?}",
            message(&refused)
        );
    }
}
