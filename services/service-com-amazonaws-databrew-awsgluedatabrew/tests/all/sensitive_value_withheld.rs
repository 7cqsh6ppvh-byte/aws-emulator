// SPDX-License-Identifier: CC0-1.0

//! The value half of a constraint refusal's clause at a member this service does not
//! disclose.
//!
//! The rule pinned here: a constraint clause names the value it refused — `1 validation
//! error detected: Value '<value>' at '<member>' failed to satisfy constraint:
//! <requirement>` — EXCEPT where the model marks the member it is about `@sensitive`, and
//! such a clause names the member and the requirement alone: `Value at '<member>' failed
//! to satisfy constraint: <requirement>`. The decision belongs to the MEMBER, not to the
//! operation, the constraint class or the request: every constraint the member's shape
//! declares states no value, every other member of the same request keeps its value echo,
//! and the envelope, the member path and the requirement's wording are the ones every
//! other refusal of this service states.
//!
//! The member these cases drive is the only one of this model's inputs the trait marks:
//! `SendProjectSessionAction$ClientSessionId` targets `ClientSessionId`, `len 1..255`,
//! `pattern ^[a-zA-Z0-9][a-zA-Z0-9-]*$` and `sensitive: true` (`smithy_query(query="shape",
//! shape="ClientSessionId")`), a client-held session token. Its neighbours in the SAME
//! input — `Name` (`ProjectName`, `len 1..255`) and `StepIndex` (`range min 0`) — carry no
//! such trait and are driven beside it, so the two halves of the rule are asserted against
//! one operation.
//!
//! Every case is refused before the handler runs, so none of them depends on a project
//! existing.

use serde_json::{json, Value};

use crate::databrew_harness::{Emulator, Reply};

/// The project these cases address. The refusals below are all decided from the request,
/// ahead of any resource it names, so nothing is ever created under it.
const PROJECT: &str = "session-probe";

/// The `@pattern` requirement clause `ClientSessionId` states, with the expression as the
/// model writes it (`smithy_query(query="shape", shape="ClientSessionId")`).
const PATTERN_REQUIREMENT: &str =
    "Member must satisfy regular expression pattern: ^[a-zA-Z0-9][a-zA-Z0-9-]*$";

/// The `@length` requirement clauses `ClientSessionId`'s `len 1..255` states.
const TOO_LONG_REQUIREMENT: &str = "Member must have length less than or equal to 255";
const TOO_SHORT_REQUIREMENT: &str = "Member must have length greater than or equal to 1";

/// `SendProjectSessionAction`: `PUT /projects/{Name}/sendProjectSessionAction` (model:
/// `smithy_query(query="operation", operation="SendProjectSessionAction")`).
async fn send_session_action(emulator: &Emulator, project: &str, body: Value) -> Reply {
    emulator
        .call(
            "PUT",
            &format!("/projects/{project}/sendProjectSessionAction"),
            Some(body),
        )
        .await
}

/// The whole refusal body as text, so a case can assert that a value appears NOWHERE in
/// what the client is handed — not in the message, and not in any other member.
fn served_text(refused: &Reply) -> String {
    refused.body.to_string()
}

/// The clause a refusal about `member` states with no value at all.
fn valueless_clause(member: &str, requirement: &str) -> String {
    format!("Value at '{member}' failed to satisfy constraint: {requirement}")
}

