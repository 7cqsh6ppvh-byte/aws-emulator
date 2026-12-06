// SPDX-License-Identifier: CC0-1.0

//! HOW the body a client POSTed to a route of a deployed HTTP api stage reaches the function
//! the route fronts: as the text the client sent, or base64-encoded with the flag that says so.
//!
//! The RULE these rows assert, one level above the recorded case (one form-encoded POST):
//!
//! > A proxy event is a JSON document and a JSON string holds TEXT, so the body travels one of
//! > two ways and `isBase64Encoded` says which. WHICH of the two is decided by the media type
//! > the body ARRIVED under: the `text/*` tree and the document types a JSON string carries as
//! > themselves (`application/json`, `application/xml`, `application/javascript`, and the
//! > `+json`/`+xml` structured syntaxes of them) travel VERBATIM with the flag false, and every
//! > other media type — a form, a multipart body, arbitrary bytes, an image — travels
//! > base64-encoded with the flag true, whatever its bytes happen to read as. A body that
//! > announced NO media type at all is read under the media type this endpoint assumes for a
//! > payload a client said nothing about (`application/json`), and a body that is not valid
//! > UTF-8 travels encoded whatever it was announced as, because no JSON string can carry
//! > those bytes. `body` is a STRING either way, and a request carrying no body at all carries
//! > no `body` member and the flag false.
//!
//! It is a rule about the REQUEST's media type and not about the payload format version, so
//! every row below is sent to two routes of one api — one integration in `2.0` and one in `1.0`
//! — and both are held to it.
//!
//! What a function receives is asserted by running one: the handler echoes the `body` and the
//! `isBase64Encoded` it was handed, so the assertions are on what a Python handler actually
//! saw, and the bytes a caller gets back prove the round trip in both directions.
//!
//! The catalog of text media types itself is `::service_common::text_media_type`, this
//! emulator's one statement of which media types a JSON event carries verbatim, with its own
//! table over the classification; what this suite pins is the data plane's use of it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::http_api_backend_dispatch::{
    control, emulator_with_lambda, given_function, lambda_integration,
};
use crate::websocket_handshake_data_plane::{send_with_body, Answer};

/// The stage the api is deployed to: the one that serves the api's root, so a row's path is
/// the route's own.
const STAGE: &str = "$default";

/// The handler every row reaches: it answers what the event stated about the body — the value
/// of `body`, the flag beside it, and the TYPE the runtime read `body` as, since the format
/// states a string in both cases.
const REPORTS_THE_BODY: &str = "import json\n\
     def lambda_handler(event, context):\n\
     \x20   return {'statusCode': 200, 'headers': {'content-type': 'application/json'},\n\
     \x20            'body': json.dumps({'body': event.get('body'),\n\
     \x20                                'flag': event.get('isBase64Encoded'),\n\
     \x20                                'type': type(event.get('body')).__name__})}\n";

/// One row: the media type the body is sent under and the bytes sent, against whether the
/// event must carry that body base64-encoded.
struct Row {
    case: &'static str,
    /// The `Content-Type` field the request carries, or `None` for a request stating none.
    content_type: Option<&'static str>,
    /// The body as the client sends it.
    body: &'static [u8],
    /// Whether the event must report `isBase64Encoded` true.
    encoded: bool,
}

