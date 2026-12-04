// SPDX-License-Identifier: CC0-1.0

//! What a deployed stage answers a request whose own PAYLOAD a mapping template could not
//! read, end to end over the wire.
//!
//! RULE: a template of the INTEGRATION REQUEST is rendered from the method request, so whose
//! fault an unrendered template is decides the class of the answer. A template that could not
//! read the payload THE CALLER SENT — a body that is no document its `$input.json`/`$input.path`
//! can query — is the caller's error: `400`, `x-amzn-ErrorType: BadRequestException` and the
//! sentence API Gateway refuses a payload it could not process with, so an SDK fails fast
//! instead of retrying a request that can never succeed. A template this api's own records
//! cannot be rendered into is the api's error, which is the `500` its
//! `API_CONFIGURATION_ERROR` gateway response carries; and a template of the RESPONSE reads the
//! payload the BACKEND answered, which no caller sent, so a failure there stays the api's.
//!
//! The rows vary what the rule generalises over: WHETHER the body is a document at all, whether
//! the template READS it, WHICH side of the call the template is on, and what else can leave a
//! template unrendered. One method per row on its own path, one deployment, so the rows differ
//! only in what the rule turns on.

use serde_json::json;

use crate::execute_api_data_plane::{
    deploy, integration_response, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{create_api, resource_under, Gateway};
use crate::stage_request_validation::{invoke, Invoked, JSON, STAGE};

/// The sentence and the class API Gateway refuses a payload it could not process with, and the
/// body that carries it.
const COULD_NOT_PROCESS: &str = r#"{"message": "Could not process payload"}"#;
const BAD_REQUEST: &str = "BadRequestException";

/// The api's own answer for a template IT cannot be rendered into, and the class of it.
const CONFIGURATION_ERROR: &str = r#"{"message": "Internal server error"}"#;
const SERVER_FAULT: &str = "InternalServerErrorException";

/// A JSON document, and the same document with its last bytes missing — which is what a client
/// that was cut off sends.
const WHOLE: &str = r#"{"id":"a1","qty":2}"#;
const TRUNCATED: &str = r#"{"id":"a1","qty":"#;

/// One row: the templates the method carries, the body the request sends, and the answer.
struct Row {
    case: &'static str,
    /// The path part the method sits on, which is also what the invoke addresses.
    path_part: &'static str,
    /// The integration's `requestTemplates` entry, which a `MOCK` answers verbatim.
    request_template: &'static str,
    /// The integration response's `responseTemplates` entry.
    response_template: &'static str,
    /// The body the request sends.
    body: &'static str,
    status: u16,
    /// The value of `x-amzn-ErrorType` the answer must carry, `None` for a served row.
    error_type: Option<&'static str>,
    /// The body the caller is served, verbatim.
    answered: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "a request template that queries a payload that is no document",
        path_part: "truncated",
        request_template: r#"{"statusCode": 200, "id": "$input.path('$.id')"}"#,
        response_template: r#"{"id":"$input.path('$.id')"}"#,
        body: TRUNCATED,
        status: 400,
        error_type: Some(BAD_REQUEST),
        answered: COULD_NOT_PROCESS,
    },
    Row {
        case: "the same template over a payload that IS a document",
        path_part: "whole",
        request_template: r#"{"statusCode": 200, "id": "$input.path('$.id')"}"#,
        response_template: r#"{"id":"$input.path('$.id')"}"#,
        body: WHOLE,
        status: 200,
        error_type: None,
        answered: r#"{"id":"a1"}"#,
    },
    Row {
        case: "a template that reads no payload at all, whose request sent a broken one",
        path_part: "unread",
        request_template: r#"{"statusCode": 200, "stage": "$context.stage"}"#,
        response_template: r#"{"stage":"$input.path('$.stage')"}"#,
        body: TRUNCATED,
        status: 200,
        error_type: None,
        answered: r#"{"stage":"test"}"#,
    },
    Row {
        case: "a request template naming a variable outside the language, which is the api's",
        path_part: "unnamed",
        request_template: r#"{"statusCode": 200, "who": "$whatever.name"}"#,
        response_template: r#"{"who":"$input.path('$.who')"}"#,
        body: WHOLE,
        status: 500,
        error_type: Some(SERVER_FAULT),
        answered: CONFIGURATION_ERROR,
    },
    Row {
        // The RESPONSE template's payload is what the integration answered, which no caller
        // sent: a `MOCK` whose request template renders text that is no document leaves the
        // response template nothing to query, and that is the api's own error.
        case: "a response template over a backend payload that is no document",
        path_part: "answered",
        request_template: r#"{"statusCode": 200, "qty": "#,
        response_template: r#"{"qty":"$input.path('$.qty')"}"#,
        body: WHOLE,
        status: 500,
        error_type: Some(SERVER_FAULT),
        answered: CONFIGURATION_ERROR,
    },
];

/// Stand one row's method up: a `MOCK` whose request template is the row's and whose
/// integration response maps the answer through the row's response template.
async fn given_method(gateway: &Gateway, api: &str, root: &str, row: &Row) {
    let resource = resource_under(gateway, api, root, row.path_part).await;
    put_method(
        gateway,
        api,
        &resource,
        "POST",
        json!({ "authorizationType": "NONE" }),
    )
    .await;
    put_integration(
        gateway,
        api,
        &resource,
        "POST",
        json!({
            "type": "MOCK",
            "requestTemplates": { JSON: row.request_template },
            "passthroughBehavior": "NEVER",
        }),
    )
    .await;
    method_response(gateway, api, &resource, "POST", "200", json!({})).await;
    integration_response(
        gateway,
        api,
        &resource,
        "POST",
        "200",
        json!({
            "statusCode": "200",
            "responseTemplates": { JSON: row.response_template },
        }),
    )
    .await;
}

/// RULE: see the module docs — a template that could not read the payload the CALLER sent is a
/// client error, and every other unrendered template is the api's own.
#[tokio::test]
async fn a_payload_a_request_template_cannot_read_is_the_callers_error() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "request-template-payload-refusal").await;
    for row in ROWS {
        given_method(&gateway, &api, &root, row).await;
    }
    deploy(&gateway, &api, STAGE).await;

    for row in ROWS {
        let path = format!("/{STAGE}/{}", row.path_part);
        let answered: Invoked = invoke(
            &gateway,
            &api,
            "POST",
            &path,
            &[("content-type", JSON)],
            row.body,
        )
        .await;
        assert_eq!(
            answered.status, row.status,
            "case {:?} (POST {path}): expected HTTP {}, got {} with {:?}",
            row.case, row.status, answered.status, answered.body
        );
        assert_eq!(
            answered.error_type.as_deref(),
            row.error_type,
            "case {:?} (POST {path}): expected the class {:?}, got {:?}",
            row.case,
            row.error_type,
            answered.error_type
        );
        assert_eq!(
            answered.body, row.answered,
            "case {:?} (POST {path}): expected the body {:?}, got {:?}",
            row.case, row.answered, answered.body
        );
    }
}
