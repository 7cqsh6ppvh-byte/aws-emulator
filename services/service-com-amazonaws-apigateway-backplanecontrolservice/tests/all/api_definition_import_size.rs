// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SIZE of the API DEFINITION `ImportRestApi` and `PutRestApi` read:
//! how large a `body` the two operations take, and what the refusal of one past that states.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client sees,
//! not what a handler returns.
//!
//! THE RULE UNDER TEST, one level above the recorded case (one document, one length):
//!
//! > The `body` of `ImportRestApi` and of `PutRestApi` is an API definition file, whose
//! > maximum size API Gateway publishes as 6 MB (6291456 bytes) — "the maximum size of the API
//! > definition file is 6MB" (`ImportRestApi$body`). A definition up to that size is imported:
//! > the API is created, or the addressed one overwritten, from the document's own text. One
//! > byte past it is `BadRequestException` carrying API Gateway's own fixed sentence, with no
//! > value of the request in it, and no API is created and no existing API is modified.
//!
//! The rows span what the rule generalises over: the document's SIZE (a small one, half the
//! limit, one byte short of it, exactly at it, one byte past it, well past it) and the
//! OPERATION the document arrives on — the import that creates an API and the put that
//! overwrites one — because one published limit cannot differ by the call that carries the
//! document. The bulk of a row's document is a `description` of its one operation, so a row's
//! size is the document's own text rather than a resource tree the API could not hold.

use serde_json::Value;

use service_com_amazonaws_apigateway_backplanecontrolservice::ops::put_rest_api::{
    DEFINITION_TOO_LARGE, MAX_DEFINITION_BYTES,
};

use crate::rest_api_import::put_definition;
use crate::rest_api_lifecycle::{
    assert_failure, create_api, page_items, resource_paths, string_member, Answer, Gateway,
};

/// The error shape a refused import carries.
const BAD_REQUEST: &str = "BadRequestException";

/// The path the imported definition declares one operation under.
const IMPORTED_PATH: &str = "/pets";

/// An OpenAPI 3 document of exactly `bytes` bytes: one `GET` operation on [`IMPORTED_PATH`]
/// with a `MOCK` integration, its `description` padded out to fill the rest.
///
/// The padding is part of the document's TEXT, so a row is sized by the definition it sends
/// and not by the number of resources it declares.
fn definition(title: &str, bytes: usize) -> String {
    let document = |padding: &str| {
        format!(
            "{{\"openapi\": \"3.0.1\", \"info\": {{\"title\": \"{title}\", \"version\": \
             \"1\"}}, \"paths\": {{\"{IMPORTED_PATH}\": {{\"get\": {{\"description\": \
             \"{padding}\", \"responses\": {{\"200\": {{\"description\": \"ok\"}}}}, \
             \"x-amazon-apigateway-integration\": {{\"type\": \"mock\"}}}}}}}}}}"
        )
    };
    let empty = document("").len();
    assert!(
        bytes >= empty,
        "a definition of {bytes} bytes cannot be written: the document itself takes {empty}"
    );
    let built = document(&"p".repeat(bytes - empty));
    assert_eq!(
        built.len(),
        bytes,
        "a definition of {bytes} bytes must measure {bytes}"
    );
    built
}

/// One row: what it is called, how many bytes its document is, and whether it is imported.
struct Row {
    case: &'static str,
    bytes: usize,
    imported: bool,
}

/// The sizes the rule generalises over, each as a row.
const ROWS: &[Row] = &[
    Row {
        case: "a small definition",
        bytes: 1024,
        imported: true,
    },
    Row {
        case: "a definition at half the published limit",
        bytes: MAX_DEFINITION_BYTES / 2,
        imported: true,
    },
    Row {
        case: "a definition one byte short of the published limit",
        bytes: MAX_DEFINITION_BYTES - 1,
        imported: true,
    },
    Row {
        case: "a definition exactly at the published limit",
        bytes: MAX_DEFINITION_BYTES,
        imported: true,
    },
    Row {
        case: "a definition one byte past the published limit",
        bytes: MAX_DEFINITION_BYTES + 1,
        imported: false,
    },
    Row {
        case: "a definition well past the published limit",
        bytes: MAX_DEFINITION_BYTES + 64 * 1024,
        imported: false,
    },
];

