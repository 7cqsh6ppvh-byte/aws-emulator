// SPDX-License-Identifier: CC0-1.0

//! The ENVELOPE a call the api's own configuration cannot serve is answered with, and what the
//! execution log says about it.
//!
//! RULE: a call the api's records cannot serve — a mapping template this emulator cannot render
//! among them — is answered `500` through the api's `API_CONFIGURATION_ERROR` gateway response,
//! whose uncustomized body is the sentence API Gateway serializes ITSELF:
//! `{"message": "Internal server error"}`, with the space after the member separator, the same
//! bytes on the wire and in the envelope `TestInvokeMethod` reports. And the execution log
//! states that failure in API Gateway's own words for the class — `Unable to transform request`
//! for a template of the integration REQUEST and `Unable to transform response` for one of the
//! integration RESPONSE — after the fixed `Execution failed due to configuration error: `
//! opening, rather than in a description of what this emulator made of the template.
//!
//! The rows differ along what the rule generalises over: WHICH side of the integration the
//! template that could not be rendered sits on (the request, the response), WHY it could not be
//! rendered (a reference naming a stage variable the stage does not define, a loop asked for one
//! pass past the ceiling a `#foreach` makes) and — as the control the refusal is weighed
//! against — the same loop asked for exactly the passes the ceiling admits, which is SERVED with
//! the document it folded.
//!
//! Every case drives both ways a caller reaches a method: an unsigned request to the api's own
//! invoke host, and `TestInvokeMethod`, which is where the log the rule is about is reported.

use serde_json::{json, Value};

use crate::execute_api_data_plane::{
    deploy, integration_response, invoke, method_response, put_integration, put_method,
};
use crate::rest_api_lifecycle::{create_api, resource_under, Gateway};
use crate::stage_request_validation::{JSON, STAGE};
use crate::test_invoke_method::test_invoke;

/// The body the uncustomized `API_CONFIGURATION_ERROR` gateway response carries, as API Gateway
/// serializes it: the space after the member separator is part of what it sends.
const CONFIGURATION_ERROR_BODY: &str = r#"{"message": "Internal server error"}"#;

/// The opening of the line an execution log states a configuration error under.
const FAILED_OPENING: &str = "Execution failed due to configuration error: ";

/// The sentences API Gateway words a mapping template it could not render with, one per side of
/// the integration.
const UNABLE_TO_TRANSFORM_REQUEST: &str = "Unable to transform request";
const UNABLE_TO_TRANSFORM_RESPONSE: &str = "Unable to transform response";

/// The ceiling one `#foreach` makes: the service's quota table states 1,000 passes per loop, so
/// a loop asked for that many is served and one asked for a pass more is refused.
const CEILING: usize = 1000;

/// One row: the templates the method carries, and what the call earns.
struct Row {
    case: &'static str,
    path_part: &'static str,
    /// The integration's own request template, which for a `MOCK` is also the document its
    /// response template reads.
    request_template: String,
    /// The integration response's own template.
    response_template: String,
    /// The status the call is answered with, the body verbatim, and the sentence the execution
    /// log states for it — `None` for a row that is served rather than refused.
    status: u16,
    body: String,
    stated: Option<&'static str>,
}

/// A loop over `passes` passes, folding the count it made into the document it renders.
fn counting_loop(passes: usize) -> String {
    format!(
        "#set($p = 0)#foreach($n in [1..{passes}])#set($p = $p + 1)#end{{\"passes\": $p}}"
    )
}

