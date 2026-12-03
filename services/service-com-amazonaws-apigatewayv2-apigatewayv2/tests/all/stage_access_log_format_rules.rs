// SPDX-License-Identifier: CC0-1.0

//! The two rules an `AccessLogSettings$Format` is held to by every operation that stores a
//! stage's access log settings.
//!
//! The rules the rows assert, each stated one level above the recorded case:
//!
//! > **(1) A format is bounded.** API Gateway stores an access log format of up to
//! > [`MAX_FORMAT_CHARS`] characters and refuses one character more, with HTTP 400
//! > `BadRequestException` carrying the ceiling's own fixed sentence
//! > ([`TOO_LONG`]); the refused call stores nothing, so the stage it was about carries no
//! > `AccessLogSettings` (on a create, no stage at all).
//! >
//! > **(2) A format must identify its request.** "The format must include at least
//! > $context.requestId" (`AccessLogSettings$Format`) — and the EXTENDED id is accepted in
//! > its place, since either names the one request a record was written for. A format naming
//! > neither is refused 400 `BadRequestException` with the rule's own sentence followed by
//! > the refused format quoted back; a format naming either is stored as it came and read
//! > back unchanged.
//!
//! Both rules belong to the SETTINGS and not to one operation, so every row is driven
//! through `CreateStage` AND through `UpdateStage`, and over an api of each `ProtocolType`
//! — the member is a stage's, and a stage of either protocol carries one.
//!
//! The ceiling is the SERVICE's rather than the model's: `AccessLogSettings$Format` is typed
//! `StringWithLengthBetween1And1024`
//! (`smithy_query(query="shape", shape="AccessLogSettings")`), while the recorded service
//! stores a format far longer than that — which is why the bound asserted here is the
//! service's and is pinned at its published edge and one character past it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{call, emulator, error_code};

/// The longest access log format this service stores, in characters.
const MAX_FORMAT_CHARS: usize = 3000;

/// The heading every error found in an access log format is reported under.
const ERRORS_PREFIX: &str = "The following errors are found in Access Log Format: ";

/// The sentence a format past the ceiling is refused with.
const TOO_LONG: &str = "The following errors are found in Access Log Format: Access log format \
                        must be less than or equal to 3000 characters";

/// The two `$context` variables a format may identify its request with.
const REQUEST_ID: &str = "$context.requestId";
const EXTENDED_REQUEST_ID: &str = "$context.extendedRequestId";

/// The log group every settings block below delivers to; the destination is not what either
/// rule is about, so one value serves every row.
const DESTINATION: &str = "arn:aws:logs:eu-west-1:000000000000:log-group:api-access-logs";

/// The sentence a format naming neither request id is refused with: the rule, then the
/// refused format quoted back.
fn without_request_id(format: &str) -> String {
    format!(
        "{ERRORS_PREFIX}Access Log format must include either {REQUEST_ID} or \
         {EXTENDED_REQUEST_ID} : '{format}'"
    )
}

/// A `CreateApi` body of each `ProtocolType` a stage can belong to.
fn apis() -> Vec<(&'static str, Value)> {
    vec![
        (
            "HTTP",
            json!({ "name": "access-log-http", "protocolType": "HTTP" }),
        ),
        (
            "WEBSOCKET",
            json!({
                "name": "access-log-websocket",
                "protocolType": "WEBSOCKET",
                "routeSelectionExpression": "$request.body.action"
            }),
        ),
    ]
}

/// Create one api of `protocol` and answer its `ApiId`.
async fn given_api(emulator: &MultiServiceRouter, case: &str, api: &Value) -> String {
    let (status, created) = call(emulator, "POST", "/v2/apis", Some(api.clone())).await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {created}"
    );
    created
        .get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A format of exactly `chars` characters that names `id`, separated from its padding by a
/// space so the identifier is a reference of its own and not the prefix of a longer member
/// name, and padded with `filler` — so a row can drive both a single-byte and a multi-byte
/// padding past the same CHARACTER ceiling.
fn format_of(chars: usize, id: &str, filler: char) -> String {
    let mut format = format!("{id} ");
    let padding = chars.saturating_sub(format.chars().count());
    format.extend(std::iter::repeat_n(filler, padding));
    format
}

/// One settings block naming `format`.
fn settings(format: &str) -> Value {
    json!({ "destinationArn": DESTINATION, "format": format })
}

/// What a stage reports for its `AccessLogSettings`, read back through `GetStage`.
async fn read_back(
    emulator: &MultiServiceRouter,
    api_id: &str,
    stage_name: &str,
) -> (u16, Option<Value>) {
    let (status, stage) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/stages/{stage_name}"),
        None,
    )
    .await;
    (status, stage.get("accessLogSettings").cloned())
}

/// One row of the format table.
struct Row {
    case: &'static str,
    /// The format the request sends.
    format: String,
    /// The refusal it must earn, or `None` for a format the service stores.
    refused: Option<String>,
}

