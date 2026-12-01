// SPDX-License-Identifier: CC0-1.0

//! WHICH HEADERS an API DESTINATION's endpoint receives, end to end over the wire:
//! EventBridge, AWS Lambda and Amazon SQS on one engine, with the destination's
//! `InvocationEndpoint` pointing at a Lambda FUNCTION URL whose `python3.x` handler echoes
//! the header names and values the request arrived with.
//!
//! The RULE pinned here: EventBridge adds its own headers to every api-destination
//! invocation — the content type and user agent it identifies itself by, the bounded `Range`
//! it reads an answer within, the content codings it accepts, the length of the entity it
//! carries and the authority it is addressed to — of which the user agent and the range are
//! EventBridge's OWN: a `HeaderParameters` entry naming either of them, on the target or on
//! the connection, does not change what the request carries, while every other header a
//! parameter names is forwarded as configured and the event is still the body.
//!
//! The rows span that class rather than one recorded case: they differ along what the target's
//! `HttpParameters$HeaderParameters` name — nothing, a header of the target's own, the two
//! headers EventBridge does not let a target replace (and one of them spelled in another
//! case, because a header name is case-insensitive), the two default headers a target MAY
//! replace, and ordinary custom headers beside a browser-set one — and therefore along which
//! value each header of the request ends up with. Every expected value is written in the row,
//! never imported from the implementation.
//!
//! One field of the request is this EMULATOR's own rather than EventBridge's, and the row
//! that configures a browser-set header pins it: the emulator's shared transport classifies
//! every request by the fields a browser sets to say which site sent it, so an invocation
//! carrying one of those states beside it that no site initiated it — which is what a request
//! one service of this emulator makes to another is. Without that statement the invocation
//! would be turned away before the endpoint was reached and the event lost, so the row
//! asserts both: the configured header arrives, and so does the event.
//!
//! Only a suite mounting Lambda beside EventBridge can pin this: an api-destination
//! invocation is made through the IN-PROCESS emulator transport, so an endpoint that really
//! reports the headers it received is one this emulator serves itself — a function URL over a
//! handler that runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state;

use crate::api_destination_status_classification::{
    attribute, emulator, events, given_basic_connection, given_dead_letter_queue, given_endpoint,
    member, until_dead_lettered, Emulator, DETAIL_TYPE,
};

/// The status the echo endpoint answers: a 4xx is the endpoint refusing the request itself, so
/// the delivery ends on that attempt and the dead letter carries the endpoint's own payload —
/// which is the only way a client reads the request EventBridge made.
const REFUSED_STATUS: u16 = 400;

/// The condition a refusal by the endpoint is dead-lettered under.
const REFUSED_CODE: &str = "INVALID_PARAMETER";

/// How long this suite waits for a connection to settle before giving up on it. Far longer
/// than the emulator's own spans, so a loaded machine does not fail a row the clock would have
/// served.
const WORK_WAIT: Duration = Duration::from_secs(60);

/// How often it looks while waiting.
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// The endpoint every destination of this suite points at: the handler answers the status the
/// LAST path segment names and echoes the headers the request arrived with, lower-cased
/// because a header name is case-insensitive (RFC 9110).
///
/// Nothing here is derived from the request's content: the status comes from the path the
/// destination was created with, and the echo is what the invocation handed the handler: the
/// headers it arrived with, the `id` of the document it was sent and how many bytes that
/// document is.
const HEADER_ECHO_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    path = event.get("rawPath") or "/"
    headers = event.get("headers") or {}
    try:
        sent = json.loads(event.get("body") or "")
    except ValueError:
        sent = {}
    body = event.get("body") or ""
    echoed = {
        "headers": {name.lower(): value for name, value in headers.items()},
        "id": sent.get("id") or "",
        "length": len(body.encode()),
    }
    return {
        "statusCode": int(path.rsplit("/", 1)[-1]),
        "headers": {"content-type": "application/json"},
        "body": json.dumps(echoed),
    }
