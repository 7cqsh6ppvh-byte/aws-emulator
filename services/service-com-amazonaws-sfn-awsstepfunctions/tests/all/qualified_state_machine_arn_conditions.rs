// SPDX-License-Identifier: CC0-1.0

//! What a QUALIFIED state machine ARN — one carrying a version number or an alias
//! name — answers when the store holds no record for the reference it names, driven
//! over this service's own wire protocol through the production `MultiServiceRouter`.
//!
//! The rules under test:
//!
//! 1. a refusal about such an ARN names the resource that ARN IDENTIFIES: a
//!    version-qualified ARN identifies one published version, so an operation acting on
//!    the version it names — a READ of it, and the asynchronous START of an execution
//!    through it — states the version's own condition, `State Machine Version Does Not
//!    Exist: '<the ARN as submitted>'`; an alias name is not a version, so an ARN naming
//!    an alias the store holds nothing for reaches nothing but the state machine and
//!    states `State Machine Does Not Exist: '<the ARN as submitted>'`;
//! 2. a LISTING is the one reading of such an ARN that is not about the record it
//!    resolves to: it reports the executions ATTRIBUTED to the reference, so a version
//!    or alias the store holds nothing for answers an empty page rather than a refusal
//!    — while an ARN whose STATE MACHINE the store holds nothing for is refused naming
//!    that state machine's own UNQUALIFIED ARN, since the state machine is the resource
//!    such a listing reports missing;
//! 3. `PublishStateMachineVersion` publishes "a version from the current revision of a
//!    state machine", which neither a version nor an alias is: such an ARN is a defect
//!    in the request, reported as `InvalidArn` naming the qualifier suffix.
//!
//! The rows differ along the QUALIFIER's kind (a version number never published, one
//! whose version was deleted, an alias name no alias was created under), along the
//! operation reading the ARN, and along the class that operation belongs to.
//!
//! The harness (`Emulator`, `create_machine`, `string`, `error_code`) is the one
//! `state_machine_lifecycle` builds; `tests/all.rs` is this binary's crate root, so it
//! is reached through `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use service_com_amazonaws_sfn_awsstepfunctions::state::{
    resource_error_message, unexpected_qualifier_message, STATE_MACHINE_DOES_NOT_EXIST,
    STATE_MACHINE_VERSION_DOES_NOT_EXIST,
};

use crate::state_machine_lifecycle::{
    create_machine, error_code, string, Emulator, HELLO_DEFINITION,
};

/// A state machine with one published version that is then DELETED, plus the ARNs of
/// the references below: `(state machine, deleted version, number never published,
/// alias never created)`.
async fn machine_with_dangling_references(emulator: &Emulator) -> (String, String, String, String) {
    let machine = create_machine(emulator, "dangling-references", HELLO_DEFINITION).await;
    let published = emulator
        .ok(
            "PublishStateMachineVersion",
            &json!({ "stateMachineArn": &machine }),
        )
        .await;
    let deleted = string(&published, "stateMachineVersionArn");
    emulator
        .ok(
            "DeleteStateMachineVersion",
            &json!({ "stateMachineVersionArn": &deleted }),
        )
        .await;
    let never_published = format!("{machine}:4242");
    let never_created = format!("{machine}:no-such-alias");
    (machine, deleted, never_published, never_created)
}

/// An ASYNCHRONOUS start through a dangling reference states the condition of the
/// resource its ARN identifies — the VERSION for a version-qualified ARN, and the state
/// machine for an alias name, which names no version — with the ARN exactly as submitted.
#[tokio::test]
async fn a_start_through_a_dangling_reference_states_the_resource_it_names() {
    let emulator = Emulator::new();
    let (_machine, deleted, never_published, never_created) =
        machine_with_dangling_references(&emulator).await;

    // The rows differ along the qualifier's kind — a version that was deleted, a version
    // number nothing ever published, an alias name nothing was created under — which is
    // what decides the condition.
    let references = [
        (
            "a version whose version was deleted",
            &deleted,
            STATE_MACHINE_VERSION_DOES_NOT_EXIST,
        ),
        (
            "a version number never published",
            &never_published,
            STATE_MACHINE_VERSION_DOES_NOT_EXIST,
        ),
        (
            "an alias name no alias was created under",
            &never_created,
            STATE_MACHINE_DOES_NOT_EXIST,
        ),
    ];
    for (case, arn, condition) in references {
        let operation = "StartExecution";
        let request = json!({ "stateMachineArn": arn, "input": "{}" });
        let (status, body) = emulator.call(operation, &request).await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, "StateMachineDoesNotExist"),
            "case {case:?} / {operation}: expected 400 StateMachineDoesNotExist, got {status} \
             {code} with body {body:?}"
        );
        let expected = resource_error_message(condition, arn);
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?} / {operation}: expected the message {expected:?}, got {body:?}"
        );
    }
}

