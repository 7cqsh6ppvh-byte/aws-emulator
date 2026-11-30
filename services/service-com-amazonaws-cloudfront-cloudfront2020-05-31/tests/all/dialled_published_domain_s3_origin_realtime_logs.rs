// SPDX-License-Identifier: CC0-1.0

//! What a viewer handed a distribution's `DomainName` gets when it DIALS that value on a socket
//! of its own: the object out of the distribution's PRIVATE Amazon S3 origin, and one real-time
//! log record per served request on every data stream the behaviour's configuration names whose
//! delivery role may write it.
//!
//! RULE: a value this service publishes as the address a VIEWER addresses is an address this
//! emulator itself answers on, so a client that composes `https://<it>/<object>` from the
//! published value — the only address CloudFront gives a viewer — reaches that distribution's
//! edge, and everything the served request owes follows from it: the origin fetch the behaviour
//! targets, the answer the origin produced, and the record each endpoint of the matched
//! behaviour's real-time log configuration is owed.
//! `Distribution$DomainName` is "the domain name that CloudFront assigns when you create a
//! distribution" ("for example: d111111abcdef8.cloudfront.net"), `RealtimeLogConfigArn` is "the
//! real time log configuration that is attached to this cache behavior", and
//! `KinesisStreamConfig$RoleARN` is "the ARN of an IAM role that CloudFront can use to send
//! real-time log data to your Kinesis data stream" — so a published address nothing answers on
//! makes the whole chain unobservable: no viewer request is served, and every stream of every
//! role stays empty, permitted or not.
//!
//! The rows span what the rule generalises over:
//!
//! * the viewer requests DIALLED at that one published address: a bare key, a key under a nested
//!   prefix, and a key the origin bucket does not hold — so the answers differ in status and in
//!   how a record classifies them, and each permitted stream holds one record PER request in the
//!   order the requests were served;
//! * what the delivery role of each endpoint of that ONE configuration says about its own stream:
//!   the put allowed, allowed through a wildcard over the service's actions, left out of the
//!   policy, and explicitly denied beside a wildcard allow — so only the endpoints whose role may
//!   write receive anything, and the one dialled address is what makes that difference visible at
//!   all.
//!
//! Every asserted value comes from the dialled answer itself (its status and the identifier the
//! edge stamped on it), from the address the viewer dialled, or from what the row staged; the
//! distribution's id and published address are CloudFront's to mint, and what is asserted about
//! the address is its FORM (an address this emulator answers on) and what it serves.
//!
//! The pipeline harness — the four services on one engine, the staged private origin, the origin
//! access control and the distribution over it — is
//! [`crate::edge_realtime_logs_over_an_s3_origin`]'s, the stream, role, configuration and record
//! vocabulary is [`crate::edge_realtime_logs`]'s and the viewer's own client is
//! [`crate::published_edge_address`]'s, all reused rather than copied. What is new here is the
//! whole chain reached THROUGH the published address: the sibling S3-origin suite dispatches its
//! viewer requests in process (which says nothing about whether the published value is an address
//! at all), and [`crate::dialled_edge_address_realtime_logs`] dials the address over an origin
//! this service serves itself rather than an object store's private object.

use crate::distribution_lifecycle::{
    awaited_deployment, edge_listener_authority, is_published_edge_address,
};
use crate::edge_realtime_logs::{
    assert_record, awaited_active, data_stream, delivery_role, policy, realtime_log_config,
    stream_records, window, EndPoint, Probe, DEFAULT_BEHAVIOR_PATTERN,
};
use crate::edge_realtime_logs_over_an_s3_origin::{distribution, origin_access_control, Emulator};
use crate::published_edge_address::dial_as;

/// The fields the one configuration under test sends, each a value THIS request or THIS answer
/// carries: when it was served, where the viewer came from, what it asked for, at which host,
/// what it was answered, how the edge classified that answer, and the identifier the edge stamped
/// on it. Every name is one of the published catalogue's
/// (`service_com_amazonaws_cloudfront_cloudfront2020_05_31::state::REALTIME_LOG_FIELDS`).
const FIELDS: [&str; 8] = [
    "timestamp",
    "c-ip",
    "cs-method",
    "cs-uri-stem",
    "cs-host",
    "sc-status",
    "x-edge-response-result-type",
    "x-edge-request-id",
];