/// The request template a row that is about its RESPONSE template carries: the status that
/// selects the integration response, and nothing else.
const STATUS_ONLY: &str = r#"{"statusCode": 200}"#;

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a response template whose loop asks for one pass past the ceiling",
            path_part: "past-the-ceiling",
            request_template: STATUS_ONLY.to_string(),
            response_template: counting_loop(CEILING + 1),
            status: 500,
            body: CONFIGURATION_ERROR_BODY.to_string(),
            stated: Some(UNABLE_TO_TRANSFORM_RESPONSE),
        },
        Row {
            case: "the control: the same loop asked for exactly the passes the ceiling admits",
            path_part: "at-the-ceiling",
            request_template: STATUS_ONLY.to_string(),
            response_template: counting_loop(CEILING),
            status: 200,
            body: format!("{{\"passes\": {CEILING}}}"),
            stated: None,
        },
        Row {
            case: "a response template naming a stage variable the stage does not define",
            path_part: "undefined-response-variable",
            request_template: STATUS_ONLY.to_string(),
            response_template: r#"{"named": "$stageVariables.undefined"}"#.to_string(),
            status: 500,
            body: CONFIGURATION_ERROR_BODY.to_string(),
            stated: Some(UNABLE_TO_TRANSFORM_RESPONSE),
        },
        Row {
            case: "a request template naming a stage variable the stage does not define",
            path_part: "undefined-request-variable",
            request_template: r#"{"statusCode": 200, "named": "$stageVariables.undefined"}"#
                .to_string(),
            response_template: r#"{"served": true}"#.to_string(),
            status: 500,
            body: CONFIGURATION_ERROR_BODY.to_string(),
            stated: Some(UNABLE_TO_TRANSFORM_REQUEST),
        },
        Row {
            case: "a request template whose loop asks for one pass past the ceiling",
            path_part: "past-the-ceiling-request",
            request_template: counting_loop(CEILING + 1),
            response_template: r#"{"served": true}"#.to_string(),
            status: 500,
            body: CONFIGURATION_ERROR_BODY.to_string(),
            stated: Some(UNABLE_TO_TRANSFORM_REQUEST),
        },
    ]
}

/// RULE: see the module docs — the bytes of the configuration-error envelope, and the sentence
/// the execution log states the failure in.
#[tokio::test]
async fn a_configuration_error_carries_the_services_own_envelope_and_sentence() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "configuration-error-envelope").await;
    let rows = rows();
    let mut resources = Vec::with_capacity(rows.len());
    for row in &rows {
        let resource = resource_under(&gateway, &api, &root, row.path_part).await;
        put_method(
            &gateway,
            &api,
            &resource,
            "GET",
            json!({ "authorizationType": "NONE" }),
        )
        .await;
        put_integration(
            &gateway,
            &api,
            &resource,
            "GET",
            json!({
                "type": "MOCK",
                "requestTemplates": { JSON: row.request_template },
                "passthroughBehavior": "NEVER",
            }),
        )
        .await;
        method_response(&gateway, &api, &resource, "GET", "200", json!({})).await;
        integration_response(
            &gateway,
            &api,
            &resource,
            "GET",
            "200",
            json!({
                "statusCode": "200",
                "responseTemplates": { JSON: row.response_template },
            }),
        )
        .await;
        resources.push(resource);
    }
    deploy(&gateway, &api, STAGE).await;

    for (row, resource) in rows.iter().zip(&resources) {
        let case = row.case;
        // The wire: what a client of the published invoke URL is answered, byte for byte.
        let answered = invoke(
            &gateway,
            &api,
            "GET",
            &format!("/{STAGE}/{}", row.path_part),
            &[],
        )
        .await;
        assert_eq!(
            (answered.status, answered.body.as_str()),
            (row.status, row.body.as_str()),
            "case {case:?} on the wire: expected HTTP {} with {:?}, got {} with {:?}",
            row.status,
            row.body,
            answered.status,
            answered.body
        );

        // And the same call simulated, which is where the execution log is reported.
        let simulated = test_invoke(&gateway, &api, resource, "GET", json!({})).await;
        assert_eq!(
            (simulated.status(), simulated.simulated_body().as_str()),
            (i64::from(row.status), row.body.as_str()),
            "case {case:?} through TestInvokeMethod: expected status {} with {:?}, got {} \
             with {:?}",
            row.status,
            row.body,
            simulated.status(),
            simulated.simulated_body()
        );
        let log = simulated
            .body
            .get("log")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        match row.stated {
            Some(stated) => {
                let line = format!("{FAILED_OPENING}{stated}");
                assert!(
                    log.contains(&line),
                    "case {case:?}: expected the execution log to state {line:?}, got {log:?}"
                );
            }
            None => assert!(
                !log.contains(FAILED_OPENING),
                "case {case:?}: expected the execution log to state no configuration error, \
                 got {log:?}"
            ),
        }
    }
}