"#;

/// The headers EventBridge adds to an api-destination invocation itself, as this suite states
/// them: the content type and the user agent it identifies itself by, the single-megabyte
/// range it reads an answer within, and the content codings it accepts.
const CONTENT_TYPE: (&str, &str) = ("content-type", "application/json; charset=utf-8");
const USER_AGENT: (&str, &str) = ("user-agent", "Amazon/EventBridge/ApiDestinations");
const RANGE: (&str, &str) = ("range", "bytes=0-1048575");
const ACCEPT_ENCODING: (&str, &str) = ("accept-encoding", "gzip,deflate");

/// The field the emulator's shared transport classifies a request by, and what a request this
/// service made states in it: that no site initiated it. This emulator's own field rather
/// than EventBridge's, carried only by a request that carries a browser-set header at all.
const FETCH_SITE: (&str, &str) = ("sec-fetch-site", "none");

/// One expectation of a row: a header name and either the value the request has to carry
/// under it, or `None` for a header the request must not carry at all.
type Expected = (&'static str, Option<&'static str>);

/// The authority `url` names: what follows the scheme, up to the path.
fn authority_of(url: &str) -> String {
    url.split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or(rest).to_string())
        .unwrap_or_else(|| panic!("the endpoint {url:?} names a scheme and an authority"))
}

/// The HOST of `authority`: the name alone, without the port the dialable address carries.
/// The workspace's one reading of that (`service_common::data_plane_addressing::host_only`),
/// which is what a function URL reports to its handler as the request's `host` — a function
/// URL is published as an HTTPS endpoint, reached on that scheme's own port, so the endpoint
/// its handler is told about is a bare host whatever port this emulator answers it on.
fn host_of(authority: &str) -> &str {
    ::service_common::data_plane_addressing::host_only(authority)
}

/// Every default above, as the expectations of a row that changes none of them.
const DEFAULTS: [Expected; 5] = [
    (CONTENT_TYPE.0, Some(CONTENT_TYPE.1)),
    (USER_AGENT.0, Some(USER_AGENT.1)),
    (RANGE.0, Some(RANGE.1)),
    (ACCEPT_ENCODING.0, Some(ACCEPT_ENCODING.1)),
    // A request that configures no browser-set header states nothing about who made it.
    (FETCH_SITE.0, None),
];

/// One row: what the target's `HeaderParameters` name, and what each header of the request
/// then has to be.
struct Row {
    case: &'static str,
    configured: &'static [(&'static str, &'static str)],
    expected: &'static [Expected],
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a target naming no header at all",
            configured: &[],
            expected: &DEFAULTS,
        },
        Row {
            // A header that is the target's own travels beside the defaults.
            case: "a target naming a header of its own",
            configured: &[("X-Hook-Id", "h-7")],
            expected: &[
                ("x-hook-id", Some("h-7")),
                (CONTENT_TYPE.0, Some(CONTENT_TYPE.1)),
                (USER_AGENT.0, Some(USER_AGENT.1)),
                (RANGE.0, Some(RANGE.1)),
                (ACCEPT_ENCODING.0, Some(ACCEPT_ENCODING.1)),
            ],
        },
        Row {
            // The two headers that are EventBridge's own: what the target asked for is not
            // what the endpoint receives.
            case: "a target naming the user agent and the range",
            configured: &[("User-Agent", "custom-agent/1.0"), ("Range", "bytes=0-1")],
            expected: &DEFAULTS,
        },
        Row {
            // Spelled in another case, which names the SAME header (RFC 9110).
            case: "a target naming the user agent in another case",
            configured: &[("user-AGENT", "custom-agent/9.9")],
            expected: &DEFAULTS,
        },
        Row {
            // The defaults that are not EventBridge's own: a parameter naming one replaces it,
            // and the request still carries that header once.
            case: "a target naming the two default headers it may replace",
            configured: &[
                ("Content-Type", "application/xml"),
                ("Accept-Encoding", "identity"),
            ],
            expected: &[
                (CONTENT_TYPE.0, Some("application/xml")),
                (ACCEPT_ENCODING.0, Some("identity")),
                (USER_AGENT.0, Some(USER_AGENT.1)),
                (RANGE.0, Some(RANGE.1)),
            ],
        },
        Row {
            // Ordinary custom headers beside one a browser sets to say which site a request
            // came from: every one of them arrives, and the invocation states that no site
            // initiated it so that the emulator's own transport carries it at all.
            case: "a target naming custom headers beside a browser-set one",
            configured: &[
                ("Cache-Control", "no-store"),
                ("Origin", "https://orders.example.test"),
                ("X-Requested-With", "events"),
            ],
            expected: &[
                ("cache-control", Some("no-store")),
                ("origin", Some("https://orders.example.test")),
                ("x-requested-with", Some("events")),
                (FETCH_SITE.0, Some(FETCH_SITE.1)),
                (CONTENT_TYPE.0, Some(CONTENT_TYPE.1)),
                (USER_AGENT.0, Some(USER_AGENT.1)),
                (RANGE.0, Some(RANGE.1)),
                (ACCEPT_ENCODING.0, Some(ACCEPT_ENCODING.1)),
            ],
        },
    ]
}

