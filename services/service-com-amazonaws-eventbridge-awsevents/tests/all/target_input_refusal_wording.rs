// SPDX-License-Identifier: CC0-1.0

//! HOW `PutTargets` words the refusal of a target whose input is text that states
//! no JSON document — end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`
//! with Amazon SQS on the same engine, so the refusal is read exactly as a client
//! reads it.
//!
//! The RULE asserted here: a target member that has to hold a JSON document —
//! `Input`, "valid JSON text passed to the target" (`Target$Input`), and an
//! `InputTransformer`'s `InputTemplate`, "valid JSON with variables in quotes or
//! out" (`InputTransformer$InputTemplate`) — holding text that does not PARSE is
//! refused `ValidationException` (HTTP 400) whose message carries the parser's own
//! account of the text it read and where in it the reading stopped,
//! `[Source: (String)"<the text read>"; line: <line>, column: <column>]`, under
//! the lead-in the service words that member with:
//!
//! * `Input` is read AS SUBMITTED — it carries no placeholder for anything to
//!   stand in for — and the refusal reads
//!   `JSON syntax error in input for target <Id>: <account>`;
//! * an `InputTemplate` is read with every placeholder its `InputPathsMap`
//!   declares standing for the value that fills it, and the refusal reads
//!   `Invalid InputTemplate for target <Id> : <account>.`
//!
//! so a client that classifies the refusal by its message tells WHICH member of
//! WHICH target was rejected, and where its text stopped being a document. Neither
//! refusal stores anything: the rule keeps the targets it already carried.
//!
//! The table spans the class rather than the one recorded case: the rows differ
//! along the MEMBER the text was submitted under, along WHY the text is no
//! document (a bare sentence, a single unquoted word, a structure never closed, a
//! document with text after it, a placeholder standing where an object's key does),
//! along WHERE in the text the reading stops (the first character, a column inside
//! it, its end), along how many placeholders the template declares, and along the
//! `Id` the request gave the target — which is the message's own variable part.

use serde_json::{json, Value};

use crate::target_dispatch::{emulator, events, given_queue, given_rule, Emulator};

/// The rule every row below upserts a target on, and the id of the target it
/// already carries — which a refused request has to leave exactly as it was.
const RULE: &str = "input-refusal-wording";
const KEPT_TARGET_ID: &str = "kept";

/// The wire error code (`__type`), without its namespace.
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
}

/// The `message` member of a failure body.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Which member the row's text is submitted under, and so which lead-in the
/// refusal carries.
enum Member {
    /// `Input`, read as submitted.
    Input,
    /// An `InputTransformer`, whose `InputTemplate` is read with each placeholder
    /// its `InputPathsMap` declares standing for the value that fills it. The
    /// paths are the map this row declares.
    Template(&'static [(&'static str, &'static str)]),
}

/// One row: what is submitted, under which member, the text a parser reads it as,
/// and where that reading stops.
struct Row {
    case: &'static str,
    /// The `Id` the request gives the target, which the refusal names.
    target_id: &'static str,
    member: Member,
    /// The text the member carries, as the request writes it.
    text: &'static str,
    /// The text a parser reads that as — the template with its placeholders
    /// filled, or the `Input` as it stands.
    read: &'static str,
    /// The line and column the reading stopped at.
    line: u32,
    column: u32,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded case: a bare sentence under `Input`, whose very first
            // character is no JSON value at all.
            case: "a bare sentence under Input",
            target_id: "t1",
            member: Member::Input,
            text: "sim2real not json",
            read: "sim2real not json",
            line: 1,
            column: 1,
        },
        Row {
            case: "a single unquoted word under Input",
            target_id: "word",
            member: Member::Input,
            text: "plain",
            read: "plain",
            line: 1,
            column: 1,
        },
        Row {
            // The reading stops INSIDE the text rather than at its first
            // character: the object is never closed.
            case: "an object never closed under Input",
            target_id: "unclosed",
            member: Member::Input,
            text: "{\"a\": 1",
            read: "{\"a\": 1",
            line: 1,
            column: 7,
        },
        Row {
            case: "a document with text after it under Input",
            target_id: "trailing",
            member: Member::Input,
            text: "{\"a\": 1} and more",
            read: "{\"a\": 1} and more",
            line: 1,
            column: 10,
        },
        Row {
            // The recorded case: a bare sentence whose two declared placeholders
            // are read as the values that fill them.
            case: "a bare sentence carrying two placeholders under InputTemplate",
            target_id: "text",
            member: Member::Template(&[("id", "$.detail.id"), ("who", "$.detail.who")]),
            text: "order <id> by <who>",
            read: "order null by null",
            line: 1,
            column: 1,
        },
        Row {
            case: "a placeholder standing where an object's key does",
            target_id: "key",
            member: Member::Template(&[("who", "$.detail.who")]),
            text: "{<who>: \"v\"}",
            read: "{null: \"v\"}",
            line: 1,
            column: 2,
        },
        Row {
            case: "an object never closed under InputTemplate",
            target_id: "open-object",
            member: Member::Template(&[("who", "$.detail.who")]),
            text: "{\"who\": <who>",
            read: "{\"who\": null",
            line: 1,
            column: 12,
        },
    ]
}

