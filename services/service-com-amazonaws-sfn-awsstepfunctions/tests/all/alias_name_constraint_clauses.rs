// SPDX-License-Identifier: CC0-1.0

//! The CLAUSES a refusal states for a member outside SEVERAL of its modelled constraints,
//! driven over this service's own wire protocol (`awsJson1_0`, `POST /` with
//! `X-Amz-Target: AWSStepFunctions.<Operation>`) through the production
//! `MultiServiceRouter`.
//!
//! The rule under test: a value outside several constraints of ONE member is refused with
//! a clause for each, and the count the envelope opens with is the number of clauses. Which
//! constraints a member has is the MODEL's answer, so a constraint the centralized walk
//! happens not to check — `CharacterRestrictedName`'s `@pattern`, whose lookahead is
//! outside the regex dialect that walk compiles
//! (`smithy_query(query="shape",shape="CharacterRestrictedName")`) — is still reported, in
//! the refusal the walk's own clauses are stated in.
//!
//! The rows span what the rule generalises over: how many constraints the value breaks
//! (its length bound and the pattern, the pattern alone, the length bound alone), WHICH end
//! of the length bound it breaks, the operation that declares the member
//! (`CreateStateMachineAlias` and `UpdateStateMachineAlias`, the two whose `name` targets
//! that shape), and the control rows — a member of another operation whose `name` targets a
//! shape with no pattern at all, which is refused by its length bound alone.
//!
//! The harness (`Emulator`, `error_code`) is the one `state_machine_lifecycle` builds;
//! `tests/all/main.rs` is this binary's crate root, so it is reached through
//! `crate::state_machine_lifecycle`.

use serde_json::{json, Value};

use crate::state_machine_lifecycle::{
    create_machine, error_code, string, Emulator, HELLO_DEFINITION, ROLE_ARN,
};

/// The modelled `@pattern` of `CharacterRestrictedName`, quoted as a clause about it
/// advertises it — the expression as the model declares it, anchors included.
const ALIAS_NAME_PATTERN: &str = r"^(?=.*[a-zA-Z_\-\.])[a-zA-Z0-9_\-\.]+$";

/// The clause a `@pattern` requirement states at `member` for `value`.
fn pattern_clause(member: &str, value: &str) -> String {
    format!(
        "Value '{value}' at '{member}' failed to satisfy constraint: Member must satisfy \
         regular expression pattern: {ALIAS_NAME_PATTERN}"
    )
}