/// What one row was wired up as: the source only its rule matches and the queue its target
/// dead-letters to.
struct Wiring {
    source: String,
    queue: String,
}

/// The request the endpoint received, read back out of the dead letter the refusal wrote: the
/// message states the status the endpoint answered and the payload it answered with, and this
/// endpoint's payload is its echo of the request.
async fn echoed_request(emulator: &Emulator, case: &str, queue: &str) -> Value {
    let dead_letters = until_dead_lettered(emulator, case, queue).await;
    assert_eq!(
        dead_letters.len(),
        1,
        "case {case:?}: a request the endpoint refused is dead-lettered once, got \
         {dead_letters:?}"
    );
    let message = &dead_letters[0];
    assert_eq!(
        attribute(message, "ERROR_CODE").as_deref(),
        Some(REFUSED_CODE),
        "case {case:?}: an answer of HTTP {REFUSED_STATUS} is the endpoint refusing the \
         request, got {message}"
    );
    let reported = attribute(message, "ERROR_MESSAGE").unwrap_or_default();
    let opening = format!("ApiDestination returned HTTP status {REFUSED_STATUS} with payload: ");
    let payload = reported.strip_prefix(&opening).unwrap_or_else(|| {
        panic!("case {case:?}: expected the message to open {opening:?}, got {reported:?}")
    });
    serde_json::from_str(payload).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected the endpoint's echo as the payload, got {error}: {payload:?}"
        )
    })
}

/// Assert `expected` of the headers `echoed` reports, naming the case and what arrived.
fn assert_headers(case: &str, echoed: &Value, expected: &[Expected]) {
    let headers = &echoed["headers"];
    for (name, value) in expected {
        let arrived = headers[*name].as_str();
        match value {
            Some(expected) => assert_eq!(
                arrived,
                Some(*expected),
                "case {case:?}: expected the header {name} to arrive as {expected:?}, got \
                 {arrived:?} (every header: {headers})"
            ),
            None => assert_eq!(
                arrived, None,
                "case {case:?}: expected no {name} header at the endpoint, got {arrived:?} \
                 (every header: {headers})"
            ),
        }
    }
}

