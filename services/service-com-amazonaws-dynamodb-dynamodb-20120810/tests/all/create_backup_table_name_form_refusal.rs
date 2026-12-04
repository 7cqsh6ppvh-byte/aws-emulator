// SPDX-License-Identifier: CC0-1.0

//! WHICH clauses a table-naming member outside the form a table NAME takes earns, over the
//! operations whose refusal of it is the request validator's own.
//!
//! THE RULE: the member that names a table admits either documented spelling — the bare name
//! or the table's ARN ("You can also provide the Amazon Resource Name (ARN) of the table in
//! this parameter", `CreateBackup$TableName`, which targets `TableArn` with `@length` 1..1024
//! per `smithy_query(query="operation", operation="CreateBackup")`) — so a value no spelling
//! of it can be is refused by EVERY rule it broke, one clause each inside the envelope that
//! counts them, at the lowerCamel path the request validator builds (`tableName`) with the
//! submitted value quoted. Which rules those are follows from the two spellings:
//!
//! * no spelling reaches below the 3 characters a table name must have, nor spells a bare name
//!   with a character outside `[a-zA-Z0-9_.-]`, so a value below the floor or outside the
//!   pattern is refused by those rules — by BOTH at once where it breaks both, which the empty
//!   value does;
//! * the longest value the member can carry is an ARN, so a value past a length is refused by
//!   the 1024 characters the member itself declares, while the 255 characters a table NAME may
//!   carry is diagnosed once the value has been read as a name.
//!
//! The rows span what the rule generalises over: the OPERATION (a backup of the table, a
//! continuous-backup description, a TTL description), and HOW the value fails — the empty
//! value, one character below the floor, a character the pattern excludes, both broken at
//! once, each published length bound and one past it. The BOUNDARY of the rule is read back
//! too: the operations that answer such a value with this service's own selector sentence
//! instead state that one clause (`crate::empty_table_name_names_no_table` owns that group),
//! and a value INSIDE the form breaks no constraint at all.
//!
//! Every call goes over the wire through the same `MultiServiceRouter` the emulator's front
//! doors use, from `crate::emulator`.

use serde_json::{json, Value};

use crate::emulator::{call, emulator, error_code, message, validation_envelope};

/// The clause the form states over `name`, at the path the validator reports the member under.
fn clause(name: &str, requirement: &str) -> String {
    format!("Value '{name}' at 'tableName' failed to satisfy constraint: {requirement}")
}

/// The floor a table name must reach, as the requirement phrase states it — 3 characters, the
/// `CreateTable$TableName` doc's own minimum.
fn below_the_floor() -> String {
    "Member must have length greater than or equal to 3".to_string()
}

/// The expression a bare table name must satisfy, stated unanchored as this service's
/// refusals word it (`[a-zA-Z0-9_.-]+`, the `CreateTable$TableName` doc's own pattern).
fn outside_the_pattern() -> String {
    "Member must satisfy regular expression pattern: [a-zA-Z0-9_.-]+".to_string()
}

/// The ceiling a table NAME may reach — 255 characters, diagnosed once the value has been read
/// as a name.
fn past_the_name() -> String {
    "Member must have length less than or equal to 255".to_string()
}

/// The ceiling the MEMBER declares — 1024 characters, the longest value it can carry, which is
/// a table's ARN (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#TableArn")`).
fn past_the_member() -> String {
    "Member must have length less than or equal to 1024".to_string()
}

/// The operations whose refusal of that member is the validator's own, each with the rest of a
/// request of its own so the only thing wrong with it is the name it carries.
fn validator_operations() -> Vec<(&'static str, Value)> {
    vec![
        ("CreateBackup", json!({"BackupName": "sim2real"})),
        ("DescribeContinuousBackups", json!({})),
        ("DescribeTimeToLive", json!({})),
    ]
}

/// `request` with `name` as the table it addresses.
fn naming(mut request: Value, name: &str) -> Value {
    request["TableName"] = json!(name);
    request
}