/// How a record classifies an answer the ORIGIN produced for the request, and how it classifies
/// one of an error class ("Error — usually means the HTTP status code is 4xx or 5xx").
const MISS: &str = "Miss";
const ERROR: &str = "Error";

/// The one origin bucket of this suite, holding every object a row's viewer asks for: what
/// decides a stream's outcome is its own delivery role, and what decides an answer is the key
/// asked for, so neither is confounded by a second origin.
const BUCKET: &str = "dialled-rtl-s3-origin";

/// The suffix the configuration, the distribution and its caller reference are named from.
const SUBJECT: &str = "dialled-rtl-s3";

/// One row of the delivery-role table: what it is about, the name its stream and role carry, what
/// that role's policy states about its own stream, and how many records that stream is owed for
/// each request the published address served.
struct RoleRow {
    case: &'static str,
    name: &'static str,
    statements: &'static [(&'static str, &'static str)],
    per_request: usize,
}

/// One object row: what it is about, the key the viewer asks the published address for, and the
/// bytes the origin holds there — `None` for a key the bucket does not hold, which the origin
/// answers with its own not-found.
struct ObjectRow {
    case: &'static str,
    key: &'static str,
    body: Option<&'static str>,
    status: u16,
    result_type: &'static str,
}

/// What one dialled answer carried: the status of its status line, the `X-Amz-Cf-Id` the edge
/// stamped on it, and the entity that followed the headers.
struct Served {
    status: u16,
    request_id: String,
    body: String,
}

impl Served {
    /// Read one HTTP/1.1 answer as it arrived on the viewer's own socket.
    fn read(case: &str, raw: &str) -> Self {
        let (head, body) = raw
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("case {case:?}: the answer carries no end of headers: {raw:?}"));
        let mut lines = head.split("\r\n");
        let status_line = lines.next().unwrap_or_default();
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or_else(|| {
                panic!("case {case:?}: the answer carries no status code: {status_line:?}")
            });
        let request_id = lines
            .filter_map(|line| line.split_once(':'))
            .find_map(|(name, value)| {
                name.trim()
                    .eq_ignore_ascii_case("x-amz-cf-id")
                    .then(|| value.trim().to_string())
            })
            .unwrap_or_default();
        Self {
            status,
            request_id,
            body: body.to_string(),
        }
    }
}