/// A READ of such a reference is ABOUT the reference it names: a version-qualified ARN
/// the store holds no version for is the VERSION answering for nothing, while an alias
/// name no alias was created under is still the state machine's own condition — this
/// operation resolves no alias, so the ARN reaches nothing but the state machine.
#[tokio::test]
async fn a_read_of_a_dangling_reference_names_the_reference() {
    let emulator = Emulator::new();
    let (_machine, deleted, never_published, never_created) =
        machine_with_dangling_references(&emulator).await;

    // The rows differ along the qualifier's kind, which is what decides the condition.
    let cases = [
        (
            "a version whose version was deleted",
            &deleted,
            STATE_MACHINE_VERSION_DOES_NOT_EXIST,
        ),
        (
            "a version number never published",
            &never_published,
            STATE_MACHINE_VERSION_DOES_NOT_EXIST,
        ),
        (
            "an alias name no alias was created under",
            &never_created,
            STATE_MACHINE_DOES_NOT_EXIST,
        ),
    ];
    for (case, arn, condition) in cases {
        let (status, body) = emulator
            .call("DescribeStateMachine", &json!({ "stateMachineArn": arn }))
            .await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, "StateMachineDoesNotExist"),
            "case {case:?}: expected 400 StateMachineDoesNotExist, got {status} {code} with body \
             {body:?}"
        );
        let expected = resource_error_message(condition, arn);
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {body:?}"
        );
    }
}

/// `ListExecutions` scoped to a qualified ARN reports the executions attributed to that
/// reference: a reference the store holds nothing for has none, which is an empty page
/// and not a refusal. An ARN whose STATE MACHINE the store holds nothing for is still
/// refused, qualified or not.
#[tokio::test]
async fn listing_a_dangling_reference_answers_an_empty_page() {
    let emulator = Emulator::new();
    let (machine, deleted, never_published, never_created) =
        machine_with_dangling_references(&emulator).await;
    // One execution of the state machine itself, so the empty pages below are the
    // REFERENCE scoping the listing rather than the state machine having nothing.
    emulator
        .ok(
            "StartExecution",
            &json!({ "stateMachineArn": &machine, "name": "listed", "input": "{}" }),
        )
        .await;
    let listed = emulator
        .ok("ListExecutions", &json!({ "stateMachineArn": &machine }))
        .await;
    assert_eq!(
        listed
            .get("executions")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1),
        "the state machine's own listing must report its execution, got {listed:?}"
    );

    // The rows differ along the qualifier's kind, which is what the empty page has to
    // hold across: nothing was ever started through any of these references.
    for (case, arn) in [
        ("a version whose version was deleted", &deleted),
        ("a version number never published", &never_published),
        ("an alias name no alias was created under", &never_created),
    ] {
        let answered = emulator
            .ok("ListExecutions", &json!({ "stateMachineArn": arn }))
            .await;
        assert_eq!(
            answered
                .get("executions")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(0),
            "case {case:?}: expected an empty page, got {answered:?}"
        );
    }

    // And the state machine itself answering for nothing, which IS the refusal — read
    // through an unqualified ARN and through a qualified one, so the rule is the state
    // machine's rather than the qualifier's, and the ARN the refusal names is that state
    // machine's own: a listing scoped by a qualifier resolves to the state machine the
    // reference belongs to, so what answers for nothing — and what is quoted — is the
    // UNQUALIFIED ARN.
    let absent = format!("{machine}-never-created");
    for (case, arn, named) in [
        (
            "an unqualified ARN that names nothing",
            absent.clone(),
            absent.clone(),
        ),
        (
            "a version of a state machine that names nothing",
            format!("{absent}:1"),
            absent.clone(),
        ),
        (
            "an alias of a state machine that names nothing",
            format!("{absent}:live"),
            absent.clone(),
        ),
    ] {
        let (status, body) = emulator
            .call("ListExecutions", &json!({ "stateMachineArn": &arn }))
            .await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, "StateMachineDoesNotExist"),
            "case {case:?}: expected 400 StateMachineDoesNotExist, got {status} {code} with body \
             {body:?}"
        );
        let expected = resource_error_message(STATE_MACHINE_DOES_NOT_EXIST, &named);
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {body:?}"
        );
    }
}

/// `PublishStateMachineVersion` takes the state machine itself: a version- or
/// alias-qualified ARN is `InvalidArn`, naming the qualifier suffix it cannot take.
#[tokio::test]
async fn publishing_a_qualified_arn_is_an_arn_defect() {
    let emulator = Emulator::new();
    let (machine, deleted, _never_published, never_created) =
        machine_with_dangling_references(&emulator).await;

    // The rows differ along the qualifier's kind AND along whether the reference
    // resolves: the ARN is judged before anything is resolved from it, so a version
    // that exists is refused exactly as one that never did.
    let republished = emulator
        .ok(
            "PublishStateMachineVersion",
            &json!({ "stateMachineArn": &machine }),
        )
        .await;
    let existing = string(&republished, "stateMachineVersionArn");
    for (case, arn) in [
        ("a version that exists", &existing),
        ("a version whose version was deleted", &deleted),
        ("an alias name no alias was created under", &never_created),
    ] {
        let (status, body) = emulator
            .call(
                "PublishStateMachineVersion",
                &json!({ "stateMachineArn": arn }),
            )
            .await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidArn"),
            "case {case:?}: expected 400 InvalidArn, got {status} {code} with body {body:?}"
        );
        let expected = unexpected_qualifier_message(arn);
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {body:?}"
        );
    }
}