#[tokio::test]
async fn a_name_outside_the_form_is_refused_by_every_rule_it_broke() {
    let router = emulator();
    let at_the_name_ceiling = "b".repeat(255);
    let past_the_name_ceiling = "b".repeat(256);
    let at_the_member_ceiling = "b".repeat(1024);
    let past_the_member_ceiling = "b".repeat(1025);

    // (case, the submitted name, the clauses the refusal states in order).
    let names: Vec<(&str, &str, Vec<String>)> = vec![
        (
            "no name at all: below the floor AND outside the pattern, which admits no empty \
             value",
            "",
            vec![
                clause("", &below_the_floor()),
                clause("", &outside_the_pattern()),
            ],
        ),
        (
            "one character below the floor",
            "ab",
            vec![clause("ab", &below_the_floor())],
        ),
        (
            "below the floor and outside the pattern at once",
            "a!",
            vec![
                clause("a!", &below_the_floor()),
                clause("a!", &outside_the_pattern()),
            ],
        ),
        (
            "a character the pattern excludes, at a length the form admits",
            "bad name!",
            vec![clause("bad name!", &outside_the_pattern())],
        ),
        (
            "one character past the length a NAME may carry",
            past_the_name_ceiling.as_str(),
            vec![clause(&past_the_name_ceiling, &past_the_name())],
        ),
        (
            "at the length the MEMBER declares, past the one a name may carry",
            at_the_member_ceiling.as_str(),
            vec![clause(&at_the_member_ceiling, &past_the_name())],
        ),
        (
            "one character past the length the MEMBER declares",
            past_the_member_ceiling.as_str(),
            vec![clause(&past_the_member_ceiling, &past_the_member())],
        ),
    ];

    for (operation, request) in validator_operations() {
        for (case, name, clauses) in &names {
            let expected = validation_envelope(clauses);
            let (status, body) = call(&router, operation, naming(request.clone(), name)).await;
            let stated = message(&body);
            assert_eq!(
                (status, error_code(&body).as_str(), stated.as_str()),
                (400, "ValidationException", expected.as_str()),
                "case {case:?} ({operation}): expected {expected:?}, got {status} with \
                 {stated:?}"
            );
            // Never the PascalCase spelling of the member: the path a caller matches against
            // what it sent is the lowerCamel one the validator builds.
            assert!(
                !stated.contains("'TableName'"),
                "case {case:?} ({operation}): the refusal must name 'tableName', got {stated:?}"
            );
        }
    }

    // The other side of both length bounds: a name AT the floor and AT the ceiling a name may
    // carry breaks no rule of the form, so what is answered is about the TABLE — this endpoint
    // holds none under either name — and nothing about a constraint.
    for (case, name) in [
        ("a name at the form's floor", "abc"),
        (
            "a name at the length a name may carry",
            at_the_name_ceiling.as_str(),
        ),
    ] {
        for (operation, request) in validator_operations() {
            let (status, body) = call(&router, operation, naming(request, name)).await;
            let stated = message(&body);
            assert!(
                !stated.contains("failed to satisfy constraint"),
                "case {case:?} ({operation}): a name inside the form breaks no constraint, got \
                 {status} with {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_operations_that_check_the_selector_themselves_state_that_one_clause() {
    let router = emulator();

    // The boundary of the same rule: a value too short for the member to name a table is
    // answered by this service's own check of that selector on the operations that answer it —
    // the member as the model spells it on the wire, the floor the member declares and nothing
    // echoed — so the two groups are read back side by side rather than assumed alike.
    let selector = "1 validation error detected: Value at 'TableName' failed to satisfy \
                    constraint: Member must have length greater than or equal to 1";
    for (operation, request) in [
        ("DescribeTable", json!({})),
        ("DeleteTable", json!({})),
        ("Scan", json!({})),
    ] {
        let (status, body) = call(&router, operation, naming(request, "")).await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ValidationException", selector),
            "case \"an empty name\" ({operation}): expected {selector:?}, got {status} with \
             {body}"
        );
    }
}
