// SPDX-License-Identifier: CC0-1.0

//! How this service states a request the framework refused at the boundary — a value
//! outside a constraint the model declares, or a required member that is absent — end to
//! end over HTTP through the router this service mounts in production.
//!
//! The rules these cases assert:
//!
//! * A refusal carries an error code this service MODELS, under the status the model binds
//!   to that code. `ValidationException` is not a shape this service returns at all, so it
//!   must appear in no refusal: a client's `except InvalidRequestException`, and an SDK's
//!   modelled-error dispatch, would never match it.
//! * The NAMES this plane addresses a resource by are its own identity rules, each stated in
//!   its own fixed sentence:
//!   - a `clientId` outside what the model admits — too long, or in the reserved `$`
//!     namespace — is `InvalidRequestException` (HTTP 400) with the one client-id sentence,
//!     which states both rules whichever of them the value broke;
//!   - a `thingName` outside what the model admits names no thing the shadow-DOCUMENT route
//!     (`/things/{thingName}/shadow`) can resolve, since that route resolves the thing before
//!     it looks at the shadow, so every operation of it the model gives a not-found error
//!     reports such a name as the ABSENT resource the request addressed:
//!     `ResourceNotFoundException` (HTTP 404) with the one thing-name sentence.
//!     `UpdateThingShadow` declares no not-found error (`smithy_query(query="digest")`), so
//!     for it such a name stays a bad request. The named-shadow LISTING route
//!     (`/api/things/shadow/…/{thingName}`) addresses no resource at all — it weighs the name
//!     itself — so there such a name is the malformed request it is: `InvalidRequestException`
//!     (HTTP 400) with the fixed text `Invalid ThingName: ` and the name the request carried
//!     in double quotes, whichever of the name's modelled bounds the value broke.
//! * Every other front-door refusal — a `shadowName`, an absent member — is this data
//!   plane's one terse sentence, the same for every member of every operation. The PAGE a
//!   listing is asked for is not one of them: a listing weighs the page size it is given
//!   rather than addressing a resource by it, so each listing states its OWN sentence for it —
//!   whether the value was read and found outside the modelled range or could not be read as
//!   an integer at all — as the named-shadow listing does for the page token it is asked to
//!   continue from. Neither are the MQTT5 OPTIONS a publish asks for — the quality of service
//!   it is to be delivered at, the format it announces its payload in, the user properties it
//!   carries, the correlation data it carries, the expiry interval it asks for — each of which
//!   the broker weighs and states in its own sentence; those are the sections before the
//!   listings' table. The last section is that table, over every listing this plane serves;
//!   the `maxResults` rows among the terse ones are there because more than one member was at
//!   fault at once.
//! * No refusal that states one of this plane's own FIXED sentences carries anything of the
//!   request: not the member at fault, not the bound it crossed, and not the value the caller
//!   sent. The one exception is the sentence that names the thing name the listing route
//!   weighed, where the name is what the caller has to change. Every refusal carries the
//!   `traceId` member beside `message`. That absence is asserted on the members the service
//!   COMPOSED, not on the whole body: `traceId` is minted per call out of 32 hexadecimal
//!   characters, and every decimal digit is one, so a short value looked for in the whole body
//!   is also being looked for in an id that is different on every call.
//!
//! The table spans what the rules generalise over — which operation, which member, how the
//! member is bound (path label, query parameter), and which kind of constraint (length,
//! pattern, range, absence) — with the accepted row at each published bound beside the refused
//! one past it. The recorded cases that filed the issues (a 65-character `shadowName`, a
//! `$`-prefixed `clientId` on each connection operation, and a `thingName` outside its
//! pattern on `GetThingShadow`) are rows among them.

use crate::shadow_and_retained_message::{Answer, Harness};
use serde_json::{json, Value};

/// This plane's client-input error, and the one it reports a resource it cannot address
/// with: the two classes a front-door refusal of this service carries.
const INVALID_REQUEST: &str = "InvalidRequestException";
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The sentences this front door states, written out here rather than taken from the crate,
/// so the wording is pinned independently of the renderer under test.
const BAD_REQUEST: &str = "Bad Request";
const CLIENT_ID_NOT_VALID: &str = "This client ID isn't valid. Client IDs must not exceed 128 \
     characters and can't start with a dollar sign ($). Enter a different client ID";
const INVALID_THING_NAME: &str = "Invalid thing name specified in request";

/// A valid shadow state document, so no row is refused for its body.
fn state_document() -> Vec<u8> {
    serde_json::to_vec(&json!({"state": {"reported": {"ok": true}}})).expect("serializable")
}