/// A viewer that DIALS the published `DomainName` is served its distribution's private S3 origin,
/// and each request it serves puts one record on every endpoint whose role may write one — and
/// none on the endpoints whose role may not.
#[tokio::test]
async fn a_viewer_dialling_the_published_domain_is_served_the_origin_and_logs_each_request() {
    let emulator = Emulator::new();

    let objects: [ObjectRow; 3] = [
        ObjectRow {
            case: "a bare key the origin holds",
            key: "probe.txt",
            body: Some("the private object the dialled address served"),
            status: 200,
            result_type: MISS,
        },
        ObjectRow {
            case: "a key under a nested prefix",
            key: "assets/2026/held.css",
            body: Some("body { content: 'held'; }"),
            status: 200,
            result_type: MISS,
        },
        ObjectRow {
            case: "a key the origin does not hold",
            key: "never-written.txt",
            body: None,
            status: 404,
            result_type: ERROR,
        },
    ];

    let roles: [RoleRow; 4] = [
        RoleRow {
            case: "a role allowed to put a record on its stream",
            name: "dialled-rtl-s3-allowed",
            statements: &[("Allow", "kinesis:PutRecord")],
            per_request: 1,
        },
        RoleRow {
            case: "a role allowed every Kinesis action on its stream",
            name: "dialled-rtl-s3-wildcard",
            statements: &[("Allow", "kinesis:*")],
            per_request: 1,
        },
        RoleRow {
            case: "a role whose policy omits the put",
            name: "dialled-rtl-s3-omitted",
            statements: &[("Allow", "kinesis:DescribeStreamSummary")],
            per_request: 0,
        },
        RoleRow {
            case: "a role explicitly denied the put",
            name: "dialled-rtl-s3-denied",
            statements: &[("Allow", "kinesis:*"), ("Deny", "kinesis:PutRecord")],
            per_request: 0,
        },
    ];

    // The private origin: the bucket, every object a row asks for, and the grant the edge's
    // signed origin request is served under — through Amazon S3's own API.
    let mut staged = objects.iter().filter_map(|object| {
        object.body.map(|body| (object.case, object.key, body))
    });
    let (first_case, first_key, first_body) = staged
        .next()
        .expect("the table stages at least one object");
    emulator
        .staged_origin(first_case, BUCKET, first_key, first_body)
        .await;
    for (case, key, body) in staged {
        emulator.staged_object(case, BUCKET, key, body).await;
    }
    let control = origin_access_control(&emulator.setup, SUBJECT, SUBJECT).await;

    // Every stream and its own delivery role, created before any of them is waited for: the
    // clock owes each stream its creation from the moment it was asked for.
    let mut end_points: Vec<EndPoint> = Vec::new();
    let mut streams: Vec<(&RoleRow, String)> = Vec::new();
    for row in &roles {
        let stream_arn = data_stream(&emulator.setup, row.name).await;
        let role_arn =
            delivery_role(&emulator.setup, row.name, &policy(row.statements, &stream_arn)).await;
        end_points.push(EndPoint {
            role_arn,
            stream_arn: stream_arn.clone(),
        });
        streams.push((row, stream_arn));
    }

    // ONE configuration naming every endpoint, attached to the default behaviour of ONE
    // distribution over the staged origin.
    let (config_arn, reported) =
        realtime_log_config(&emulator.setup, SUBJECT, 100, &FIELDS, &end_points).await;
    let (id, domain) = distribution(
        &emulator.setup,
        SUBJECT,
        SUBJECT,
        BUCKET,
        &control,
        Some(&config_arn),
    )
    .await;
    for row in &roles {
        awaited_active(&emulator.setup, row.name).await;
    }
    awaited_deployment(&emulator.setup, SUBJECT, &id).await;

    // The published value is the address this emulator answers for that distribution, which is
    // where a viewer handed that value dials: the requests below are what such a viewer does.
    assert!(
        is_published_edge_address(&domain),
        "expected the published DomainName to be an address this emulator answers on \
         (host:port), got {domain:?}"
    );
    let address = edge_listener_authority(&emulator.engine, SUBJECT, &id);
    assert_eq!(
        address, domain,
        "expected the published DomainName to be the address this emulator opened for the \
         distribution ({address:?}), got {domain:?}"
    );

    let clock = window();
    let mut expected: Vec<(&str, Probe)> = Vec::new();
    for object in &objects {
        let path = format!("/{}", object.key);
        let served = Served::read(object.case, &dial_as(&address, "GET", &path, &domain).await);
        assert_eq!(
            served.status, object.status,
            "case {:?}: expected the published address to serve the origin's answer with HTTP \
             {}, got {} with {:?}",
            object.case, object.status, served.status, served.body
        );
        match object.body {
            Some(body) => assert_eq!(
                served.body, body,
                "case {:?}: expected the origin object's bytes, got {:?}",
                object.case, served.body
            ),
            None => assert!(
                !served.body.contains("probe") && !served.body.contains("held"),
                "case {:?}: expected none of the origin's other objects in the refusal, got {:?}",
                object.case,
                served.body
            ),
        }
        assert!(
            !served.request_id.is_empty(),
            "case {:?}: expected the edge to stamp an X-Amz-Cf-Id on the answer it served, got \
             {:?}",
            object.case,
            served.body
        );
        expected.push((
            object.case,
            Probe {
                method: "GET",
                path,
                query: "",
                // The host the viewer addressed IS the published value it dialled, which is what
                // a record reports for this request.
                domain: domain.clone(),
                status: object.status,
                result_type: object.result_type,
                request_id: served.request_id,
                pattern: DEFAULT_BEHAVIOR_PATTERN.to_string(),
                window: clock,
            },
        ));
    }

    for (row, stream_arn) in streams {
        let records = stream_records(&emulator.setup, &stream_arn).await;
        let owed = row.per_request * expected.len();
        assert_eq!(
            records.len(),
            owed,
            "case {:?}: expected {owed} record(s) on this stream for {} dialled request(s), got \
             {records:?}",
            row.case,
            expected.len()
        );
        // A stream holds one producer's records in the order they were written, so each record is
        // the one the request served at that position owes.
        for (record, (case, probe)) in records.iter().zip(&expected) {
            assert_record(&format!("{} / {case}", row.case), &reported, record, probe);
        }
    }
}
