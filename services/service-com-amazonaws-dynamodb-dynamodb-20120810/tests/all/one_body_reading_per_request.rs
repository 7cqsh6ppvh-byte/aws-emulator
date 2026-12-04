// SPDX-License-Identifier: CC0-1.0

//! That the layers ahead of an operation answer about THIS request's body, however many of
//! them ask and whatever request came before.
//!
//! Several layers of the front door ask a question of the body a request carried before the
//! operation is served — whether the bytes are a document of this protocol, the datatype of an
//! attribute value standing under a member that words that defect itself, the form a table name
//! takes, the members the body states no value for, and which tables the request addressed for
//! the series it is counted into — and they all ask it of the same bytes. The body is therefore
//! read ONCE per request and the reading is shared, which is what keeps the cost of serving a
//! request a function of its SIZE rather than of how many layers ask about it.
//!
//! The rule this pins is the one such sharing can break: the answer a request gets is decided
//! by its OWN body. Each row below is a body that makes a different one of those layers answer,
//! and each is driven in several orders — the table in order, reversed, and each row twice in a
//! row — with rows whose bodies are the SAME LENGTH but different content next to each other, so
//! a reading taken from the request before would show up as a different answer. Every run of a
//! row must answer exactly what that row answers on its own.

use serde_json::{json, Value};

use crate::emulator::{call, describe_when_active, emulator, error_code, ok};

/// The table the rows address, and a second one so a row can name a table that is not there.
const TABLE: &str = "SharedBodyReading";

/// One row: a request, and the answer its own body earns — the HTTP status and the error code,
/// with `None` for a request this service serves.
struct Row {
    case: &'static str,
    operation: &'static str,
    body: Value,
    status: u16,
    code: Option<&'static str>,
}

/// The rows, one per layer that reads the body, with their lengths crossing: two bodies of the
/// same length, one served and one refused, sit beside each other.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a well-formed write",
            operation: "PutItem",
            body: json!({"TableName": TABLE, "Item": {"pk": {"S": "aa"}, "v": {"S": "one"}}}),
            status: 200,
            code: None,
        },
        Row {
            // The same length as the row above, with one attribute value carrying no datatype
            // at all: the member states that defect in a sentence of its own.
            case: "an item whose attribute value has no datatype",
            operation: "PutItem",
            body: json!({"TableName": TABLE, "Item": {"pk": {"S": "aa"}, "v": {}}}),
            status: 400,
            code: Some("ValidationException"),
        },
        Row {
            case: "an item whose attribute value carries two datatypes",
            operation: "PutItem",
            body: json!({"TableName": TABLE,
                         "Item": {"pk": {"S": "aa"}, "v": {"S": "x", "N": "1"}}}),
            status: 400,
            code: Some("ValidationException"),
        },
        Row {
            // A member stated as an explicit `null` states no value for it, which is the
            // absence the model's own `@required` rule is about.
            case: "a read stating its table as null",
            operation: "GetItem",
            body: json!({"TableName": Value::Null, "Key": {"pk": {"S": "aa"}}}),
            status: 400,
            code: Some("ValidationException"),
        },
        Row {
            // Text spelling a boolean literal where the model declares a boolean: the protocol
            // reads it in that form and the request is served.
            case: "a read whose boolean arrives as text",
            operation: "GetItem",
            body: json!({"TableName": TABLE, "Key": {"pk": {"S": "aa"}},
                         "ConsistentRead": "true"}),
            status: 200,
            code: None,
        },
        Row {
            case: "a read of a table whose name breaks the form a name takes",
            operation: "GetItem",
            body: json!({"TableName": "x", "Key": {"pk": {"S": "aa"}}}),
            status: 400,
            code: Some("ValidationException"),
        },
        Row {
            case: "a read of a table this account does not have",
            operation: "GetItem",
            body: json!({"TableName": "SharedBodyMissing", "Key": {"pk": {"S": "aa"}}}),
            status: 400,
            code: Some("ResourceNotFoundException"),
        },
        Row {
            case: "a batch whose one entry states neither a put nor a delete",
            operation: "BatchWriteItem",
            body: json!({"RequestItems": {TABLE: [{}]}}),
            status: 400,
            code: Some("ValidationException"),
        },
        Row {
            case: "a batch of two writes",
            operation: "BatchWriteItem",
            body: json!({"RequestItems": {TABLE: [
                {"PutRequest": {"Item": {"pk": {"S": "bb"}, "v": {"S": "two"}}}},
                {"PutRequest": {"Item": {"pk": {"S": "cc"}, "v": {"S": "three"}}}},
            ]}}),
            status: 200,
            code: None,
        },
        Row {
            case: "a body whose top-level value is not an object",
            operation: "PutItem",
            body: json!([]),
            status: 400,
            code: Some("SerializationException"),
        },
    ]
}

/// The answer one row earns, as the pair the assertions compare.
async fn answered(
    router: &smithy_server_runtime::MultiServiceRouter,
    row: &Row,
) -> (u16, Option<String>) {
    let (status, body) = call(router, row.operation, row.body.clone()).await;
    let code = (status != 200).then(|| error_code(&body));
    (status, code)
}

/// RULE: a request's answer is decided by its own body, whatever was served before it.
#[tokio::test]
async fn each_request_is_answered_from_its_own_body() {
    let router = table().await;
    let rows = rows();

    // What each row answers, with every other row ahead of it.
    let mut expected: Vec<(u16, Option<String>)> = Vec::new();
    for row in &rows {
        let (status, code) = answered(&router, row).await;
        assert_eq!(
            (status, code.as_deref()),
            (row.status, row.code),
            "case {:?}: expected {} {:?}, got {status} {code:?}",
            row.case,
            row.status,
            row.code
        );
        expected.push((status, code));
    }

    // The same rows in reverse, so every row is preceded by a different body than before.
    for (at, row) in rows.iter().enumerate().rev() {
        let answer = answered(&router, row).await;
        assert_eq!(
            answer, expected[at],
            "case {:?} with the rows reversed: expected {:?}, got {answer:?}",
            row.case, expected[at]
        );
    }

    // And each row twice in a row, which is the one order where a reading taken from the
    // request before would be the right one by accident.
    for (at, row) in rows.iter().enumerate() {
        for repeat in 0..2 {
            let answer = answered(&router, row).await;
            assert_eq!(
                answer, expected[at],
                "case {:?} run {repeat} twice in a row: expected {:?}, got {answer:?}",
                row.case, expected[at]
            );
        }
    }

    // The writes the served rows made are in the store, so the rows that were served really
    // were served and the refused ones stored nothing.
    for (key, stored) in [("aa", true), ("bb", true), ("cc", true), ("dd", false)] {
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": key}}, "ConsistentRead": true}),
        )
        .await;
        assert_eq!(
            read.get("Item").is_some(),
            stored,
            "case {key:?}: expected stored={stored}, got {read}"
        );
    }
}

/// The emulator with [`TABLE`] created and settled.
async fn table() -> smithy_server_runtime::MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}],
        }),
    )
    .await;
    describe_when_active(&router, "the table the rows address", TABLE).await;
    router
}