/// RULE: every api-destination invocation carries the headers EventBridge adds itself, of
/// which the user agent and the range are not a target's to replace, while every other header
/// a target's `HeaderParameters` name is forwarded as configured and the event is still the
/// body.
#[tokio::test]
async fn an_api_destination_request_carries_eventbridges_own_headers_and_the_targets() {
    let emulator = emulator();
    let endpoint = given_endpoint(&emulator, "header-echo", HEADER_ECHO_SOURCE).await;
    let connection_arn = given_basic_connection(&emulator).await;
    // The authority every destination of this suite is addressed by, which is the endpoint's
    // own: what follows the scheme, up to the path.
    let authority = authority_of(&endpoint);

    // One destination, rule, source, target and dead-letter queue per row, driven by a
    // publication of its own: a row's request is then never read off another's.
    let rows = rows();
    let mut wiring: Vec<Wiring> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let rule = format!("header-rule-{index}");
        let source = format!("com.demo.api-destination.headers.{index}");
        let (queue, queue_arn) =
            given_dead_letter_queue(&emulator, case, &format!("header-dlq-{index}")).await;
        let created = events(
            &emulator,
            case,
            "CreateApiDestination",
            &json!({
                "Name": format!("header-destination-{index}"),
                "ConnectionArn": connection_arn,
                "InvocationEndpoint": format!("{endpoint}/row-{index}/{REFUSED_STATUS}"),
                "HttpMethod": "POST",
            }),
        )
        .await;
        let destination_arn = member(case, &created, "ApiDestinationArn");
        events(
            &emulator,
            case,
            "PutRule",
            &json!({
                "Name": rule,
                "EventPattern": json!({ "source": [source] }).to_string(),
                "State": "ENABLED",
            }),
        )
        .await;
        let configured: Value = row
            .configured
            .iter()
            .map(|(name, value)| ((*name).to_string(), json!(value)))
            .collect::<serde_json::Map<String, Value>>()
            .into();
        let mut target = json!({
            "Id": "hook",
            "Arn": destination_arn,
            "DeadLetterConfig": { "Arn": queue_arn },
        });
        if !row.configured.is_empty() {
            target["HttpParameters"] = json!({ "HeaderParameters": configured });
        }
        let wired = events(
            &emulator,
            case,
            "PutTargets",
            &json!({ "Rule": rule, "Targets": [target] }),
        )
        .await;
        assert_eq!(
            wired["FailedEntryCount"],
            json!(0),
            "case {case:?}: expected the target to be accepted, got {wired}"
        );
        wiring.push(Wiring { source, queue });
    }

    for (row, wired) in rows.iter().zip(&wiring) {
        let case = row.case;
        let published = events(
            &emulator,
            case,
            "PutEvents",
            &json!({
                "Entries": [{
                    "Source": wired.source,
                    "DetailType": DETAIL_TYPE,
                    "Detail": json!({ "hook": row.case }).to_string(),
                }],
            }),
        )
        .await;
        let event_id = published["Entries"][0]["EventId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected an EventId, got {published}"))
            .to_string();

        let echoed = echoed_request(&emulator, case, &wired.queue).await;
        assert_headers(case, &echoed, row.expected);
        // The length the request declares is the length of the entity it carries, and the
        // endpoint it names is the destination's own: the invocation is addressed at the
        // endpoint's whole authority — a function URL's address admits a request naming no
        // other, so a delivery that arrived at all was addressed there — while what the
        // handler is TOLD is that endpoint's host, which carries no port.
        let declared = echoed["headers"]["content-length"].as_str().unwrap_or_default();
        let carried = echoed["length"].as_i64().unwrap_or_default();
        assert_eq!(
            declared,
            carried.to_string(),
            "case {case:?}: expected the declared length to be the body's {carried}, got \
             {declared:?} ({echoed})"
        );
        assert_eq!(
            echoed["headers"]["host"].as_str(),
            Some(host_of(&authority)),
            "case {case:?}: expected the request to name the endpoint's host {:?}, got {echoed}",
            host_of(&authority)
        );
        // The request that carried those headers carried the EVENT: a header the invocation
        // could not carry costs the delivery nothing else.
        assert_eq!(
            echoed["id"],
            json!(event_id),
            "case {case:?}: expected the endpoint to receive the published event, got {echoed}"
        );
    }
}