/// The `message` of a response body.
fn message(answer: &Answer) -> String {
    answer
        .json()
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The `traceId` of a response body.
fn trace_id(answer: &Answer) -> String {
    answer
        .json()
        .get("traceId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Whether `value` has the 8-4-4-4-12 hexadecimal shape a `traceId` carries.
fn is_uuid_shaped(value: &str) -> bool {
    let widths = [8usize, 4, 4, 4, 12];
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == widths.len()
        && groups.iter().zip(widths).all(|(group, width)| {
            group.len() == width && group.chars().all(|c| c.is_ascii_hexdigit())
        })
}

/// One request that breaks a constraint the model declares.
struct RefusedCase {
    name: &'static str,
    method: &'static str,
    uri: String,
    body: Vec<u8>,
    /// The status and the error code this plane answers that class of refusal with.
    status: u16,
    code: &'static str,
    /// The whole sentence the body carries.
    expected: &'static str,
    /// The member at fault, which the refusal must NOT name — these sentences reflect
    /// nothing of the request back.
    member: &'static str,
    /// The value the request carried for that member, which the refusal must not echo
    /// either; `None` for a row whose value is too short to tell from ordinary text.
    value: Option<String>,
}

/// One request that is INSIDE every constraint, at the bound the refused row crosses, and
/// what answering it proves the front door let through.
struct AcceptedCase {
    name: &'static str,
    method: &'static str,
    uri: String,
    body: Vec<u8>,
    /// The status the HANDLER answers such a request with: 200 where it can be served, and
    /// the handler's own not-found where the named resource does not exist, which is still
    /// proof the name itself was addressed.
    status: u16,
    /// The sentence the handler's own answer carries, where it is a failure. A row that is
    /// served carries no sentence at all.
    expected: Option<String>,
}

/// A client id 129 characters long: one past the modelled `ClientId` maximum
/// (`smithy_query(query="shape", shape="ClientId")` — `length 1..128`).
fn over_long_client_id() -> String {
    "c".repeat(129)
}

/// A thing name 129 characters long: one past the modelled `ThingName` maximum.
fn over_long_thing_name() -> String {
    "t".repeat(129)
}

fn refused_cases() -> Vec<RefusedCase> {
    let mut cases = vec![
        RefusedCase {
            // The recorded case: one character past `shadowName`'s modelled maximum.
            name: "a shadowName one character past its modelled maximum",
            method: "POST",
            uri: format!("/things/refusalThing/shadow?name={}", "s".repeat(65)),
            body: state_document(),
            status: 400,
            code: INVALID_REQUEST,
            expected: BAD_REQUEST,
            member: "shadowName",
            value: Some("s".repeat(65)),
        },
        RefusedCase {
            name: "a shadowName far past its modelled maximum",
            method: "POST",
            uri: format!("/things/refusalThing/shadow?name={}", "s".repeat(400)),
            body: state_document(),
            status: 400,
            code: INVALID_REQUEST,
            expected: BAD_REQUEST,
            member: "shadowName",
            value: Some("s".repeat(400)),
        },
        RefusedCase {
            name: "a shadowName outside its modelled pattern",
            method: "POST",
            uri: "/things/refusalThing/shadow?name=not%20a%20shadow%21".to_string(),
            body: state_document(),
            status: 400,
            code: INVALID_REQUEST,
            expected: BAD_REQUEST,
            member: "shadowName",
            value: Some("not a shadow!".to_string()),
        },
        RefusedCase {
            // The recorded case of the read path: a shadowName outside the pattern.
            name: "a shadowName on a READ, outside its modelled pattern",
            method: "GET",
            uri: "/things/refusalThing/shadow?name=bad%21shadow".to_string(),
            body: Vec::new(),
            status: 400,
            code: INVALID_REQUEST,
            expected: BAD_REQUEST,
            member: "shadowName",
            value: Some("bad!shadow".to_string()),
        },
        RefusedCase {
            name: "a shadowName on a DELETE, outside its modelled pattern",
            method: "DELETE",
            uri: "/things/refusalThing/shadow?name=bad%21shadow".to_string(),
            body: Vec::new(),
            status: 400,
            code: INVALID_REQUEST,
            expected: BAD_REQUEST,
            member: "shadowName",
            value: Some("bad!shadow".to_string()),
        },
        RefusedCase {
            // `UpdateThingShadow` models no not-found error, so a thing name it cannot
            // resolve is a bad request rather than an absent resource.
            name: "a thingName one character past its modelled maximum, on the write path",
            method: "POST",
            uri: format!("/things/{}/shadow", over_long_thing_name()),
            body: state_document(),
            status: 400,
            code: INVALID_REQUEST,
            expected: BAD_REQUEST,
            member: "thingName",
            value: Some(over_long_thing_name()),
        },
        RefusedCase {
            name: "a thingName outside its modelled pattern, on the write path",
            method: "POST",
            uri: "/things/bad%21thing/shadow".to_string(),
            body: state_document(),
            status: 400,
            code: INVALID_REQUEST,
            expected: BAD_REQUEST,
            member: "thingName",
            value: Some("bad!thing".to_string()),
        },
        RefusedCase {
            // Two members at fault at once: no ONE name's rules were broken, so the terse
            // front-door sentence is what states it.
            name: "a reserved clientId beside a maxResults above its range",
            method: "GET",
            uri: "/connections/%24reserved-client/subscriptions?maxResults=201".to_string(),
            body: Vec::new(),
            status: 400,
            code: INVALID_REQUEST,
            expected: BAD_REQUEST,
            member: "maxResults",
            value: Some("$reserved-client".to_string()),
        },
    ];

    // The client-id rows: every connection operation, and both rules a client id has to
    // satisfy. Each is answered the one client-id sentence.
    for (name, method, uri, value) in [
        (
            "a reserved clientId on GetConnection",
            "GET",
            "/connections/%24reserved-client".to_string(),
            "$reserved-client".to_string(),
        ),
        (
            "a reserved clientId on ListSubscriptions",
            "GET",
            "/connections/%24reserved-client/subscriptions".to_string(),
            "$reserved-client".to_string(),
        ),
        (
            "a reserved clientId on SendDirectMessage",
            "POST",
            "/connections/%24reserved-client/messages?topic=refusal-topic".to_string(),
            "$reserved-client".to_string(),
        ),
        (
            "a reserved clientId on DeleteConnection",
            "DELETE",
            "/connections/%24reserved-client".to_string(),
            "$reserved-client".to_string(),
        ),
        (
            "a clientId one character past its modelled maximum",
            "GET",
            format!("/connections/{}", over_long_client_id()),
            over_long_client_id(),
        ),
        (
            "a clientId far past its modelled maximum",
            "DELETE",
            format!("/connections/{}", "c".repeat(600)),
            "c".repeat(600),
        ),
        (
            "a clientId past its maximum on ListSubscriptions",
            "GET",
            format!("/connections/{}/subscriptions", over_long_client_id()),
            over_long_client_id(),
        ),
    ] {
        cases.push(RefusedCase {
            name,
            method,
            uri,
            body: if method == "POST" {
                b"x".to_vec()
            } else {
                Vec::new()
            },
            status: 400,
            code: INVALID_REQUEST,
            expected: CLIENT_ID_NOT_VALID,
            member: "clientId",
            value: Some(value),
        });
    }

    // The thing-name rows: every shadow-DOCUMENT operation the model gives a not-found
    // error, and both rules a thing name has to satisfy. Each reports the thing as absent.
    for (name, method, uri, value) in [
        (
            "a thingName outside its modelled pattern on GetThingShadow",
            "GET",
            "/things/bad%21thing/shadow".to_string(),
            "bad!thing".to_string(),
        ),
        (
            "a thingName with a path-legal character outside its pattern",
            "GET",
            "/things/bad.thing/shadow".to_string(),
            "bad.thing".to_string(),
        ),
        (
            "a thingName past its modelled maximum on GetThingShadow",
            "GET",
            format!("/things/{}/shadow", over_long_thing_name()),
            over_long_thing_name(),
        ),
        (
            "a thingName outside its modelled pattern on DeleteThingShadow",
            "DELETE",
            "/things/bad%21thing/shadow".to_string(),
            "bad!thing".to_string(),
        ),
        (
            "a thingName past its modelled maximum on DeleteThingShadow",
            "DELETE",
            format!("/things/{}/shadow", over_long_thing_name()),
            over_long_thing_name(),
        ),
    ] {
        cases.push(RefusedCase {
            name,
            method,
            uri,
            body: Vec::new(),
            status: 404,
            code: NOT_FOUND,
            expected: INVALID_THING_NAME,
            member: "thingName",
            value: Some(value),
        });
    }

    cases
}

fn accepted_cases() -> Vec<AcceptedCase> {
    vec![
        AcceptedCase {
            name: "a shadowName exactly at its modelled maximum",
            method: "POST",
            uri: format!("/things/refusalThing/shadow?name={}", "s".repeat(64)),
            body: state_document(),
            status: 200,
            expected: None,
        },
        AcceptedCase {
            name: "a thingName exactly at its modelled maximum",
            method: "POST",
            uri: format!("/things/{}/shadow", "t".repeat(128)),
            body: state_document(),
            status: 200,
            expected: None,
        },
        AcceptedCase {
            name: "a qos at the top of its modelled range",
            method: "POST",
            uri: "/topics/refusal-topic?qos=1&retain=false".to_string(),
            body: b"x".to_vec(),
            status: 200,
            expected: None,
        },
        AcceptedCase {
            name: "a maxResults at the top of its modelled range",
            method: "GET",
            uri: "/retainedMessage?maxResults=200".to_string(),
            body: Vec::new(),
            status: 200,
            expected: None,
        },
        AcceptedCase {
            name: "a pageSize at the top of its modelled range",
            method: "GET",
            uri: "/api/things/shadow/ListNamedShadowsForThing/refusalThing?pageSize=100"
                .to_string(),
            body: Vec::new(),
            status: 200,
            expected: None,
        },
        AcceptedCase {
            // A thing name INSIDE the modelled bounds that no shadow was ever written for
            // is a different 404 from a name this plane cannot resolve: the handler's own
            // not-found names the shadow it looked for.
            name: "a thingName inside its bounds whose shadow was never written",
            method: "GET",
            uri: "/things/absentThing/shadow".to_string(),
            body: Vec::new(),
            status: 404,
            expected: Some("No shadow exists with name: 'absentThing'".to_string()),
        },
        AcceptedCase {
            name: "a thingName at its modelled maximum whose shadow was never written",
            method: "GET",
            uri: format!("/things/{}/shadow", "u".repeat(128)),
            body: Vec::new(),
            status: 404,
            expected: Some(format!("No shadow exists with name: '{}'", "u".repeat(128))),
        },
        AcceptedCase {
            // A client id inside the modelled bounds reaches the handler, which reports the
            // session it holds none of — proof the name itself was addressed.
            name: "a clientId exactly at its modelled maximum",
            method: "GET",
            uri: format!("/connections/{}", "c".repeat(128)),
            body: Vec::new(),
            status: 404,
            expected: Some(
                "The client ID is not found. Verify that the client is connected and try again"
                    .to_string(),
            ),
        },
        AcceptedCase {
            // The modelled pattern bars a LEADING `$` only, so one anywhere else is an
            // ordinary client id.
            name: "a clientId carrying a dollar sign that does not lead it",
            method: "GET",
            uri: "/connections/fleet%24client".to_string(),
            body: Vec::new(),
            status: 404,
            expected: Some(
                "The client ID is not found. Verify that the client is connected and try again"
                    .to_string(),
            ),
        },
        AcceptedCase {
            name: "a clientId of one character, at the bottom of its modelled length",
            method: "DELETE",
            uri: "/connections/q".to_string(),
            body: Vec::new(),
            status: 404,
            expected: Some(
                "The client ID is not found. Verify that the client is connected and try again"
                    .to_string(),
            ),
        },
    ]
}

#[tokio::test]
async fn a_constraint_refusal_carries_this_services_own_error_code() {
    let harness = Harness::new();
    // A thing with a shadow, so the accepted rows that read one are not 404s for a
    // reason that has nothing to do with the constraint.
    harness.update("refusalThing", None, state_document()).await;

    let mut trace_ids: Vec<String> = Vec::new();
    for case in refused_cases() {
        let answer = harness
            .send(case.method, &case.uri, &[], case.body.clone())
            .await;
        assert_eq!(
            answer.status, case.status,
            "case {:?}: expected {}, got {} with body {}",
            case.name,
            case.status,
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.error_code(),
            case.code,
            "case {:?}: expected the error class {:?}, got {}",
            case.name,
            case.code,
            String::from_utf8_lossy(&answer.body)
        );
        // The code a restJson1 client resolves the error SHAPE from must name the same
        // class as the body does.
        assert_eq!(
            answer.error_type.as_deref().unwrap_or_default(),
            case.code,
            "case {:?}: expected x-amzn-errortype {:?}, got {:?}",
            case.name,
            case.code,
            answer.error_type
        );
        // Asserted on the members the service composed, not on the whole body: the
        // body also carries the id this call minted, which no absence assertion may
        // read a value out of (see `Answer::body_without_trace_id`).
        assert!(
            !answer.body_without_trace_id().contains("ValidationException"),
            "case {:?}: ValidationException is not a shape this service returns, got {}",
            case.name,
            String::from_utf8_lossy(&answer.body)
        );
        let stated = message(&answer);
        assert_eq!(
            stated, case.expected,
            "case {:?}: expected this data plane's sentence {:?}, got {stated:?}",
            case.name, case.expected
        );
        assert!(
            !stated.contains(case.member),
            "case {:?}: the refusal must not name the member {:?}, got {stated:?}",
            case.name,
            case.member
        );
        if let Some(value) = &case.value {
            assert!(
                !answer.body_without_trace_id().contains(value.as_str()),
                "case {:?}: the refusal must not echo the value the request carried, got {}",
                case.name,
                answer.body_without_trace_id()
            );
        }
        // Every refusal body carries the correlation id this plane writes beside `message`,
        // and it identifies the REQUEST: no two of them repeat.
        let trace = trace_id(&answer);
        assert!(
            is_uuid_shaped(&trace),
            "case {:?}: expected a UUID-shaped traceId on the refusal, got {trace:?} in body {}",
            case.name,
            String::from_utf8_lossy(&answer.body)
        );
        assert!(
            !trace_ids.contains(&trace),
            "case {:?}: expected a fresh traceId per request, got {trace:?} again",
            case.name
        );
        trace_ids.push(trace);
    }
}

#[tokio::test]
async fn a_request_at_each_modelled_bound_is_not_refused() {
    let harness = Harness::new();
    harness.update("refusalThing", None, state_document()).await;

    for case in accepted_cases() {
        let answer = harness
            .send(case.method, &case.uri, &[], case.body.clone())
            .await;
        assert_eq!(
            answer.status, case.status,
            "case {:?}: expected the bound itself to reach the handler ({}), got {} with body {}",
            case.name,
            case.status,
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        if let Some(expected) = &case.expected {
            // The handler's own answer for the named resource, which is what proves the
            // front door addressed the name rather than refusing it.
            assert_eq!(
                &message(&answer),
                expected,
                "case {:?}: expected the handler's own sentence {expected:?}, got {:?}",
                case.name,
                message(&answer)
            );
        }
    }
}

// =============================================================================
// The MQTT5 OPTIONS a publish asks for
// =============================================================================

/// The Quality of Service levels the broker delivers at, as the model's `Qos` states them
/// (`range {min: 0, max: 1}`,
/// `smithy_query(query="operation", operation="Publish")`) — each a published bound of that
/// range.
const DELIVERED_QOS_LEVELS: [i32; 2] = [0, 1];

/// RULE: a publish asking to be delivered at a Quality of Service the broker does not offer
/// is refused `InvalidRequestException` (HTTP 400) in the sentence that names the LEVEL it
/// was asked for — the one thing the publisher has to change — while each level the broker
/// does deliver at is published. The refused rows span one past each published bound and
/// values far outside the range; the accepted rows are the bounds themselves.
#[tokio::test]
async fn a_quality_of_service_the_broker_does_not_deliver_at_names_the_level_it_was_asked_for() {
    let harness = Harness::new();
    let mut trace_ids: Vec<String> = Vec::new();
    for (case, qos) in [
        ("one above the highest level delivered", "2"),
        ("one below the lowest level delivered", "-1"),
        ("far above the levels delivered", "9"),
        ("far below the levels delivered", "-100"),
    ] {
        // A hierarchical topic, so the level is weighed on the route a real client publishes
        // to and not only on a single-segment one.
        let answer = harness
            .send(
                "POST",
                &format!("/topics/fleet/telemetry?qos={qos}&retain=false"),
                &[],
                b"x".to_vec(),
            )
            .await;
        let expected = format!("QoS {qos} is currently not supported");
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: expected the client-input refusal, got {} with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        let stated = message(&answer);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the sentence {expected:?}, got {stated:?}"
        );
        // The refusal is about the level alone: it states nothing of the topic the
        // publication named.
        assert!(
            !answer.body_without_trace_id().contains("fleet"),
            "case {case:?}: the refusal must state nothing of the topic, got {}",
            answer.body_without_trace_id()
        );
        let trace = trace_id(&answer);
        assert!(
            is_uuid_shaped(&trace),
            "case {case:?}: expected a UUID-shaped traceId, got {trace:?}"
        );
        assert!(
            !trace_ids.contains(&trace),
            "case {case:?}: expected a fresh traceId per request, got {trace:?} again"
        );
        trace_ids.push(trace);
    }

    for qos in DELIVERED_QOS_LEVELS {
        let answer = harness
            .send(
                "POST",
                &format!("/topics/fleet/telemetry?qos={qos}&retain=false"),
                &[],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, message(&answer).as_str()),
            (200, "OK"),
            "case {qos}: expected a level the broker delivers at to be published, got {} with \
             body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
    }
}

/// The header a publish announces its payload's format in, and every value the model admits
/// for it.
///
/// Source: `smithy_query(query="operation", operation="Publish")` — `payloadFormatIndicator`
/// is bound to `x-amz-mqtt5-payload-format-indicator` and targets the enum
/// `PayloadFormatIndicator`, whose values are these two.
const PAYLOAD_FORMAT_INDICATOR_HEADER: &str = "x-amz-mqtt5-payload-format-indicator";
const PAYLOAD_FORMAT_INDICATORS: [&str; 2] = ["UNSPECIFIED_BYTES", "UTF8_DATA"];

/// RULE: a publish announcing a payload format the model does not admit is refused
/// `InvalidRequestException` (HTTP 400) in the indicator's own fixed sentence, which carries
/// nothing of the request, while every value the model does admit is published. The refused
/// rows span an unknown name, the wrong case of an admitted one, a value of another member's
/// enum and an empty header; the accepted rows are the model's own values.
#[tokio::test]
async fn a_payload_format_the_model_does_not_admit_is_refused_in_the_indicators_sentence() {
    let harness = Harness::new();
    const INVALID_PAYLOAD_FORMAT: &str = "Invalid Payload Format Indicator";
    for (case, announced) in [
        ("a format name the enum does not carry", "BINARY"),
        ("an admitted value in the wrong case", "utf8_data"),
        ("an admitted value with a space in it", "UTF8 DATA"),
        ("an empty indicator", ""),
    ] {
        let answer = harness
            .send(
                "POST",
                "/topics/fleet/telemetry?qos=0&retain=false",
                &[(PAYLOAD_FORMAT_INDICATOR_HEADER, announced)],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: expected the client-input refusal, got {} with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        let stated = message(&answer);
        assert_eq!(
            stated, INVALID_PAYLOAD_FORMAT,
            "case {case:?}: expected the sentence {INVALID_PAYLOAD_FORMAT:?}, got {stated:?}"
        );
        assert!(
            is_uuid_shaped(&trace_id(&answer)),
            "case {case:?}: expected a UUID-shaped traceId, got {:?}",
            trace_id(&answer)
        );
    }

    for announced in PAYLOAD_FORMAT_INDICATORS {
        let answer = harness
            .send(
                "POST",
                "/topics/fleet/telemetry?qos=0&retain=false",
                &[(PAYLOAD_FORMAT_INDICATOR_HEADER, announced)],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, message(&answer).as_str()),
            (200, "OK"),
            "case {announced:?}: expected a format the model admits to be published, got {} \
             with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
    }
}

/// The header a request carries its user properties in.
const USER_PROPERTIES_HEADER: &str = "x-amz-mqtt5-user-properties";

/// RULE: one ENTRY of the user-properties document is ONE property — "A JSON string that
/// contains an array of JSON objects. … The following example userProperties parameter is a
/// JSON string which represents two User Properties: `[{"deviceName": "alpha"}, {"deviceCnt":
/// "45"}]`" (`smithy_query(query="doc", shape="PublishRequest", member="userProperties")`) —
/// so a request whose document carries an entry naming several properties at once is refused
/// `InvalidRequestException` (HTTP 400) in that entry's own fixed sentence, and nothing is
/// published. The refused rows span two and three names in one entry, where in the document
/// that entry sits, and the document sent as its own text and base64-encoded; the accepted
/// rows span the documented example, one entry, several entries and the empty document.
#[tokio::test]
async fn a_user_property_entry_naming_several_properties_is_refused() {
    let harness = Harness::new();
    const ONLY_ONE_USER_PROPERTY: &str = "Only one User Property is allowed in single JSONObject";
    let two_names = r#"[{"deviceName": "alpha", "deviceCnt": "45"}]"#;
    for (case, document) in [
        ("two names in the only entry", two_names.to_string()),
        (
            "three names in the only entry",
            r#"[{"a": "1", "b": "2", "c": "3"}]"#.to_string(),
        ),
        (
            "two names in the first of two entries",
            r#"[{"a": "1", "b": "2"}, {"c": "3"}]"#.to_string(),
        ),
        (
            "two names in the last of three entries",
            r#"[{"a": "1"}, {"b": "2"}, {"c": "3", "d": "4"}]"#.to_string(),
        ),
        (
            "two names in the only entry, base64-encoded as an SDK sends it",
            aws_smithy_types::base64::encode(two_names),
        ),
    ] {
        let answer = harness
            .send(
                "POST",
                "/topics/fleet/telemetry?qos=0&retain=true",
                &[(USER_PROPERTIES_HEADER, document.as_str())],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: expected the client-input refusal, got {} with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        let stated = message(&answer);
        assert_eq!(
            stated, ONLY_ONE_USER_PROPERTY,
            "case {case:?}: expected the sentence {ONLY_ONE_USER_PROPERTY:?}, got {stated:?}"
        );
        // The refusal states nothing of the document: not a name it carried, not how many.
        assert!(
            !answer.body_without_trace_id().contains("device"),
            "case {case:?}: the refusal must state nothing of the document, got {}",
            answer.body_without_trace_id()
        );
    }

    // Nothing of a refused publication was retained, which is what makes the refusal one
    // taken before the message was taken.
    let retained = harness.get_retained_message("fleet%2Ftelemetry").await;
    assert_eq!(
        retained.status, 404,
        "expected a refused publication to have retained nothing, got {} with body {}",
        retained.status,
        String::from_utf8_lossy(&retained.body)
    );

    for (case, document) in [
        (
            "the documented example, two entries of one name each",
            r#"[{"deviceName": "alpha"}, {"deviceCnt": "45"}]"#.to_string(),
        ),
        ("one entry of one name", r#"[{"deviceName": "alpha"}]"#.to_string()),
        (
            "five entries of one name each",
            r#"[{"a": "1"}, {"b": "2"}, {"c": "3"}, {"d": "4"}, {"e": "5"}]"#.to_string(),
        ),
        ("the empty document, which names no property", "[]".to_string()),
        (
            "the documented example base64-encoded",
            aws_smithy_types::base64::encode(r#"[{"deviceName": "alpha"}, {"deviceCnt": "45"}]"#),
        ),
    ] {
        let answer = harness
            .send(
                "POST",
                "/topics/fleet/telemetry?qos=0&retain=false",
                &[(USER_PROPERTIES_HEADER, document.as_str())],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, message(&answer).as_str()),
            (200, "OK"),
            "case {case:?}: expected a document of one-property entries to be published, got \
             {} with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
    }
}

/// The header a request carries its correlation data in.
const CORRELATION_DATA_HEADER: &str = "x-amz-mqtt5-correlation-data";

/// RULE: the correlation data a request carries is BINARY, carried base64-encoded in its
/// header — "The base64-encoded binary data used by the sender of the request message to
/// identify which request the response message is for when it's received"
/// (`smithy_query(query="doc", shape="PublishRequest", member="correlationData")`) — so a
/// header whose text is no base64 encoding is refused `InvalidRequestException` (HTTP 400) in
/// the fixed base64 sentence, and nothing is published. The refused rows span a character
/// outside the alphabet, a length no encoding has, broken padding and padding in the middle;
/// the accepted rows span text, binary and empty bytes encoded, and no header at all.
#[tokio::test]
async fn correlation_data_that_is_no_base64_encoding_is_refused() {
    let harness = Harness::new();
    const INVALID_BASE64: &str = "Invalid Base64 string";
    for (case, header) in [
        ("a character outside the base64 alphabet", "corr-7"),
        ("a space inside the value", "Y29y ci03"),
        ("one character too many for any encoding", "Y29yci03Y"),
        ("padding where no padding belongs", "Y29=yci03"),
        ("padding alone", "="),
    ] {
        let answer = harness
            .send(
                "POST",
                "/topics/fleet/telemetry?qos=0&retain=true",
                &[(CORRELATION_DATA_HEADER, header)],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: expected the client-input refusal, got {} with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        let stated = message(&answer);
        assert_eq!(
            stated, INVALID_BASE64,
            "case {case:?}: expected the sentence {INVALID_BASE64:?}, got {stated:?}"
        );
    }

    // Nothing of a refused publication was retained.
    let retained = harness.get_retained_message("fleet%2Ftelemetry").await;
    assert_eq!(
        retained.status, 404,
        "expected a refused publication to have retained nothing, got {} with body {}",
        retained.status,
        String::from_utf8_lossy(&retained.body)
    );

    let binary = aws_smithy_types::base64::encode([0x00u8, 0xff, 0x10].as_slice());
    for (case, header) in [
        ("text encoded", aws_smithy_types::base64::encode("corr-7")),
        ("binary encoded", binary),
        ("two bytes encoded, which needs padding", "3q0=".to_string()),
        ("no bytes at all", String::new()),
    ] {
        let answer = harness
            .send(
                "POST",
                "/topics/fleet/telemetry?qos=0&retain=false",
                &[(CORRELATION_DATA_HEADER, header.as_str())],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, message(&answer).as_str()),
            (200, "OK"),
            "case {case:?}: expected base64 correlation data to be published, got {} with \
             body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
    }
}

// =============================================================================
// The named-shadow LISTING route's own refusals: the values it weighs for itself
// =============================================================================

/// The widest message expiry interval MQTT 5's own property holds: a four-byte unsigned
/// integer, which is the bound this plane states for `messageExpiry` (modelled `long`, so the
/// model declares no bound of its own —
/// `smithy_query(query="operation", operation="Publish")`).
const MAX_MESSAGE_EXPIRY: i64 = u32::MAX as i64;

/// RULE: the expiry interval a publication asks for travels as MQTT 5's own Message Expiry
/// Interval, a four-byte unsigned integer, so an interval that property cannot hold is
/// refused `InvalidRequestException` (HTTP 400) in the fixed sentence that states the
/// property's width, and nothing is published. The refused rows are one past each end of that
/// width and values far outside it; the accepted rows are each published bound and the
/// modelled default.
#[tokio::test]
async fn a_message_expiry_interval_the_mqtt_property_cannot_hold_is_refused() {
    let harness = Harness::new();
    const INVALID_MESSAGE_EXPIRY: &str =
        "Message expiry interval must be an unsigned 4-byte integer";
    for (case, requested) in [
        ("one past the widest interval", MAX_MESSAGE_EXPIRY + 1),
        ("one below zero", -1_i64),
        ("far past the widest interval", MAX_MESSAGE_EXPIRY * 1_000),
        ("far below zero", -4_000_000_000_i64),
    ] {
        let answer = harness
            .send(
                "POST",
                &format!("/topics/fleet/telemetry?qos=0&retain=true&messageExpiry={requested}"),
                &[],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: expected the client-input refusal, got {} with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        let stated = message(&answer);
        assert_eq!(
            stated, INVALID_MESSAGE_EXPIRY,
            "case {case:?}: expected the sentence {INVALID_MESSAGE_EXPIRY:?}, got {stated:?}"
        );
    }

    // Nothing of a refused publication was retained.
    let retained = harness.get_retained_message("fleet%2Ftelemetry").await;
    assert_eq!(
        retained.status, 404,
        "expected a refused publication to have retained nothing, got {} with body {}",
        retained.status,
        String::from_utf8_lossy(&retained.body)
    );

    for (case, requested) in [
        ("the widest interval the property holds", MAX_MESSAGE_EXPIRY),
        ("zero, the modelled default, which is no expiry", 0),
        ("one second", 1),
        ("an hour", 3_600),
    ] {
        let answer = harness
            .send(
                "POST",
                &format!("/topics/fleet/telemetry?qos=0&retain=false&messageExpiry={requested}"),
                &[],
                b"x".to_vec(),
            )
            .await;
        assert_eq!(
            (answer.status, message(&answer).as_str()),
            (200, "OK"),
            "case {case:?}: expected an interval the property holds to be published, got {} \
             with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
    }
}

/// The published maximum length of a `thingName`, as the model's `ThingName` states it
/// (`length {min: 1, max: 128}`, `smithy_query(query="shape", shape="ThingName")`).
const THING_NAME_MAX: usize = 128;

/// One thing name the model does not admit, as the listing route is asked for it.
struct IllegalThingName {
    case: &'static str,
    /// The name as a request path carries it, percent-encoded where a character of it is
    /// not path-legal.
    encoded: String,
    /// The same name as the service reads it, which is what its refusal must state.
    thing: String,
}

fn illegal(case: &'static str, encoded: &str, thing: &str) -> IllegalThingName {
    IllegalThingName {
        case,
        encoded: encoded.to_string(),
        thing: thing.to_string(),
    }
}

/// Rows differing in which character puts the name outside the modelled pattern, how far
/// past the modelled maximum length it is, and whether both bounds are broken at once. The
/// recorded case (a name carrying `!`) is one row among them.
fn illegal_thing_names() -> Vec<IllegalThingName> {
    let mut rows = vec![
        illegal("an exclamation mark", "verb%21thing", "verb!thing"),
        illegal("a full stop, which a path carries as it is", "bad.thing", "bad.thing"),
        illegal("a space", "two%20words", "two words"),
        illegal("a number sign", "thing%231", "thing#1"),
        illegal("a plus sign", "thing%2B1", "thing+1"),
        illegal("an asterisk", "thing%2A", "thing*"),
        illegal("a non-ASCII letter", "thing%C3%A9", "thingé"),
        illegal("an at sign and a dollar sign", "a%40b%24c", "a@b$c"),
    ];
    // Past the maximum length, with the pattern itself satisfied.
    for (case, length) in [
        ("one character past the maximum length", THING_NAME_MAX + 1),
        ("far past the maximum length", THING_NAME_MAX + 72),
    ] {
        let thing = "t".repeat(length);
        rows.push(illegal(case, &thing, &thing));
    }
    // Both bounds broken by one name.
    rows.push(illegal(
        "past the maximum length AND outside the pattern",
        &format!("{}%21", "u".repeat(THING_NAME_MAX)),
        &format!("{}!", "u".repeat(THING_NAME_MAX)),
    ));
    rows
}

/// Thing names the model DOES admit, which the listing must answer rather than refuse:
/// the published length bounds, and each character class the pattern admits.
fn legal_thing_names() -> Vec<(&'static str, String)> {
    vec![
        (
            "a single character, at the bottom of the modelled length",
            "a".to_string(),
        ),
        ("exactly the maximum length", "t".repeat(THING_NAME_MAX)),
        (
            "one short of the maximum length",
            "t".repeat(THING_NAME_MAX - 1),
        ),
        (
            "every character class the pattern admits",
            "Fleet:9_edge-A".to_string(),
        ),
        ("digits alone", "20261128".to_string()),
        (
            "a leading colon, which the pattern admits anywhere",
            ":leading-colon".to_string(),
        ),
    ]
}

/// The named-shadow listing route, for a thing name already encoded for a path.
fn listing_uri(encoded: &str) -> String {
    format!("/api/things/shadow/ListNamedShadowsForThing/{encoded}")
}

/// The `results` of a listing that must have succeeded.
fn listed_names(case: &str, answer: &Answer) -> Vec<String> {
    assert_eq!(
        answer.status,
        200,
        "case {case:?}: expected a name the model admits to be listed, got {} with body {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    answer
        .json()
        .get("results")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a results list, got body {}",
                String::from_utf8_lossy(&answer.body)
            )
        })
        .iter()
        .map(|value| value.as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn the_listing_route_refuses_an_illegal_thing_name_as_a_malformed_request() {
    let harness = Harness::new();

    for row in illegal_thing_names() {
        let answer = harness
            .send("GET", &listing_uri(&row.encoded), &[], Vec::new())
            .await;
        assert_eq!(
            answer.status,
            400,
            "case {:?}: expected 400 for a thing name the model does not admit, got {} with \
             body {}",
            row.case,
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.error_code(),
            INVALID_REQUEST,
            "case {:?}: expected the error class {INVALID_REQUEST:?}, got body {}",
            row.case,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.error_type.as_deref().unwrap_or_default(),
            INVALID_REQUEST,
            "case {:?}: expected x-amzn-errortype {INVALID_REQUEST:?}, got {:?}",
            row.case,
            answer.error_type
        );
        let expected = format!("Invalid ThingName: \"{}\"", row.thing);
        assert_eq!(
            message(&answer),
            expected,
            "case {:?}: expected the sentence {expected:?}, got {:?}",
            row.case,
            message(&answer)
        );
        assert!(
            is_uuid_shaped(&trace_id(&answer)),
            "case {:?}: expected a UUID-shaped traceId on the refusal, got body {}",
            row.case,
            String::from_utf8_lossy(&answer.body)
        );
        assert!(
            !answer.body_without_trace_id().contains("ValidationException"),
            "case {:?}: ValidationException is not a shape this service returns, got {}",
            row.case,
            answer.body_without_trace_id()
        );
    }
}

#[tokio::test]
async fn the_shadow_document_route_still_reports_the_same_name_as_an_absent_thing() {
    let harness = Harness::new();

    // The same names, on the route that resolves the thing before it looks at the shadow:
    // the 400-versus-404 split is the whole signal, so the listing route's refusal must
    // leave this one where it was.
    for row in illegal_thing_names() {
        for method in ["GET", "DELETE"] {
            let answer = harness
                .send(method, &format!("/things/{}/shadow", row.encoded), &[], Vec::new())
                .await;
            assert_eq!(
                answer.status,
                404,
                "case {:?} ({method}): expected the document route to report the thing absent, \
                 got {} with body {}",
                row.case,
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            assert_eq!(
                answer.error_code(),
                NOT_FOUND,
                "case {:?} ({method}): expected the error class {NOT_FOUND:?}, got body {}",
                row.case,
                String::from_utf8_lossy(&answer.body)
            );
            assert_eq!(
                message(&answer),
                INVALID_THING_NAME,
                "case {:?} ({method}): expected this plane's thing-name sentence, got {:?}",
                row.case,
                message(&answer)
            );
        }
    }
}

#[tokio::test]
async fn a_thing_name_the_model_admits_is_listed_and_never_refused() {
    let harness = Harness::new();

    for (case, thing) in legal_thing_names() {
        // Nothing written for it yet: a name inside the bounds is a listing with no items,
        // never a refusal of the name.
        let empty = harness.send("GET", &listing_uri(&thing), &[], Vec::new()).await;
        assert!(
            listed_names(case, &empty).is_empty(),
            "case {case:?}: expected an empty listing before any write, got body {}",
            String::from_utf8_lossy(&empty.body)
        );

        // And the same name, written to, lists the shadow back: the name was addressed,
        // not merely let through.
        let written = harness.update(&thing, Some("cfg"), state_document()).await;
        assert_eq!(
            written.status,
            200,
            "case {case:?}: expected the setup write to be accepted, got {} with body {}",
            written.status,
            String::from_utf8_lossy(&written.body)
        );
        let listed = harness.send("GET", &listing_uri(&thing), &[], Vec::new()).await;
        assert_eq!(
            listed_names(case, &listed),
            vec!["cfg".to_string()],
            "case {case:?}: expected the written shadow name to be listed, got body {}",
            String::from_utf8_lossy(&listed.body)
        );
    }
}

/// The published bounds of the listing's page size, as
/// `smithy_query(query="operation", operation="ListNamedShadowsForThing")` states it
/// (`pageSize` carries `range {min: 1, max: 100}`). The FLOOR is a bound on the request and
/// the ceiling is the largest page the listing answers, so a bigger page than it answers is
/// served that page rather than refused — the rows below are split on exactly that.
const PAGE_SIZE_FLOOR: i64 = 1;
const PAGE_SIZE_CEILING: i64 = 100;

#[tokio::test]
async fn the_listing_route_states_the_page_size_it_will_not_page_by() {
    let harness = Harness::new();
    harness.update("refusalThing", None, state_document()).await;

    // Rows one step below the floor, and far below it: a page size below the floor asks for
    // no page at all.
    for (case, page_size) in [
        ("one below the floor", PAGE_SIZE_FLOOR - 1),
        ("far below the floor", -7),
    ] {
        let answer = harness
            .send(
                "GET",
                &format!("{}?pageSize={page_size}", listing_uri("refusalThing")),
                &[],
                Vec::new(),
            )
            .await;
        assert_eq!(
            answer.status,
            400,
            "case {case:?} (pageSize={page_size}): expected 400, got {} with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.error_code(),
            INVALID_REQUEST,
            "case {case:?}: expected the error class {INVALID_REQUEST:?}, got body {}",
            String::from_utf8_lossy(&answer.body)
        );
        let expected = format!("Invalid pageSize: {page_size}");
        assert_eq!(
            message(&answer),
            expected,
            "case {case:?}: expected the sentence {expected:?}, got {:?}",
            message(&answer)
        );
        assert!(
            is_uuid_shaped(&trace_id(&answer)),
            "case {case:?}: expected a UUID-shaped traceId on the refusal, got body {}",
            String::from_utf8_lossy(&answer.body)
        );
    }

    // Each published bound itself, a size between them, and a page BIGGER than the listing
    // answers is paged by rather than refused: the ceiling bounds the page the listing
    // returns, not the page a caller may ask for.
    for (case, page_size) in [
        ("the floor", PAGE_SIZE_FLOOR),
        ("between the bounds", 50),
        ("the ceiling", PAGE_SIZE_CEILING),
        ("one above the ceiling", PAGE_SIZE_CEILING + 1),
        ("far above the ceiling", 10_000),
    ] {
        let answer = harness
            .send(
                "GET",
                &format!("{}?pageSize={page_size}", listing_uri("refusalThing")),
                &[],
                Vec::new(),
            )
            .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?} (pageSize={page_size}): expected the bound itself to be paged by, \
             got {} with body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
    }
}

#[tokio::test]
async fn the_listing_route_states_a_page_token_it_did_not_issue() {
    let harness = Harness::new();
    harness.update("refusalThing", None, state_document()).await;

    // `nextToken` carries no bound the model states — it is the listing's own opaque cursor —
    // so the listing weighs it itself. The rows span the forms a token can take that are not
    // a cursor this listing issued.
    for (case, token) in [
        ("not a number at all", "not-a-token"),
        ("a forged base64-looking cursor", "YzJsdGNtVmhiQzFtYjNKbg"),
        ("negative", "-1"),
        ("fractional", "1.5"),
        ("empty", ""),
        ("a number with trailing text", "3rd"),
    ] {
        let answer = harness
            .send(
                "GET",
                &format!("{}?nextToken={token}", listing_uri("refusalThing")),
                &[],
                Vec::new(),
            )
            .await;
        assert_eq!(
            answer.status,
            400,
            "case {case:?}: expected 400 for a token this listing never issued, got {} with \
             body {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            answer.error_code(),
            INVALID_REQUEST,
            "case {case:?}: expected the error class {INVALID_REQUEST:?}, got body {}",
            String::from_utf8_lossy(&answer.body)
        );
        assert_eq!(
            message(&answer),
            "Invalid nextToken",
            "case {case:?}: expected the listing's page-token sentence, got {:?}",
            message(&answer)
        );
        // The cursor is the caller's own opaque value: the refusal reflects none of it back.
        if token.len() > 3 {
            assert!(
                !answer.body_without_trace_id().contains(token),
                "case {case:?}: the refusal must not echo the token, got {}",
                answer.body_without_trace_id()
            );
        }
    }

    // A token this listing DID issue still continues the page it was issued for.
    harness.update("refusalThing", Some("aa"), state_document()).await;
    harness.update("refusalThing", Some("bb"), state_document()).await;
    let first = harness
        .send(
            "GET",
            &format!("{}?pageSize={PAGE_SIZE_FLOOR}", listing_uri("refusalThing")),
            &[],
            Vec::new(),
        )
        .await;
    let token = first
        .json()
        .get("nextToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !token.is_empty(),
        "expected a continuation token on a partial page, got body {}",
        String::from_utf8_lossy(&first.body)
    );
    let second = harness
        .send(
            "GET",
            &format!(
                "{}?pageSize={PAGE_SIZE_FLOOR}&nextToken={token}",
                listing_uri("refusalThing")
            ),
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(
        listed_names("a token this listing issued", &second),
        vec!["bb".to_string()],
        "expected the issued token to continue the listing, got body {}",
        String::from_utf8_lossy(&second.body)
    );
}

// =============================================================================
// The PAGE a listing is asked for: the paging member each listing weighs for itself
// =============================================================================

/// The sentences the three listings state their own paging member in, written out here
/// rather than taken from the crate so the wording is pinned independently of the renderer
/// under test. Each listing's wording is its OWN: the same member on two operations is not
/// stated alike, and one of the three names the value back while the others do not.
const MAX_RESULTS_OUT_OF_RANGE: &str = "Invalid maxResults value: Invalid max results parameter";
const SUBSCRIPTION_MAX_RESULTS: &str = "Invalid maxResults value.";
const UNREADABLE_PAGE_SIZE: &str = "Invalid pageSize";

/// The error shape the framework renders a request it could not READ under, which this
/// service's model does not declare: it must appear in no answer of this plane, since an
/// SDK's modelled-error dispatch cannot match it.
const UNMODELLED_SHAPE: &str = "ValidationException";

/// One listing's paging member, as the model binds and bounds it.
struct PagingMember {
    /// The listing, which is what makes each case name unique.
    operation: &'static str,
    /// The route the listing is asked on, with no query of its own.
    uri: &'static str,
    /// The query parameter the page size is bound to.
    member: &'static str,
    /// The published bounds of that member's modelled range.
    floor: i64,
    ceiling: i64,
    /// The status the listing answers a page size INSIDE that range with: the page where it
    /// can be served, and the handler's own not-found for a client id holding no session —
    /// which is still proof the page size itself was paged by rather than refused.
    accepted_status: u16,
    /// Whether a page size ABOVE the modelled maximum is a bound on the REQUEST, refused, or
    /// a ceiling on the PAGE, served. The two paging members differ here, so the rows below
    /// are split on it rather than assuming one answer for both.
    refuses_above_the_ceiling: bool,
    /// The sentence this listing states a page size it READ and found outside the range in,
    /// handed the value the request carried — which a sentence of fixed text ignores.
    out_of_range: fn(&str) -> String,
    /// The sentence it states a page size its modelled type cannot read at all in.
    unreadable: fn(&str) -> String,
}

/// The paging member of every listing this plane serves, with the bounds and the wording the
/// model and the service's recorded wire state for each.
///
/// Source: `smithy_query(query="operation", operation="ListRetainedMessages,ListSubscriptions,
/// ListNamedShadowsForThing")` — `maxResults` carries `range {min: 1, max: 200}` on the first
/// two and `pageSize` carries `range {min: 1, max: 100}` on the third, each bound to the query
/// and targeting a modelled `integer`.
fn paging_members() -> Vec<PagingMember> {
    vec![
        PagingMember {
            operation: "ListRetainedMessages",
            uri: "/retainedMessage",
            member: "maxResults",
            floor: 1,
            ceiling: 200,
            accepted_status: 200,
            refuses_above_the_ceiling: true,
            out_of_range: |_value| MAX_RESULTS_OUT_OF_RANGE.to_string(),
            unreadable: |value| format!("Invalid maxResults value: {value}"),
        },
        PagingMember {
            operation: "ListSubscriptions",
            uri: "/connections/refusal-client/subscriptions",
            member: "maxResults",
            floor: 1,
            ceiling: 200,
            // No session was ever opened for that client id, so a page size the front door
            // let through reaches the handler's own not-found.
            accepted_status: 404,
            refuses_above_the_ceiling: true,
            out_of_range: |_value| SUBSCRIPTION_MAX_RESULTS.to_string(),
            unreadable: |_value| SUBSCRIPTION_MAX_RESULTS.to_string(),
        },
        PagingMember {
            operation: "ListNamedShadowsForThing",
            uri: "/api/things/shadow/ListNamedShadowsForThing/refusalThing",
            member: "pageSize",
            floor: 1,
            ceiling: 100,
            accepted_status: 200,
            // The named-shadow listing's ceiling bounds the page it ANSWERS: asked for a
            // bigger page than it pages by, it answers the biggest page it has.
            refuses_above_the_ceiling: false,
            out_of_range: |value| format!("Invalid pageSize: {value}"),
            unreadable: |_value| UNREADABLE_PAGE_SIZE.to_string(),
        },
    ]
}

/// What a refusal of this plane carries whatever the member at fault: the status, this
/// service's own client-input error in both places it is named, the sentence, and a
/// correlation id — and never the shape the framework renders an unreadable request under.
fn assert_stated_refusal(case: &str, answer: &Answer, expected: &str) {
    assert_eq!(
        answer.status,
        400,
        "case {case:?}: expected 400, got {} with body {}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );
    assert_eq!(
        answer.error_type.as_deref(),
        Some(INVALID_REQUEST),
        "case {case:?}: expected {INVALID_REQUEST:?} on x-amzn-errortype, got {:?}",
        answer.error_type
    );
    assert_eq!(
        answer.error_code(),
        INVALID_REQUEST,
        "case {case:?}: expected {INVALID_REQUEST:?} in the body, got {}",
        String::from_utf8_lossy(&answer.body)
    );
    assert_eq!(
        message(answer),
        expected,
        "case {case:?}: expected the sentence {expected:?}, got {:?}",
        message(answer)
    );
    assert!(
        !answer.body_without_trace_id().contains(UNMODELLED_SHAPE),
        "case {case:?}: no answer of this plane names {UNMODELLED_SHAPE:?}, got {}",
        answer.body_without_trace_id()
    );
    let trace = trace_id(answer);
    assert!(
        is_uuid_shaped(&trace),
        "case {case:?}: expected a UUID-shaped traceId, got {trace:?} in body {}",
        String::from_utf8_lossy(&answer.body)
    );
}

#[tokio::test]
async fn each_listing_states_its_own_sentence_for_a_page_size_outside_its_modelled_range() {
    let harness = Harness::new();
    harness.update("refusalThing", None, state_document()).await;

    for member in paging_members() {
        // Rows differing in which bound the value breaks and how far past it the value is:
        // one below the floor, far below it, and — for a listing whose ceiling bounds the
        // request rather than the page — one past the ceiling and far past it.
        let mut sizes = vec![member.floor - 1, member.floor - 4];
        if member.refuses_above_the_ceiling {
            sizes.extend([member.ceiling + 1, member.ceiling * 10]);
        }
        for page_size in sizes {
            let case = format!(
                "{} with {}={page_size}, outside {}..{}",
                member.operation, member.member, member.floor, member.ceiling
            );
            let answer = harness
                .send(
                    "GET",
                    &format!("{}?{}={page_size}", member.uri, member.member),
                    &[],
                    Vec::new(),
                )
                .await;
            let expected = (member.out_of_range)(&page_size.to_string());
            assert_stated_refusal(&case, &answer, &expected);
        }
    }
}

#[tokio::test]
async fn each_listing_states_its_own_sentence_for_a_page_size_it_cannot_read() {
    let harness = Harness::new();
    harness.update("refusalThing", None, state_document()).await;

    for member in paging_members() {
        // Rows differing in WHY the text is no value of the member's modelled integer type:
        // letters, a decimal point, a hexadecimal literal, a thousands separator, and a
        // number wider than the modelled integer.
        for page_size in ["abc", "1.5", "0x10", "1%2C000", "2147483648", "ten"] {
            let case = format!(
                "{} with {}={page_size}, which is no integer",
                member.operation, member.member
            );
            let answer = harness
                .send(
                    "GET",
                    &format!("{}?{}={page_size}", member.uri, member.member),
                    &[],
                    Vec::new(),
                )
                .await;
            // The sentence that names the value names it DECODED, as the deserializer binds
            // it, so the one percent-encoded row is compared against its decoded form.
            let decoded = page_size.replace("%2C", ",");
            let expected = (member.unreadable)(&decoded);
            assert_stated_refusal(&case, &answer, &expected);
            // Whatever read the value, its own words stay out of the answer.
            assert!(
                !answer.body_without_trace_id().contains("i32"),
                "case {case:?}: the reader's own words must not reach the wire, got {}",
                answer.body_without_trace_id()
            );
        }
    }
}

#[tokio::test]
async fn a_page_size_inside_the_modelled_range_is_paged_by_rather_than_refused() {
    let harness = Harness::new();
    harness.update("refusalThing", None, state_document()).await;

    for member in paging_members() {
        // Both published bounds, a size between them, the listing asked for no page size at
        // all, and — where the ceiling bounds the page the listing answers rather than the
        // page a caller may ask for — a page bigger than it answers.
        let mut sizes = vec![
            Some(member.floor),
            Some(member.ceiling),
            Some((member.floor + member.ceiling) / 2),
            None,
        ];
        if !member.refuses_above_the_ceiling {
            sizes.extend([Some(member.ceiling + 1), Some(member.ceiling * 10)]);
        }
        for page_size in sizes {
            let case = format!(
                "{} with {}={page_size:?}, inside {}..{}",
                member.operation, member.member, member.floor, member.ceiling
            );
            let query = match page_size {
                Some(size) => format!("?{}={size}", member.member),
                None => String::new(),
            };
            let answer = harness
                .send("GET", &format!("{}{query}", member.uri), &[], Vec::new())
                .await;
            assert_eq!(
                answer.status, member.accepted_status,
                "case {case:?}: expected the bound itself to reach the handler ({}), got {} \
                 with body {}",
                member.accepted_status,
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
        }
    }
}