/// `ImportRestApi` with `body` sent verbatim.
async fn import_rest_api(gateway: &Gateway, body: &str) -> Answer {
    gateway.call_raw("POST", "/restapis?mode=import", body).await
}

/// The names of the APIs the account holds.
async fn api_names(gateway: &Gateway, case: &str) -> Vec<String> {
    page_items(&gateway.call("GET", "/restapis", None).await.body, case)
        .iter()
        .map(|item| string_member(item, "name", case))
        .collect()
}

/// Assert `answer` refuses the definition with API Gateway's fixed sentence.
fn assert_refused(answer: &Answer, case: &str) {
    assert_failure(answer, 400, BAD_REQUEST, case);
    let message = answer.body["message"].as_str().unwrap_or_default();
    assert_eq!(
        message, DEFINITION_TOO_LARGE,
        "case {case}: expected the refusal {DEFINITION_TOO_LARGE:?}, got {message:?}"
    );
}

#[tokio::test]
async fn an_imported_definition_is_read_up_to_the_published_import_size() {
    for row in ROWS {
        // One emulator per row: a row that creates an API must not change what the next
        // row sees.
        let gateway = Gateway::new();
        let title = "imported";
        let body = definition(title, row.bytes);
        let before = api_names(&gateway, row.case).await;
        let answer = import_rest_api(&gateway, &body).await;
        if row.imported {
            assert_eq!(
                answer.status, 201,
                "case {}: expected the definition of {} bytes to be imported, got {} with \
                 {:?}",
                row.case, row.bytes, answer.status, answer.body
            );
            // The document's own title is the API's name, and its one path is a resource of
            // the created API: the import is read from the document rather than reported.
            let created = string_member(&answer.body, "id", row.case);
            assert_eq!(
                answer.body["name"],
                Value::String(title.to_string()),
                "case {}: expected the document's title as the API name, got {:?}",
                row.case,
                answer.body["name"]
            );
            let paths = resource_paths(&gateway, &created).await;
            assert_eq!(
                paths,
                vec!["/".to_string(), IMPORTED_PATH.to_string()],
                "case {}: expected the document's resource tree, got {paths:?}",
                row.case
            );
            continue;
        }
        assert_refused(&answer, row.case);
        let after = api_names(&gateway, row.case).await;
        assert_eq!(
            after, before,
            "case {}: a refused import must create no API, expected {before:?}, got {after:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn an_overwriting_definition_is_read_up_to_the_published_import_size() {
    for row in ROWS {
        let gateway = Gateway::new();
        let (api, _root) = create_api(&gateway, "overwritten").await;
        let body = definition("overwritten by the put", row.bytes);
        let before = resource_paths(&gateway, &api).await;
        let answer = put_definition(&gateway, &api, Some("overwrite"), false, &body).await;
        if row.imported {
            assert_eq!(
                answer.status, 200,
                "case {}: expected the definition of {} bytes to overwrite the API, got {} \
                 with {:?}",
                row.case, row.bytes, answer.status, answer.body
            );
            let paths = resource_paths(&gateway, &api).await;
            assert_eq!(
                paths,
                vec!["/".to_string(), IMPORTED_PATH.to_string()],
                "case {}: expected the document's resource tree, got {paths:?}",
                row.case
            );
            continue;
        }
        assert_refused(&answer, row.case);
        let after = resource_paths(&gateway, &api).await;
        assert_eq!(
            after, before,
            "case {}: a refused put must modify no API, expected {before:?}, got {after:?}",
            row.case
        );
    }
}
