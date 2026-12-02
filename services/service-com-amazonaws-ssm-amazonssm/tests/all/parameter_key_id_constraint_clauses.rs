// SPDX-License-Identifier: CC0-1.0

//! WHICH constraints a refusal of the key a `SecureString` is sealed under states, in WHICH
//! ORDER, and with WHICH expression — end to end over the front door.
//!
//! The rule under test: **a value that breaks SEVERAL constraints of one member is refused
//! with one clause per constraint it broke, in the order the service states that member's
//! shape's set — for this key identifier the expression first, then the length ceiling, then
//! the floor — and a `@pattern` clause quotes the expression the service PUBLISHES for the
//! shape, which here is the text the model declares, the whole-value pair included.**
//!
//! The rows differ along WHICH of the shape's constraints the submitted value breaks (both at
//! once, the expression alone, the ceiling alone, the expression and the ceiling together),
//! and they sit on each published bound and one character past it. Beside them a key the
//! whole set admits is written and read back, and a well-formed key naming nothing is refused
//! as the state class it is rather than as a constraint — so a handler that refused every
//! `KeyId`, or one that stated the set in any other order, fails here.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router.

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, kms_key_with_alias, router_with_kms};

/// The expression the service publishes for the key identifier, which is the text the model
/// declares — the whole-value pair included
/// (`smithy_query(query="shape", shape="ParameterKeyId")`: `length 1..256`,
/// `pattern ^([a-zA-Z0-9:/_-]+)$`).
const KEY_ID_EXPRESSION: &str = "^([a-zA-Z0-9:/_-]+)$";

/// The least characters a key identifier may carry (`ParameterKeyId`'s `@length` minimum).
const KEY_ID_MIN_LENGTH: usize = 1;

/// The most characters a key identifier may carry (`ParameterKeyId`'s `@length` maximum).
const KEY_ID_MAX_LENGTH: usize = 256;

/// The prefix an alias of a KMS key is written with, which every row that names one shares.
const ALIAS_PREFIX: &str = "alias/";

/// The envelope a refusal carries around its clauses, as the framework writes it.
fn envelope(clauses: &[String]) -> String {
    match clauses {
        [only] => format!("1 validation error detected: {only}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// A clause quoting the value it refused.
fn quoted_clause(value: &str, member: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// The requirement a clause states for a value outside an expression.
fn pattern_requirement(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The requirement a clause states for a value longer than a ceiling.
fn max_length_requirement(bound: usize) -> String {
    format!("Member must have length less than or equal to {bound}")
}

/// The requirement a clause states for a value shorter than a floor.
fn min_length_requirement(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}

/// An alias of exactly `length` characters, built from the character run the expression
/// admits so that only the LENGTH of the value can be what a row is about.
fn alias_of_length(length: usize) -> String {
    let filler = length.saturating_sub(ALIAS_PREFIX.len());
    format!("{ALIAS_PREFIX}{}", "k".repeat(filler))
}

/// A put of a `SecureString` naming `key_id`.
fn put_naming(name: &str, key_id: &str) -> Value {
    json!({ "Name": name, "Type": "SecureString", "Value": "seal-me", "KeyId": key_id })
}

/// RULE: every constraint of the shape the submitted value broke is stated, the expression
/// first, then the ceiling, then the floor — and the expression is quoted as the service
/// publishes it, its anchors included.
#[tokio::test]
async fn a_key_id_states_each_broken_constraint_in_the_services_order() {
    let router = router_with_kms();

    // (case, the `KeyId` the put names, the clauses the refusal states, in order)
    let cases: Vec<(&str, String, Vec<String>)> = vec![
        (
            "an empty key id, which breaks the expression and the floor at once",
            String::new(),
            vec![
                pattern_requirement(KEY_ID_EXPRESSION),
                min_length_requirement(KEY_ID_MIN_LENGTH),
            ],
        ),
        (
            "a key id carrying a space, which the expression alone refuses",
            format!("{ALIAS_PREFIX}custom key"),
            vec![pattern_requirement(KEY_ID_EXPRESSION)],
        ),
        (
            "a key id carrying a character outside the run, inside both bounds",
            format!("{ALIAS_PREFIX}custom-key!"),
            vec![pattern_requirement(KEY_ID_EXPRESSION)],
        ),
        (
            "a key id one character past the ceiling, which the expression admits",
            alias_of_length(KEY_ID_MAX_LENGTH + 1),
            vec![max_length_requirement(KEY_ID_MAX_LENGTH)],
        ),
        (
            "a key id past the ceiling that the expression also refuses",
            format!("{}!", alias_of_length(KEY_ID_MAX_LENGTH)),
            vec![
                pattern_requirement(KEY_ID_EXPRESSION),
                max_length_requirement(KEY_ID_MAX_LENGTH),
            ],
        ),
    ];

    for (case, key_id, requirements) in cases {
        let clauses: Vec<String> = requirements
            .iter()
            .map(|requirement| quoted_clause(&key_id, "keyId", requirement))
            .collect();
        let body = put_naming("/key-id/clauses", &key_id);
        let (status, response) = call(&router, "PutParameter", &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the put is refused, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {response}"
        );
        let expected = envelope(&clauses);
        let stated = error_message(&response);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// RULE, the other side of it: a value the whole set admits is no constraint refusal at all.
/// A key the set admits AND this endpoint holds is served and read back, and one the set
/// admits that names no key is refused as the state class it is — with no clause about the
/// member.
#[tokio::test]
async fn a_key_id_inside_the_published_set_is_no_constraint_refusal() {
    let router = router_with_kms();

    // An alias at the ceiling the set states, pointed at a key KMS itself created.
    let longest = alias_of_length(KEY_ID_MAX_LENGTH);
    assert_eq!(
        longest.chars().count(),
        KEY_ID_MAX_LENGTH,
        "the row at the ceiling is {KEY_ID_MAX_LENGTH} characters, got {}",
        longest.chars().count()
    );
    kms_key_with_alias(&router, &longest).await;
    let name = "/key-id/at-the-ceiling";
    let (status, written) = call(&router, "PutParameter", &put_naming(name, &longest)).await;
    assert_eq!(
        status, 200,
        "case a key id at the ceiling: the put is served, got {status} {written}"
    );
    let (status, read) = call(
        &router,
        "GetParameter",
        &json!({ "Name": name, "WithDecryption": true }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case a key id at the ceiling: the parameter reads back, got {status} {read}"
    );
    assert_eq!(
        read["Parameter"]["Value"],
        json!("seal-me"),
        "case a key id at the ceiling: the sealed value round-trips, got {read}"
    );

    // Inside the set and naming no key: the state class, with no clause about the member.
    for (case, key_id) in [
        ("a key id at the floor", "k".repeat(KEY_ID_MIN_LENGTH)),
        ("a key id naming no key", format!("{ALIAS_PREFIX}absent")),
    ] {
        let body = put_naming("/key-id/absent", &key_id);
        let (status, response) = call(&router, "PutParameter", &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a key nothing holds refuses the put, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            "InvalidKeyId",
            "case {case:?}: expected the key-state class, got {response}"
        );
        let stated = error_message(&response);
        assert!(
            !stated.contains("failed to satisfy constraint"),
            "case {case:?}: a value inside the set states no constraint clause, got {stated:?}"
        );
    }
}
