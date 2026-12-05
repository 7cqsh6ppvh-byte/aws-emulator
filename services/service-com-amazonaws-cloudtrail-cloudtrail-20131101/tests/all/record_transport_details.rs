// SPDX-License-Identifier: CC0-1.0

//! The TRANSPORT a recorded call arrived over: the `tlsDetails` every CloudTrail record of a
//! call a client made over its own connection carries.
//!
//! RULE: a record of a call a client made directly states the transport that call arrived
//! over — `tlsVersion`, the protocol version the connection settled on, spelled
//! `TLSv1.<minor>` and never below the floor a current client negotiates; `cipherSuite`, the
//! non-empty name of the suite it settled on; and `clientProvidedHostHeader`, the host the
//! CLIENT itself addressed, taken from the request's own `Host` header, host alone with no
//! scheme and no port. The version and the suite are the endpoint's, so every record of this
//! emulator's one API endpoint states the same two; the host is the client's claim, so it is
//! whatever that client wrote, and a request that claimed none carries no such member rather
//! than a host nothing claimed.
//!
//! It is a property of RECORDING a call rather than of any one operation, so the rows span
//! what that generalises over: the FORM the client addressed the endpoint by (a service
//! endpoint's name, a name carrying the port it dialled, an address literal with a port, an
//! IPv6 literal, and no `Host` header at all), the operation's read/write kind, and the
//! call's outcome (served and refused).
//!
//! Every case goes over the wire through the shared [`super::emulator`] harness — an
//! `awsJson1_1` `POST /` carrying the `Host` header the row's client addressed — and reads the
//! record back through `LookupEvents`, so what is asserted is what an audit consumer sees end
//! to end. Nothing is seeded: every record under test was made by a call this suite drove.

use serde_json::{json, Value};

use crate::emulator::Emulator;

/// The member a record states its call's transport in, and the three members that object
/// carries.
const TRANSPORT_MEMBER: &str = "tlsDetails";
const VERSION_MEMBER: &str = "tlsVersion";
const SUITE_MEMBER: &str = "cipherSuite";
const HOST_MEMBER: &str = "clientProvidedHostHeader";

/// How a record spells a protocol version, and the oldest version a current client
/// negotiates: CloudTrail writes the version as `TLSv1.<minor>`, and an SDK of today settles
/// on TLS 1.2 or better.
const VERSION_PREFIX: &str = "TLSv1.";
const OLDEST_NEGOTIATED_MINOR: u32 = 2;

/// The host the lookups themselves address the endpoint by, so every record this suite reads
/// back — the lookups' own among them — is the record of a call that claimed a host.
const LOOKUP_HOST: &str = "cloudtrail.us-east-1.amazonaws.com";

/// The records event history holds for `event_name`, newest first, as the parsed
/// `CloudTrailEvent` document of each.
async fn recorded(emulator: &Emulator, event_name: &str, case: &str) -> Vec<Value> {
    let reply = emulator
        .call_addressed(
            "LookupEvents",
            Some(LOOKUP_HOST),
            &json!({
                "LookupAttributes": [
                    {"AttributeKey": "EventName", "AttributeValue": event_name},
                ],
                "MaxResults": 50,
            }),
        )
        .await;
    reply.expect_ok(case)["Events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|event| {
            let document = event["CloudTrailEvent"].as_str().unwrap_or_default();
            serde_json::from_str(document).unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: a served CloudTrailEvent must be JSON, got {error}: \
                     {document}"
                )
            })
        })
        .collect()
}

/// One row: a call a client made, the `Host` header it addressed the endpoint with, and the
/// host its record must report.
struct Row {
    /// What the row is called in a failure.
    case: &'static str,
    /// The operation the client called.
    operation: &'static str,
    /// The body it called with.
    body: Value,
    /// The `Host` header it wrote, or `None` for a client that wrote none.
    host: Option<&'static str>,
    /// The host the record must report, or `None` where the client claimed none.
    reported_host: Option<&'static str>,
    /// Whether the call is SERVED (as against refused with a 4xx).
    served: bool,
}

/// The `tlsDetails` object of `record`, which every record of a client's own call carries.
fn transport(record: &Value, case: &str) -> Value {
    record.get(TRANSPORT_MEMBER).cloned().unwrap_or_else(|| {
        let members: Vec<&String> = record
            .as_object()
            .map(|object| object.keys().collect())
            .unwrap_or_default();
        panic!(
            "case {case:?}: expected the record to carry {TRANSPORT_MEMBER}, got the members \
             {members:?} in {record}"
        )
    })
}

