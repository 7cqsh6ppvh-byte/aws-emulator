// SPDX-License-Identifier: CC0-1.0

//! `GetCredentials`: the FORM of the two instants a success carries, and the documented
//! grammar the database name it is scoped to is held to.
//!
//! Every case drives the real request path — `MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: RedshiftServerless.GetCredentials` and an awsJson1_1 body — so the
//! modelled-constraint walk, the protocol codec and the handler all take part, exactly as
//! they do for an SDK client.
//!
//! Two rules, each over a TABLE of inputs rather than one request:
//!
//! 1. Both `Timestamp` members of a success are derived from one WHOLE-SECOND reading of
//!    the issuance clock — they target `Timestamp` with no `@timestampFormat`, so this
//!    service's awsJson1_1 wire carries each as an epoch-seconds number and this API emits
//!    no sub-second fraction — and the refresh instant the response names is still ahead of
//!    the response: the authorization holds until the password expires, so the next refresh
//!    falls due at that expiry. The rows differ along the lifetime asked for (none and each
//!    documented bound) and along whether a database is named.
//! 2. A `dbName` outside the grammar its documentation states is refused with the modelled
//!    `ValidationException` at HTTP 400, carrying the one fixed sentence AWS words that
//!    class with, and a `dbName` inside it is served. The rows differ along WHICH part of
//!    the grammar is broken (the first character, each character class the documentation
//!    excludes, the colon and the slash it calls out) and, for the admitted rows, along the
//!    case, the punctuation and the length the grammar does allow — including the
//!    documented length bound itself.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::namespace_workgroup_lifecycle::{
    call, create_namespace, create_workgroup, emulator, error_code,
};

/// The lifetime window `GetCredentials` documents: "By default, the temporary credentials
/// expire in 900 seconds. You can optionally specify a duration between 900 seconds (15
/// minutes) and 3600 seconds (60 minutes)."
const DURATION_DEFAULT: i64 = 900;
const DURATION_MIN: i64 = 900;
const DURATION_MAX: i64 = 3600;

/// The documented maximum length of a database name: `smithy_query(query="doc",
/// shape="GetCredentialsRequest", member="dbName")` — "Must be 1 to 64 alphanumeric
/// characters or hyphens."
const DB_NAME_MAX_LENGTH: usize = 64;

/// How far the reported instants may sit from this machine's own clock reading: generous,
/// because what is under test is the FORM of the instants and the lifetime they promise,
/// not how fast the host runs.
const SKEW_SECONDS: i64 = 300;

/// The whole sentence AWS refuses a database name outside its documented grammar with:
/// entirely fixed text for this class — it names the parameter and the rule and
/// interpolates nothing from the request.
const DB_NAME_GRAMMAR_REFUSAL: &str = "The DbName parameter must begin with a letter, contain \
                                       only alphanumeric characters, underscore ('_'), plus \
                                       sign ('+'), dot ('.'), at ('@'), or hyphen ('-'), and \
                                       be less than 64 characters.";

/// The `message` of an error envelope.
fn error_message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// Seconds since the epoch, now.
fn now_secs() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_secs(),
    )
    .expect("the epoch seconds of now fit")
}

/// A `GetCredentials` call with `body`.
async fn get_credentials(router: &MultiServiceRouter, body: Value) -> (u16, Value) {
    call(router, "GetCredentials", body).await
}

/// The whole-second epoch value of `member`, which the wire must carry as a number with no
/// fractional part at all.
fn whole_second_member(case: &str, body: &Value, member: &str) -> i64 {
    let value = &body[member];
    value.as_i64().unwrap_or_else(|| {
        panic!(
            "case {case:?}: {member} must be a whole-second epoch number, got {value} in {body}"
        )
    })
}