/// The parser's account of a text that stopped being a document at `line` /
/// `column`, as every one of these refusals carries it.
fn account(read: &str, line: u32, column: u32) -> String {
    format!("[Source: (String)\"{read}\"; line: {line}, column: {column}]")
}

/// The whole message the row's refusal carries: the member's own lead-in and that
/// account.
fn expected(row: &Row) -> String {
    let account = account(row.read, row.line, row.column);
    match row.member {
        Member::Input => {
            format!(
                "JSON syntax error in input for target {}: {account}",
                row.target_id
            )
        }
        Member::Template(_) => {
            format!(
                "Invalid InputTemplate for target {} : {account}.",
                row.target_id
            )
        }
    }
}

/// The members the row's target carries beside its ARN.
fn submitted(row: &Row) -> Value {
    match row.member {
        Member::Input => json!({ "Input": row.text }),
        Member::Template(paths) => {
            let mut target = json!({ "InputTransformer": { "InputTemplate": row.text } });
            if !paths.is_empty() {
                let mut map = serde_json::Map::new();
                for (key, path) in paths {
                    map.insert((*key).to_string(), json!(path));
                }
                target["InputTransformer"]["InputPathsMap"] = Value::Object(map);
            }
            target
        }
    }
}

/// Upsert the row's target on the rule, and answer what `PutTargets` said.
async fn put_target(emulator: &Emulator, row: &Row, arn: &str) -> (u16, Value) {
    let mut target = json!({ "Id": row.target_id, "Arn": arn });
    for (name, value) in submitted(row).as_object().cloned().unwrap_or_default() {
        target[name] = value;
    }
    events(
        emulator,
        "PutTargets",
        &json!({ "Rule": RULE, "Targets": [target] }),
    )
    .await
}

/// The ids of the targets the rule carries.
async fn stored_ids(emulator: &Emulator) -> Vec<String> {
    let (status, listed) = events(emulator, "ListTargetsByRule", &json!({ "Rule": RULE })).await;
    assert_eq!(status, 200, "ListTargetsByRule answered {status} {listed}");
    listed["Targets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|target| target["Id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// RULE: the refusal of a target input that states no JSON document carries the
/// parser's account of the text it read under the lead-in the member is worded
/// with.
#[tokio::test]
async fn a_target_input_that_states_no_document_is_refused_with_the_parsers_account() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator();
        let (_, arn) = given_queue(&emulator, "input-refusal-target").await;
        given_rule(
            &emulator,
            RULE,
            json!([{ "Id": KEPT_TARGET_ID, "Arn": arn }]),
        )
        .await;

        let (status, body) = put_target(&emulator, &row, &arn).await;

        assert_eq!(
            status, 400,
            "case {case:?}: expected the text {:?} to be refused, got {status} {body}",
            row.text
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        let expected = expected(&row);
        assert_eq!(
            message(&body),
            expected,
            "case {case:?}: expected the message {expected:?}, got {:?}",
            message(&body)
        );
        let ids = stored_ids(&emulator).await;
        assert_eq!(
            ids,
            vec![KEPT_TARGET_ID.to_string()],
            "case {case:?}: a refused request leaves the rule's targets alone, got {ids:?}"
        );
    }
}

/// RULE: the account quotes the text a parser READ, so the same sentence refused
/// under either member is quoted the same way — and the lead-ins still tell the
/// two refusals apart, which is what a client classifying by message needs.
#[tokio::test]
async fn the_two_refusals_quote_one_text_under_their_own_lead_ins() {
    let sentence = "states no document";
    let emulator = emulator();
    let (_, arn) = given_queue(&emulator, "one-text-target").await;
    given_rule(
        &emulator,
        RULE,
        json!([{ "Id": KEPT_TARGET_ID, "Arn": arn }]),
    )
    .await;

    let under_input = Row {
        case: "the sentence under Input",
        target_id: "shared",
        member: Member::Input,
        text: sentence,
        read: sentence,
        line: 1,
        column: 1,
    };
    let under_template = Row {
        case: "the sentence under InputTemplate",
        target_id: "shared",
        member: Member::Template(&[]),
        text: sentence,
        read: sentence,
        line: 1,
        column: 1,
    };
    let mut reported = Vec::new();
    for row in [&under_input, &under_template] {
        let (status, body) = put_target(&emulator, row, &arn).await;
        assert_eq!(
            status, 400,
            "case {:?}: expected the sentence to be refused, got {status} {body}",
            row.case
        );
        assert_eq!(
            message(&body),
            expected(row),
            "case {:?}: expected {:?}, got {:?}",
            row.case,
            expected(row),
            message(&body)
        );
        reported.push(message(&body).to_string());
    }
    let quoted = account(sentence, 1, 1);
    for (row, reported) in [&under_input, &under_template].iter().zip(&reported) {
        assert!(
            reported.ends_with(&quoted) || reported.ends_with(&format!("{quoted}.")),
            "case {:?}: expected the account {quoted:?} at the end of {reported:?}",
            row.case
        );
    }
    assert_ne!(
        reported[0], reported[1],
        "the two members are worded differently, got {reported:?} for both"
    );
}