/// The clause a refusal about `member` states with the value the request carried.
fn value_bearing_clause(member: &str, value: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// The envelope one clause is stated in.
fn one_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// RULE: every constraint `ClientSessionId`'s shape declares is refused with the member
/// and the requirement alone — no value fragment — whatever the rejected value looked
/// like. The rows differ in the constraint broken (the member's `@pattern`, and its
/// `@length` maximum) and in the form of the value that broke it, including one far past
/// any ceiling a renderer would otherwise elide at.
#[tokio::test]
async fn a_refusal_of_a_sensitive_member_states_the_requirement_and_no_value() {
    let emulator = Emulator::new();

    // (case, the rejected value, the requirement its clause states)
    let rows: Vec<(&str, String, &str)> = vec![
        (
            "a leading hyphen, which the first character class excludes",
            "-leading-hyphen".to_string(),
            PATTERN_REQUIREMENT,
        ),
        (
            "a leading underscore",
            "_session".to_string(),
            PATTERN_REQUIREMENT,
        ),
        (
            "a space inside the token",
            "session 1".to_string(),
            PATTERN_REQUIREMENT,
        ),
        (
            "punctuation the expression admits nowhere",
            "sess!on".to_string(),
            PATTERN_REQUIREMENT,
        ),
        (
            "a non-ASCII character",
            "sess\u{ef}on".to_string(),
            PATTERN_REQUIREMENT,
        ),
        (
            "256 characters, one past the modelled maximum",
            "s".repeat(256),
            TOO_LONG_REQUIREMENT,
        ),
        (
            "a value far longer than any echo ceiling",
            "s".repeat(4096),
            TOO_LONG_REQUIREMENT,
        ),
    ];

    for (case, value, requirement) in rows {
        let refused = send_session_action(
            &emulator,
            PROJECT,
            json!({"ClientSessionId": value, "Preview": true}),
        )
        .await;
        assert_eq!(
            (refused.status, refused.error_type.as_deref()),
            (400, Some("ValidationException")),
            "case {case:?}: expected 400 ValidationException, got {} {:?}",
            refused.status,
            refused.body
        );
        let expected = one_error(&valueless_clause("clientSessionId", requirement));
        assert_eq!(
            refused.error_message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            refused.error_message()
        );
        let served = served_text(&refused);
        assert!(
            !served.contains(&value),
            "case {case:?}: the rejected value must appear nowhere in the answer, got \
             {served:?}"
        );
    }
}

/// RULE, the other half: a member the model does not mark keeps the value echo, so the
/// withholding is keyed to the MEMBER and not to the operation it was refused at. Both
/// rows are members of the very input `ClientSessionId` sits in, and they span the two
/// value renderings a clause carries: a string quoted as submitted, and a number.
#[tokio::test]
async fn a_member_the_model_does_not_mark_keeps_its_value_echo() {
    let emulator = Emulator::new();

    // (case, the request, the clause it must state)
    let too_long_name = "p".repeat(256);
    let rows: Vec<(&str, String, Value, String)> = vec![
        (
            "stepIndex below its modelled range",
            PROJECT.to_string(),
            json!({"StepIndex": -1}),
            value_bearing_clause(
                "stepIndex",
                "-1",
                "Member must have value greater than or equal to 0",
            ),
        ),
        (
            "stepIndex far below its modelled range",
            PROJECT.to_string(),
            json!({"StepIndex": -2147483648_i64}),
            value_bearing_clause(
                "stepIndex",
                "-2147483648",
                "Member must have value greater than or equal to 0",
            ),
        ),
        (
            "a project name past its modelled maximum",
            too_long_name.clone(),
            json!({"Preview": true}),
            value_bearing_clause("name", &too_long_name, TOO_LONG_REQUIREMENT),
        ),
    ];

    for (case, project, body, clause) in rows {
        let refused = send_session_action(&emulator, &project, body).await;
        assert_eq!(
            (refused.status, refused.error_type.as_deref()),
            (400, Some("ValidationException")),
            "case {case:?}: expected 400 ValidationException, got {} {:?}",
            refused.status,
            refused.body
        );
        let expected = one_error(&clause);
        assert_eq!(
            refused.error_message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            refused.error_message()
        );
    }
}

/// RULE: one request breaking both a withheld member's constraint and a disclosed
/// member's is stated in ONE envelope that drops only the withheld half — the decision is
/// per clause, so a second violation neither restores the token nor hides the other value.
#[tokio::test]
async fn one_refusal_withholds_only_the_member_the_model_marks() {
    let emulator = Emulator::new();

    let session_id = "-not-a-session-id";
    let refused = send_session_action(
        &emulator,
        PROJECT,
        json!({"ClientSessionId": session_id, "StepIndex": -7}),
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_type.as_deref()),
        (400, Some("ValidationException")),
        "case \"two violated members\": expected 400 ValidationException, got {} {:?}",
        refused.status,
        refused.body
    );
    let message = refused.error_message();
    assert!(
        message.starts_with("2 validation errors detected: "),
        "case \"two violated members\": expected both violations counted in one envelope, \
         got {message:?}"
    );
    let withheld = valueless_clause("clientSessionId", PATTERN_REQUIREMENT);
    let disclosed = value_bearing_clause(
        "stepIndex",
        "-7",
        "Member must have value greater than or equal to 0",
    );
    for (case, clause) in [
        ("the withheld member's clause", &withheld),
        ("the disclosed member's clause", &disclosed),
    ] {
        assert!(
            message.contains(clause.as_str()),
            "case {case:?}: expected {clause:?} in the message, got {message:?}"
        );
    }
    let served = served_text(&refused);
    assert!(
        !served.contains(session_id),
        "case \"two violated members\": the session id must appear nowhere in the answer, \
         got {served:?}"
    );
}

/// RULE: a value breaking SEVERAL of the withheld member's own constraints states one
/// clause each, and every one of them states no value — the drop is per clause and covers
/// every constraint class the member's shape declares.
#[tokio::test]
async fn every_clause_about_the_withheld_member_states_no_value() {
    let emulator = Emulator::new();

    // The empty token is both shorter than the modelled minimum and outside the
    // expression, so the member states its two clauses in the order the shape declares
    // the constraints in.
    let refused = send_session_action(&emulator, PROJECT, json!({"ClientSessionId": ""})).await;
    assert_eq!(
        (refused.status, refused.error_type.as_deref()),
        (400, Some("ValidationException")),
        "case \"an empty session id\": expected 400 ValidationException, got {} {:?}",
        refused.status,
        refused.body
    );
    let expected = format!(
        "2 validation errors detected: {}; {}",
        valueless_clause("clientSessionId", TOO_SHORT_REQUIREMENT),
        valueless_clause("clientSessionId", PATTERN_REQUIREMENT),
    );
    assert_eq!(
        refused.error_message(),
        expected,
        "case \"an empty session id\": expected {expected:?}, got {:?}",
        refused.error_message()
    );
    assert!(
        !refused.error_message().contains("Value ''"),
        "case \"an empty session id\": no clause may quote the rejected value, got {:?}",
        refused.error_message()
    );
}
