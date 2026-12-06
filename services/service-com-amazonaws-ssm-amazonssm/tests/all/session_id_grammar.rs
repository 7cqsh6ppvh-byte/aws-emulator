// SPDX-License-Identifier: CC0-1.0

//! The grammar and the length band a SESSION ID is held to, and the refusal a value outside
//! them is answered with.
//!
//! The rule under test, asserted over a TABLE of ids rather than the one a recording happened
//! to make: Session Manager holds the id a session is addressed by to BOTH the band the
//! modelled `SessionId` declares (`smithy_query(query="shape",shape="SessionId")`:
//! `length 1..96`) and the expression it publishes for one, and a value outside both is
//! refused HTTP 400 / `ValidationException` stating ONE clause per constraint it broke, in
//! that order, inside AWS's own envelope (`<n> validation error(s) detected: …`, the clauses
//! joined by `; `).
//!
//! The grammar belongs to the SHAPE rather than to one operation, so the rows are driven
//! through both operations that take a session id — `ResumeSession` and `TerminateSession` —
//! and differ along what the rule generalises over: the empty value, a character the
//! expression does not admit, each published bound and one past it, and a value that uses
//! every class of punctuation the expression does admit.
//!
//! A value INSIDE both constraints is the positive control: it reaches the handler, which
//! refuses it for the session it names rather than for its shape, so the clause envelope is
//! gone from the answer.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! and an `awsJson1_1` body through the multi-service router.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call, error_code, error_message, router};

/// The expression the service publishes for a session id, quoted by the clause about one.
///
/// SOURCE: the recorded refusal of an empty `sessionId` (corpus `simparity-wire-aws-v1`,
/// fixture `ssm-resume-session-id-length-bound` step `task#3`), which quotes it with the
/// whole-value pair it is written in. This checkout's model declares no expression for the
/// shape at all.
const GRAMMAR: &str = "^[a-zA-Z0-9-_:+@.=,]{1,105}$";

/// The floor the modelled `SessionId` declares, as a clause states it.
const FLOOR: &str = "Member must have length greater than or equal to 1";

/// The ceiling it declares, as a clause states it.
const CEILING: &str = "Member must have length less than or equal to 96";

/// The member path a clause about a session id names, as a violation path spells it
/// (lowerCamel).
const MEMBER: &str = "sessionId";

/// The sentence both operations refuse an id they resolve no session for with: a session id
/// inside the band and the grammar is a well-formed id, so what answers it is the SESSION's
/// state rather than the value's shape.
const NO_SUCH_SESSION: &str = "Session is not in a valid state";

/// The clause a refusal states for `requirement`, with no value half: every clause of a
/// `ResumeSession` refusal states the constraint and no value.
fn clause(requirement: &str) -> String {
    format!("Value at '{MEMBER}' failed to satisfy constraint: {requirement}")
}

/// The clause a refusal states for `requirement` quoting `value`, which is what every
/// operation that does not withhold the refused value states.
fn clause_quoting(value: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{MEMBER}' failed to satisfy constraint: {requirement}")
}

/// AWS's envelope over `clauses`: the count, then the clauses joined by `; `.
fn envelope(clauses: &[String]) -> String {
    if clauses.len() == 1 {
        return format!("1 validation error detected: {}", clauses[0]);
    }
    format!(
        "{} validation errors detected: {}",
        clauses.len(),
        clauses.join("; ")
    )
}

/// The grammar clause's requirement half.
fn matches_grammar() -> String {
    format!("Member must satisfy regular expression pattern: {GRAMMAR}")
}

/// Call `operation` with `session_id`.
async fn with_id(
    router: &MultiServiceRouter,
    operation: &str,
    session_id: &str,
) -> (u16, Value) {
    call(router, operation, &json!({"SessionId": session_id})).await
}

/// RULE: a session id is held to the modelled band AND to the grammar the service publishes,
/// and a value outside both is refused with one clause per constraint it broke, the band
/// first and the grammar second.
#[tokio::test]
async fn a_session_id_is_stated_against_the_band_and_the_grammar() {
    let router = router();

    let past_the_band = "x".repeat(97);
    let past_the_grammar = "x".repeat(106);
    let longest_admitted = "x".repeat(96);
    // (case, the id sent, the requirements the refusal states, in order)
    let rows: Vec<(&str, String, Vec<String>)> = vec![
        (
            "an empty id, which breaks the floor and the grammar at once",
            String::new(),
            vec![FLOOR.to_string(), matches_grammar()],
        ),
        (
            "an id carrying a space",
            "not an id".to_string(),
            vec![matches_grammar()],
        ),
        (
            "an id carrying a slash",
            "sessions/one".to_string(),
            vec![matches_grammar()],
        ),
        (
            "an id carrying a character outside ASCII",
            "sessión".to_string(),
            vec![matches_grammar()],
        ),
        (
            "the longest id the band admits",
            longest_admitted,
            Vec::new(),
        ),
        (
            "one character past the band, which the grammar still admits",
            past_the_band,
            vec![CEILING.to_string()],
        ),
        (
            "past the band and past the grammar's own ceiling",
            past_the_grammar,
            vec![CEILING.to_string(), matches_grammar()],
        ),
        (
            "every class of punctuation the grammar admits",
            "aZ9-_:+@.=,".to_string(),
            Vec::new(),
        ),
    ];

    for (case, sent, requirements) in rows {
        let (status, response) = with_id(&router, "ResumeSession", &sent).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} with {response}"
        );
        let stated = error_message(&response);
        if requirements.is_empty() {
            // Inside both constraints: the id reaches the handler, which answers for the
            // session it names rather than for the value's shape.
            assert_eq!(
                stated, NO_SUCH_SESSION,
                "case {case:?}: expected the session's own refusal for an id inside the band \
                 and the grammar, got {stated:?}"
            );
            continue;
        }
        let clauses: Vec<String> = requirements.iter().map(|held| clause(held)).collect();
        let expected = envelope(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE: the same set is stated for the OTHER operation that takes a session id, because the
/// grammar belongs to the shape — with the value half every operation but the session
/// reconnect quotes back.
#[tokio::test]
async fn the_same_set_is_stated_wherever_a_session_id_is_carried() {
    let router = router();

    // (case, the id sent, the requirements the refusal states, in order)
    let rows: Vec<(&str, &str, Vec<String>)> = vec![
        (
            "an empty id",
            "",
            vec![FLOOR.to_string(), matches_grammar()],
        ),
        ("an id carrying a space", "not an id", vec![matches_grammar()]),
        (
            "an id carrying a bracket",
            "[session]",
            vec![matches_grammar()],
        ),
        ("an id inside the grammar", "ok-id_1:2+3@4.5=6,7", Vec::new()),
    ];

    for (case, sent, requirements) in rows {
        let (status, response) = with_id(&router, "TerminateSession", sent).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException, got {status} with {response}"
        );
        let stated = error_message(&response);
        if requirements.is_empty() {
            assert_eq!(
                stated, NO_SUCH_SESSION,
                "case {case:?}: expected the session's own refusal for an id inside the band \
                 and the grammar, got {stated:?}"
            );
            continue;
        }
        let clauses: Vec<String> = requirements
            .iter()
            .map(|held| clause_quoting(sent, held))
            .collect();
        let expected = envelope(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}