/// A connection carrying `InvocationHttpParameters` of its own, waited until it reports
/// `AUTHORIZED` — which is what makes a destination invoking through it `ACTIVE`; answers its
/// ARN.
async fn given_connection_naming_headers(
    emulator: &Emulator,
    case: &str,
    headers: &[(&str, &str)],
) -> String {
    let name = "header-connection";
    let created = events(
        emulator,
        case,
        "CreateConnection",
        &json!({
            "Name": name,
            "AuthorizationType": "API_KEY",
            "AuthParameters": {
                "ApiKeyAuthParameters": { "ApiKeyName": "x-api-key", "ApiKeyValue": "k-1" },
                "InvocationHttpParameters": {
                    "HeaderParameters": headers
                        .iter()
                        .map(|(key, value)| json!({
                            "Key": key,
                            "Value": value,
                            "IsValueSecret": false,
                        }))
                        .collect::<Vec<Value>>(),
                },
            },
        }),
    )
    .await;
    let arn = member(case, &created, "ConnectionArn");
    let deadline = Instant::now() + WORK_WAIT;
    let mut reported = String::new();
    while Instant::now() < deadline {
        let described = events(emulator, case, "DescribeConnection", &json!({ "Name": name })).await;
        reported = described["ConnectionState"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if reported == state::CONNECTION_STATE_AUTHORIZED {
            break;
        }
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    assert_eq!(
        reported,
        state::CONNECTION_STATE_AUTHORIZED,
        "case {case:?}: a destination is invoked only while its connection is authorized, last \
         reported {reported:?}"
    );
    arn
}

/// RULE, from the other side: the headers that are EventBridge's own are not the CONNECTION's
/// to replace either, while a header its `InvocationHttpParameters` name is forwarded as
/// configured.
#[tokio::test]
async fn a_connections_parameters_do_not_replace_eventbridges_own_headers() {
    let case = "a connection naming the user agent, the range and a header of its own";
    let emulator = emulator();
    let endpoint = given_endpoint(&emulator, "header-echo", HEADER_ECHO_SOURCE).await;
    let connection_arn = given_connection_naming_headers(
        &emulator,
        case,
        &[
            ("User-Agent", "connection-agent/1.0"),
            ("Range", "bytes=0-7"),
            ("X-Connection", "from-the-connection"),
        ],
    )
    .await;
    let (queue, queue_arn) = given_dead_letter_queue(&emulator, case, "connection-dlq").await;
    let created = events(
        &emulator,
        case,
        "CreateApiDestination",
        &json!({
            "Name": "connection-destination",
            "ConnectionArn": connection_arn,
            "InvocationEndpoint": format!("{endpoint}/connection/{REFUSED_STATUS}"),
            "HttpMethod": "POST",
        }),
    )
    .await;
    let destination_arn = member(case, &created, "ApiDestinationArn");
    let source = "com.demo.api-destination.headers.connection";
    events(
        &emulator,
        case,
        "PutRule",
        &json!({
            "Name": "header-connection-rule",
            "EventPattern": json!({ "source": [source] }).to_string(),
            "State": "ENABLED",
        }),
    )
    .await;
    let wired = events(
        &emulator,
        case,
        "PutTargets",
        &json!({
            "Rule": "header-connection-rule",
            "Targets": [{
                "Id": "hook",
                "Arn": destination_arn,
                "DeadLetterConfig": { "Arn": queue_arn },
            }],
        }),
    )
    .await;
    assert_eq!(
        wired["FailedEntryCount"],
        json!(0),
        "case {case:?}: expected the target to be accepted, got {wired}"
    );
    events(
        &emulator,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": source,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({ "hook": case }).to_string(),
            }],
        }),
    )
    .await;

    let echoed = echoed_request(&emulator, case, &queue).await;
    assert_headers(
        case,
        &echoed,
        &[
            (USER_AGENT.0, Some(USER_AGENT.1)),
            (RANGE.0, Some(RANGE.1)),
            ("x-connection", Some("from-the-connection")),
            // The connection's own credential still travels under the header it names.
            ("x-api-key", Some("k-1")),
        ],
    );
}