/// RULE: every record of a call a client made over its own connection states that call's
/// transport — the version and the suite the connection settled on, and the host the client
/// itself addressed.
#[tokio::test]
async fn every_record_states_the_transport_its_call_arrived_over() {
    let emulator = Emulator::new();

    let rows = [
        Row {
            case: "a read addressed by the service endpoint's own name",
            operation: "DescribeTrails",
            body: json!({"trailNameList": ["transport-read"]}),
            host: Some("cloudtrail.us-east-1.amazonaws.com"),
            reported_host: Some("cloudtrail.us-east-1.amazonaws.com"),
            served: true,
        },
        Row {
            case: "a write addressed by a name carrying the port the client dialled",
            operation: "CreateEventDataStore",
            body: json!({"Name": "transport-store"}),
            host: Some("cloudtrail.us-east-1.amazonaws.com:443"),
            reported_host: Some("cloudtrail.us-east-1.amazonaws.com"),
            served: true,
        },
        Row {
            case: "a read addressed by an address literal and a port",
            operation: "ListTrails",
            body: json!({}),
            host: Some("127.0.0.1:9297"),
            reported_host: Some("127.0.0.1"),
            served: true,
        },
        Row {
            case: "a read addressed by an IPv6 literal and a port",
            operation: "ListEventDataStores",
            body: json!({}),
            host: Some("[::1]:9297"),
            reported_host: Some("[::1]"),
            served: true,
        },
        Row {
            case: "a REFUSED read",
            operation: "GetTrailStatus",
            body: json!({"Name": "no-such-trail"}),
            host: Some("localhost:9297"),
            reported_host: Some("localhost"),
            // Refused with a 4xx, and recorded exactly as a served call is.
            served: false,
        },
        Row {
            case: "a read whose client wrote no Host header at all",
            operation: "DescribeTrails",
            body: json!({"trailNameList": ["transport-hostless"]}),
            host: None,
            reported_host: None,
            served: true,
        },
    ];

    // The version and the suite belong to the ENDPOINT, so every record states the same two;
    // collected here and compared across the rows.
    let mut endpoint_handshake: Option<(String, String)> = None;

    for row in &rows {
        let Row {
            case,
            operation,
            body,
            host,
            reported_host,
            served,
        } = row;
        let reply = emulator.call_addressed(operation, *host, body).await;
        if *served {
            reply.expect_ok(case);
        } else {
            assert!(
                (400..500).contains(&reply.status),
                "case {case:?}: expected a 4xx refusal, got {reply:?}"
            );
        }

        let records = recorded(&emulator, operation, case).await;
        // "The most recent event is listed first", so the call just made is the first row.
        let record = records
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected a record of {operation}, got none"));
        let details = transport(record, case);

        let version = details
            .get(VERSION_MEMBER)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a {VERSION_MEMBER}, got {details}"));
        let minor: u32 = version
            .strip_prefix(VERSION_PREFIX)
            .and_then(|minor| minor.parse().ok())
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a {VERSION_PREFIX}<minor> version, got \
                     {version:?} in {details}"
                )
            });
        assert!(
            minor >= OLDEST_NEGOTIATED_MINOR,
            "case {case:?}: expected TLS 1.{OLDEST_NEGOTIATED_MINOR} or better, got \
             {version:?} in {details}"
        );

        let suite = details
            .get(SUITE_MEMBER)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: expected a {SUITE_MEMBER}, got {details}"));
        assert!(
            !suite.trim().is_empty() && !suite.contains(char::is_whitespace),
            "case {case:?}: expected the name of a negotiated suite, got {suite:?} in \
             {details}"
        );

        let actual_host = details.get(HOST_MEMBER).and_then(Value::as_str);
        assert_eq!(
            actual_host, *reported_host,
            "case {case:?}: expected {HOST_MEMBER} {reported_host:?}, got {actual_host:?} in \
             {details}"
        );

        let handshake = (version.to_string(), suite.to_string());
        match &endpoint_handshake {
            None => endpoint_handshake = Some(handshake),
            Some(first) => assert_eq!(
                &handshake, first,
                "case {case:?}: one endpoint negotiates one version and one suite, got \
                 {handshake:?} after {first:?}"
            ),
        }
    }

    // Every record event history holds carries the object, whatever call it is of: a consumer
    // that keys on a call's transport posture finds it on all of them.
    let case = "every recorded lookup";
    for record in recorded(&emulator, "LookupEvents", case).await {
        let details = transport(&record, case);
        for member in [VERSION_MEMBER, SUITE_MEMBER, HOST_MEMBER] {
            assert!(
                details.get(member).and_then(Value::as_str).is_some(),
                "case {case:?}: expected {member} on every record, got {details}"
            );
        }
    }
}