/// The rows span what the rule generalises over: the text tree, each document type the catalog
/// names, a structured `+json` syntax, a parameterised spelling, the media types a form, a
/// multipart body, arbitrary bytes and an image carry, a body under no media type at all, a
/// body whose bytes are no text under a type that says they are, and no body at all.
///
/// The media types come from `::service_common::text_media_type::TEXT_MEDIA_TYPES` and the
/// `text/*` tree beside it; the rows deliberately include entries the recorded case did not
/// name (`text/csv`, `application/xml`, `application/vnd.api+json`, `image/png`).
const ROWS: &[Row] = &[
    Row {
        case: "application/json, the type a payload format example states",
        content_type: Some("application/json"),
        body: br#"{"transfer": 10, "currency": "EUR"}"#,
        encoded: false,
    },
    Row {
        case: "text/plain",
        content_type: Some("text/plain"),
        body: b"hello",
        encoded: false,
    },
    Row {
        case: "a text type the catalog does not name one by one",
        content_type: Some("text/csv"),
        body: b"name,age\nada,36\n",
        encoded: false,
    },
    Row {
        case: "application/json with a charset parameter and odd case",
        content_type: Some("Application/JSON; charset=utf-8"),
        body: br#"{"ok": true}"#,
        encoded: false,
    },
    Row {
        case: "application/xml",
        content_type: Some("application/xml"),
        body: b"<order><sku>A-1</sku></order>",
        encoded: false,
    },
    Row {
        case: "a structured syntax written as json",
        content_type: Some("application/vnd.api+json"),
        body: br#"{"data": {"id": "7"}}"#,
        encoded: false,
    },
    Row {
        case: "no media type at all",
        content_type: None,
        body: b"{\"item\":\"book\"}",
        encoded: false,
    },
    Row {
        case: "a form, whose text is not carried as text",
        content_type: Some("application/x-www-form-urlencoded"),
        body: b"transfer=10&currency=EUR",
        encoded: true,
    },
    Row {
        case: "a multipart form",
        content_type: Some("multipart/form-data; boundary=zz"),
        body: b"--zz\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n--zz--\r\n",
        encoded: true,
    },
    Row {
        case: "arbitrary bytes that happen to read as text",
        content_type: Some("application/octet-stream"),
        body: b"printable",
        encoded: true,
    },
    Row {
        case: "an image, whose bytes no text can hold",
        content_type: Some("image/png"),
        body: &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0xff, 0x00],
        encoded: true,
    },
    Row {
        case: "bytes that are no text under a media type that says they are",
        content_type: Some("application/json"),
        body: &[0x7b, 0x22, 0xff, 0xfe, 0x22, 0x7d],
        encoded: true,
    },
];

/// The two payload format versions a Lambda proxy integration of an HTTP api states, each
/// behind its own route of one api: the rule is the request's, so both are held to it.
const FORMATS: [&str; 2] = ["2.0", "1.0"];

/// The route key that serves `format`, and the path a client addresses it at.
fn route_key(format: &str) -> String {
    format!("POST /{}", path_of(format).trim_start_matches('/'))
}

/// The path of the route serving `format`.
fn path_of(format: &str) -> String {
    format!("/body-{}", format.replace('.', "-"))
}

/// What one invoke's handler reported about the body it was handed.
struct Reported {
    body: Option<String>,
    flag: Option<bool>,
    carried_type: Option<String>,
}