// ---------------------------------------------------------------------------
// Rule 1: the two instants a success carries.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn both_reported_instants_are_whole_seconds_and_the_refresh_is_ahead_of_the_response() {
    let router = emulator();
    create_namespace(&router, "instants-ns").await;
    create_workgroup(&router, "instants-wg", "instants-ns").await;

    // (case, what the request carries beyond the workgroup name, the lifetime it must get)
    let rows: Vec<(&str, Value, i64)> = vec![
        ("no lifetime named", json!({}), DURATION_DEFAULT),
        (
            "the shortest documented lifetime",
            json!({ "durationSeconds": DURATION_MIN }),
            DURATION_MIN,
        ),
        (
            "a lifetime inside the window",
            json!({ "durationSeconds": 1800 }),
            1800,
        ),
        (
            "the longest documented lifetime",
            json!({ "durationSeconds": DURATION_MAX }),
            DURATION_MAX,
        ),
        (
            "a database named",
            json!({ "dbName": "analytics" }),
            DURATION_DEFAULT,
        ),
        (
            "a database and a lifetime named",
            json!({ "dbName": "Dev_1", "durationSeconds": 2700 }),
            2700,
        ),
    ];

    for (case, extra, lifetime) in rows {
        let mut request = json!({ "workgroupName": "instants-wg" });
        if let (Some(object), Some(extra)) = (request.as_object_mut(), extra.as_object()) {
            for (member, value) in extra {
                object.insert(member.clone(), value.clone());
            }
        }

        let before = now_secs();
        let (status, body) = get_credentials(&router, request).await;
        assert_eq!(status, 200, "case {case:?}: got {status} with {body}");
        let after = now_secs();

        // Neither instant carries a sub-second fraction: each is an epoch-seconds number
        // whose value is a whole second.
        let expiration = whole_second_member(case, &body, "expiration");
        let next_refresh = whole_second_member(case, &body, "nextRefreshTime");

        // The expiry is the lifetime past the issuance second the response was produced in.
        assert!(
            expiration >= before + lifetime - SKEW_SECONDS
                && expiration <= after + lifetime + SKEW_SECONDS,
            "case {case:?}: expected the password to expire {lifetime}s past the call (around \
             {}), got {expiration}",
            before + lifetime
        );

        // The authorization holds until that expiry, so the next refresh falls due there —
        // and is therefore still ahead of the response a client reads it from.
        assert_eq!(
            next_refresh, expiration,
            "case {case:?}: expected the next refresh at the expiry of the authorization \
             ({expiration}), got {next_refresh}"
        );
        assert!(
            next_refresh > after,
            "case {case:?}: expected a refresh instant still ahead of the response (after \
             {after}), got {next_refresh}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2: the documented grammar of the database name.
// ---------------------------------------------------------------------------

/// The values rule 2 refuses, each breaking one part of the documented grammar: the
/// first-character rule, the character class, and the colon and slash the same
/// documentation calls out.
fn names_outside_the_grammar() -> Vec<(&'static str, String)> {
    vec![
        ("a leading digit", "9analytics".to_string()),
        ("only digits", "2026".to_string()),
        ("a leading underscore", "_analytics".to_string()),
        ("a leading hyphen", "-analytics".to_string()),
        ("a leading dot", ".analytics".to_string()),
        ("a colon", "dev:main".to_string()),
        ("a slash", "dev/main".to_string()),
        ("a backslash", "dev\\main".to_string()),
        ("a space", "data warehouse".to_string()),
        ("a quote", "dev'".to_string()),
        ("a dollar sign", "dev$1".to_string()),
        ("a hash", "dev#1".to_string()),
        ("a percent sign", "dev%".to_string()),
        ("a non-ASCII letter", "dév".to_string()),
        (
            "at the documented maximum, with a character outside the class",
            format!("d{}", "!".repeat(DB_NAME_MAX_LENGTH - 1)),
        ),
    ]
}

/// The values rule 2 serves, spanning what the grammar DOES admit: either case, every
/// punctuation character the documentation lists, and both documented length bounds.
fn names_inside_the_grammar() -> Vec<(&'static str, String)> {
    vec![
        ("the shortest the bounds admit", "d".to_string()),
        ("an ordinary database name", "analytics".to_string()),
        ("mixed case", "Warehouse".to_string()),
        ("every admitted punctuation character", "d_e+f.g@h-i".to_string()),
        ("digits after the first letter", "dev2026".to_string()),
        (
            "at the documented maximum",
            format!("d{}", "e".repeat(DB_NAME_MAX_LENGTH - 1)),
        ),
    ]
}

#[tokio::test]
async fn a_database_name_outside_the_documented_grammar_is_refused_naming_the_rule() {
    let router = emulator();
    create_namespace(&router, "grammar-ns").await;
    create_workgroup(&router, "grammar-wg", "grammar-ns").await;

    for (case, value) in names_outside_the_grammar() {
        assert!(
            (1..=DB_NAME_MAX_LENGTH).contains(&value.chars().count()),
            "case {case:?}: the row must be a length the API takes, got {}",
            value.chars().count()
        );
        let (status, body) = get_credentials(
            &router,
            json!({ "workgroupName": "grammar-wg", "dbName": value }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?} on {value:?}: got {status} with {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message, DB_NAME_GRAMMAR_REFUSAL,
            "case {case:?} on {value:?}: got {message:?}"
        );
        assert!(
            !message.contains(value.as_str()),
            "case {case:?}: the refusal must state the rule, not echo the value, got {message:?}"
        );
        // Nothing was issued, so no success member of this operation is in the answer.
        for member in ["dbUser", "dbPassword", "expiration", "nextRefreshTime"] {
            assert_eq!(
                body.get(member),
                None,
                "case {case:?}: a refused request carries no {member}, got {body}"
            );
        }
    }
}

#[tokio::test]
async fn a_database_name_inside_the_documented_grammar_is_issued_credentials() {
    let router = emulator();
    create_namespace(&router, "admitted-ns").await;
    create_workgroup(&router, "admitted-wg", "admitted-ns").await;

    for (case, value) in names_inside_the_grammar() {
        let (status, body) = get_credentials(
            &router,
            json!({ "workgroupName": "admitted-wg", "dbName": value }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?} on {value:?}: a name the grammar admits must be served, got {status} \
             with {body}"
        );
        assert!(
            body["dbPassword"].as_str().is_some_and(|password| !password.is_empty()),
            "case {case:?} on {value:?}: expected a minted password, got {body}"
        );
    }
}

#[tokio::test]
async fn a_database_name_wrong_in_both_ways_is_refused_for_its_length_first() {
    // A value the API will not take for its LENGTH is refused as that, with the length and
    // the bounds, whatever else it is made of: the length is judged before the grammar, as
    // it is for every other parameter of this operation.
    let router = emulator();
    create_namespace(&router, "precedence-ns").await;
    create_workgroup(&router, "precedence-wg", "precedence-ns").await;

    for (case, value) in [
        ("the empty value", String::new()),
        (
            "one character past the maximum, with a leading digit",
            format!("9{}", "d".repeat(DB_NAME_MAX_LENGTH)),
        ),
        (
            "far past the maximum, outside the character class",
            "/".repeat(600),
        ),
    ] {
        let (status, body) = get_credentials(
            &router,
            json!({ "workgroupName": "precedence-wg", "dbName": value }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "Invalid length for parameter dbName, value: {}, valid min length: 1, valid max \
                 length: {DB_NAME_MAX_LENGTH}",
                value.chars().count()
            ),
            "case {case:?}: got {body}"
        );
    }
}