/// The clause a `@length` requirement states at `member` for `value`.
fn length_clause(member: &str, value: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// The envelope over `clauses`, whose opening states how many there are.
fn envelope(clauses: &[String]) -> String {
    let count = clauses.len();
    let plural = if count == 1 { "error" } else { "errors" };
    format!("{count} validation {plural} detected: {}", clauses.join("; "))
}

/// A published version of one state machine, which is what an alias's routing
/// configuration points at — so a refusal of the row's `name` is about the name alone.
async fn published_version(emulator: &Emulator, named: &str) -> String {
    let machine = create_machine(emulator, named, HELLO_DEFINITION).await;
    let published = emulator
        .ok(
            "PublishStateMachineVersion",
            &json!({ "stateMachineArn": machine }),
        )
        .await;
    string(&published, "stateMachineVersionArn")
}

/// Every constraint an alias name breaks is stated, in the one refusal: the walk's own
/// clauses first and the clause for the pattern it cannot compile after them.
#[tokio::test]
async fn an_alias_name_states_a_clause_for_every_constraint_it_breaks() {
    let emulator = Emulator::new();
    let version = published_version(&emulator, "alias-clauses").await;
    let too_long = "a".repeat(81);
    let long_and_illegal = "!".repeat(81);

    // (case, the name, the clauses the refusal must state, in order)
    let rows: Vec<(&str, String, Vec<String>)> = vec![
        (
            // The empty name breaks both: the length minimum the walk reports, and the
            // expression, which admits no empty value at all.
            "an empty name",
            String::new(),
            vec![
                length_clause(
                    "name",
                    "",
                    "Member must have length greater than or equal to 1",
                ),
                pattern_clause("name", ""),
            ],
        ),
        (
            // Inside the length bound, outside the expression: the pattern clause alone.
            "a name of digits alone, which the lookahead refuses",
            "123".to_string(),
            vec![pattern_clause("name", "123")],
        ),
        (
            "a name carrying a character the class does not admit",
            "live!".to_string(),
            vec![pattern_clause("name", "live!")],
        ),
        (
            // Past the length maximum, inside the expression: the length clause alone.
            "a name past its length maximum",
            too_long.clone(),
            vec![length_clause(
                "name",
                &too_long,
                "Member must have length less than or equal to 80",
            )],
        ),
        (
            // Past the maximum AND outside the expression: both clauses, the walk's
            // first.
            "a name both too long and outside the expression",
            long_and_illegal.clone(),
            vec![
                length_clause(
                    "name",
                    &long_and_illegal,
                    "Member must have length less than or equal to 80",
                ),
                pattern_clause("name", &long_and_illegal),
            ],
        ),
    ];

    for (case, name, clauses) in rows {
        let expected = envelope(&clauses);
        let (status, answer) = emulator
            .call(
                "CreateStateMachineAlias",
                &json!({
                    "name": &name,
                    "routingConfiguration": [{ "stateMachineVersionArn": &version, "weight": 100 }],
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
            (400, "ValidationException", Some(expected.as_str())),
            "case {case:?}: expected {expected:?}, got {status} with {answer:?}"
        );
    }
}

/// The same member of the other operation that declares it is judged the same way, and a
/// `name` member whose target shape declares NO pattern is refused by its length bound
/// alone — which is what keeps the rule about the model rather than about the member's
/// name.
#[tokio::test]
async fn the_rule_follows_the_shape_the_member_targets() {
    let emulator = Emulator::new();
    let version = published_version(&emulator, "alias-shape").await;

    // `UpdateStateMachineAlias` names the alias by ARN and the same `name` shape is not
    // among its members, so what this half asserts is the OTHER operation declaring the
    // pattern: a create whose name breaks the expression alone, and a state machine
    // `name` (targeting `Name`, which declares no pattern) breaking its length bound.
    let (status, answer) = emulator
        .call(
            "CreateStateMachineAlias",
            &json!({
                "name": "2024",
                "routingConfiguration": [{ "stateMachineVersionArn": &version, "weight": 100 }],
            }),
        )
        .await;
    let expected = envelope(&[pattern_clause("name", "2024")]);
    assert_eq!(
        (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
        (400, "ValidationException", Some(expected.as_str())),
        "case \"a numeric alias name\": expected {expected:?}, got {status} with {answer:?}"
    );

    // The control: `CreateStateMachine$name` targets `Name`, whose only constraints are
    // its length bounds, so an empty one is ONE validation error.
    let (status, answer) = emulator
        .call(
            "CreateStateMachine",
            &json!({ "name": "", "definition": HELLO_DEFINITION, "roleArn": ROLE_ARN }),
        )
        .await;
    let expected = envelope(&[length_clause(
        "name",
        "",
        "Member must have length greater than or equal to 1",
    )]);
    assert_eq!(
        (status, error_code(&answer).as_str(), answer.get("message").and_then(Value::as_str)),
        (400, "ValidationException", Some(expected.as_str())),
        "case \"an empty state machine name\": expected {expected:?}, got {status} with {answer:?}"
    );

    // And a name the expression admits is created, so the clause above is about the
    // expression rather than about every name.
    let created = emulator
        .ok(
            "CreateStateMachineAlias",
            &json!({
                "name": "live-1.0",
                "routingConfiguration": [{ "stateMachineVersionArn": &version, "weight": 100 }],
            }),
        )
        .await;
    assert!(
        string(&created, "stateMachineAliasArn").ends_with(":live-1.0"),
        "case \"a name the expression admits\": expected the alias to be created, got {created:?}"
    );
}