/// One api fronting [`REPORTS_THE_BODY`] through one route per payload format, deployed to a
/// stage that serves the api's root. Answers the host its `ApiEndpoint` names.
async fn deploy(emulator: &MultiServiceRouter, function: &str, case: &str) -> String {
    let (status, api) = control(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": "body-encoding-api", "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi answered {status} {api}"
    );
    let api_id = api
        .get("apiId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let host = api
        .get("apiEndpoint")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .split_once("://")
        .map(|(_scheme, rest)| rest.to_string())
        .unwrap_or_default();
    for format in FORMATS {
        let (status, integration) = control(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(lambda_integration(function, format)),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateIntegration({format}) answered {status} {integration}"
        );
        let integration_id = integration
            .get("integrationId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (status, route) = control(
            emulator,
            "POST",
            &format!("/v2/apis/{api_id}/routes"),
            Some(json!({
                "routeKey": route_key(format),
                "target": format!("integrations/{integration_id}"),
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateRoute({format}) answered {status} {route}"
        );
    }
    let (status, stage) = control(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(json!({ "stageName": STAGE, "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage answered {status} {stage}"
    );
    host
}

/// Send one row to the route serving `format` and read back what the handler reported.
async fn reported(
    emulator: &MultiServiceRouter,
    host: &str,
    format: &str,
    row: &Row,
) -> (Answer, Reported) {
    let headers: Vec<(&str, &str)> = row
        .content_type
        .map(|value| vec![("content-type", value)])
        .unwrap_or_default();
    let answer = send_with_body(
        emulator,
        host,
        "POST",
        &path_of(format),
        &headers,
        row.body.to_vec(),
    )
    .await;
    let reported = serde_json::from_slice::<Value>(&answer.bytes).unwrap_or(Value::Null);
    let read = Reported {
        body: reported
            .get("body")
            .and_then(Value::as_str)
            .map(str::to_string),
        flag: reported.get("flag").and_then(Value::as_bool),
        carried_type: reported
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    (answer, read)
}

/// RULE: the media type the body arrived under decides whether the event carries it as text or
/// base64-encoded, under either payload format version — and the body is a string either way.
#[tokio::test]
async fn the_media_type_a_body_arrived_under_decides_how_the_event_carries_it() {
    let case = "an api whose routes report the body they were handed";
    let (emulator, engine) = emulator_with_lambda();
    let function =
        given_function(&emulator, &engine, case, "reports-the-body", REPORTS_THE_BODY).await;
    let host = deploy(&emulator, &function, case).await;

    for format in FORMATS {
        for row in ROWS {
            let case = format!("{} under payload format {format}", row.case);
            let (answer, read) = reported(&emulator, &host, format, row).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the function's 200, got {}",
                answer.summary()
            );
            assert_eq!(
                read.flag,
                Some(row.encoded),
                "case {case:?}: expected isBase64Encoded {}, got {:?} in {}",
                row.encoded,
                read.flag,
                answer.text
            );
            assert_eq!(
                read.carried_type.as_deref(),
                Some("str"),
                "case {case:?}: expected the event's body to be a string, got {:?} in {}",
                read.carried_type,
                answer.text
            );
            let carried = read.body.clone().unwrap_or_default();
            if row.encoded {
                let decoded = ::base64::Engine::decode(
                    &::base64::engine::general_purpose::STANDARD,
                    carried.as_bytes(),
                )
                .unwrap_or_default();
                assert_eq!(
                    decoded,
                    row.body.to_vec(),
                    "case {case:?}: expected the encoded body to decode to the bytes that were \
                     sent, got {carried:?}"
                );
            } else {
                let sent = String::from_utf8_lossy(row.body).to_string();
                assert_eq!(
                    carried, sent,
                    "case {case:?}: expected the exact text that was sent, got {carried:?}"
                );
            }
        }
    }
}

/// RULE's other half: a request carrying NO body at all carries no `body` member and the flag
/// false, whatever media type it announced — there is nothing to encode.
#[tokio::test]
async fn a_request_carrying_no_body_reports_none_and_the_flag_false() {
    let case = "an api whose routes report the body they were handed";
    let (emulator, engine) = emulator_with_lambda();
    let function = given_function(
        &emulator,
        &engine,
        case,
        "reports-the-empty-body",
        REPORTS_THE_BODY,
    )
    .await;
    let host = deploy(&emulator, &function, case).await;

    // The rows differ along what the bodiless request ANNOUNCED, since a media type decides
    // nothing when there is no payload: a text type, a type whose bodies are encoded, and none.
    let announced: [Option<&str>; 3] = [
        Some("application/json"),
        Some("application/x-www-form-urlencoded"),
        None,
    ];
    for format in FORMATS {
        for content_type in announced {
            let case = format!(
                "no body at all, announced as {content_type:?} under payload format {format}"
            );
            let headers: Vec<(&str, &str)> = content_type
                .map(|value| vec![("content-type", value)])
                .unwrap_or_default();
            let answer = send_with_body(
                &emulator,
                &host,
                "POST",
                &path_of(format),
                &headers,
                Vec::new(),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the function's 200, got {}",
                answer.summary()
            );
            let reported = serde_json::from_slice::<Value>(&answer.bytes).unwrap_or(Value::Null);
            let flag = reported.get("flag").and_then(Value::as_bool);
            assert_eq!(
                flag,
                Some(false),
                "case {case:?}: expected isBase64Encoded false, got {flag:?} in {}",
                answer.text
            );
            let carried = reported.get("body").cloned().unwrap_or(Value::Null);
            assert_eq!(
                carried,
                Value::Null,
                "case {case:?}: expected no body member at all, got {carried} in {}",
                answer.text
            );
        }
    }
}