/// The whole table, over both rules.
fn rows() -> Vec<Row> {
    let mut rows = vec![
        // Rule (1), at the published edge and one character past it, in both a single-byte
        // and a multi-byte padding — the ceiling counts CHARACTERS.
        Row {
            case: "a format well inside the ceiling",
            format: format!("{REQUEST_ID} $context.status"),
            refused: None,
        },
        Row {
            case: "a format of exactly the ceiling",
            format: format_of(MAX_FORMAT_CHARS, REQUEST_ID, 'x'),
            refused: None,
        },
        Row {
            case: "a format one character past the ceiling",
            format: format_of(MAX_FORMAT_CHARS + 1, REQUEST_ID, 'x'),
            refused: Some(TOO_LONG.to_string()),
        },
        Row {
            case: "a multi-byte format of exactly the ceiling",
            format: format_of(MAX_FORMAT_CHARS, REQUEST_ID, 'é'),
            refused: None,
        },
        Row {
            case: "a multi-byte format one character past the ceiling",
            format: format_of(MAX_FORMAT_CHARS + 1, REQUEST_ID, 'é'),
            refused: Some(TOO_LONG.to_string()),
        },
        // Rule (2), over which id the format names and where in the format it sits.
        Row {
            case: "the request id alone",
            format: REQUEST_ID.to_string(),
            refused: None,
        },
        Row {
            case: "the extended request id alone",
            format: EXTENDED_REQUEST_ID.to_string(),
            refused: None,
        },
        Row {
            case: "the extended request id inside a JSON format",
            format: format!(
                r#"{{"rid":"{EXTENDED_REQUEST_ID}","ip":"$context.identity.sourceIp"}}"#
            ),
            refused: None,
        },
        Row {
            case: "both ids",
            format: format!("{REQUEST_ID} {EXTENDED_REQUEST_ID}"),
            refused: None,
        },
    ];
    for (case, format) in [
        (
            "a format naming other context variables only",
            "$context.httpMethod $context.routeKey $context.status",
        ),
        (
            "a format whose variable only PREFIXES the id's name",
            "$context.request $context.status",
        ),
        ("a format naming no variable at all", "plain text"),
    ] {
        rows.push(Row {
            case,
            format: format.to_string(),
            refused: Some(without_request_id(format)),
        });
    }
    rows
}

#[tokio::test]
async fn an_access_log_format_is_bounded_and_must_identify_its_request_on_a_create() {
    let emulator = emulator();
    for (protocol, api) in apis() {
        for (index, row) in rows().into_iter().enumerate() {
            let case = format!("{protocol}, {}, on CreateStage", row.case);
            // One api per row: a stage per row would otherwise take the api past its
            // published stage quota, and nothing here is about that quota.
            let api_id = given_api(&emulator, &case, &api).await;
            let stage_name = format!("created-{index}");
            let (status, body) = call(
                &emulator,
                "POST",
                &format!("/v2/apis/{api_id}/stages"),
                Some(json!({
                    "stageName": stage_name,
                    "accessLogSettings": settings(&row.format)
                })),
            )
            .await;
            match &row.refused {
                None => {
                    assert_eq!(
                        status, 201,
                        "case {case:?}: expected 201 from CreateStage, got {status} {body}"
                    );
                    let (read_status, stored) =
                        read_back(&emulator, &api_id, &stage_name).await;
                    assert_eq!(
                        (read_status, stored.as_ref()),
                        (200, Some(&settings(&row.format))),
                        "case {case:?}: expected GetStage to report the settings the create \
                         stored, got {read_status} {stored:?}"
                    );
                }
                Some(expected) => {
                    assert_eq!(
                        (status, error_code(&body).as_str()),
                        (400, "BadRequestException"),
                        "case {case:?}: expected a 400 BadRequestException, got {status} {body}"
                    );
                    let message = body
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    assert_eq!(
                        message, expected,
                        "case {case:?}: expected {expected:?}, got {message:?}"
                    );
                    // A refused create stored nothing.
                    let (read_status, stored) =
                        read_back(&emulator, &api_id, &stage_name).await;
                    assert_eq!(
                        (read_status, stored),
                        (404, None),
                        "case {case:?}: a refused CreateStage must store no stage"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn an_access_log_format_is_bounded_and_must_identify_its_request_on_an_update() {
    let emulator = emulator();
    for (protocol, api) in apis() {
        // One stage per row, created carrying NO access log settings: a refused update must
        // leave it exactly so, which is what shows the refusal stored nothing. Each row gets
        // an api of its own, so no api is taken past its published stage quota.
        for (index, row) in rows().into_iter().enumerate() {
            let case = format!("{protocol}, {}, on UpdateStage", row.case);
            let api_id = given_api(&emulator, &case, &api).await;
            let stage_name = format!("updated-{index}");
            let (status, created) = call(
                &emulator,
                "POST",
                &format!("/v2/apis/{api_id}/stages"),
                Some(json!({ "stageName": stage_name })),
            )
            .await;
            assert_eq!(
                status, 201,
                "case {case:?}: CreateStage answered {status} {created}"
            );
            let (status, body) = call(
                &emulator,
                "PATCH",
                &format!("/v2/apis/{api_id}/stages/{stage_name}"),
                Some(json!({ "accessLogSettings": settings(&row.format) })),
            )
            .await;
            match &row.refused {
                None => {
                    assert_eq!(
                        status, 200,
                        "case {case:?}: expected 200 from UpdateStage, got {status} {body}"
                    );
                    let (read_status, stored) =
                        read_back(&emulator, &api_id, &stage_name).await;
                    assert_eq!(
                        (read_status, stored.as_ref()),
                        (200, Some(&settings(&row.format))),
                        "case {case:?}: expected GetStage to report the settings the update \
                         stored, got {read_status} {stored:?}"
                    );
                }
                Some(expected) => {
                    assert_eq!(
                        (status, error_code(&body).as_str()),
                        (400, "BadRequestException"),
                        "case {case:?}: expected a 400 BadRequestException, got {status} {body}"
                    );
                    let message = body
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    assert_eq!(
                        message, expected,
                        "case {case:?}: expected {expected:?}, got {message:?}"
                    );
                    let (read_status, stored) =
                        read_back(&emulator, &api_id, &stage_name).await;
                    assert_eq!(
                        (read_status, stored),
                        (200, None),
                        "case {case:?}: a refused UpdateStage must leave the stage with no \
                         AccessLogSettings"
                    );
                }
            }
        }
    }
}
