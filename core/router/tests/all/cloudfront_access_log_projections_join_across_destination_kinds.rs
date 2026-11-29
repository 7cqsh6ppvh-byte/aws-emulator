// SPDX-License-Identifier: CC0-1.0

//! STANDARD LOGGING v2 end to end across destination KINDS: every viewer request a CloudFront
//! distribution's edge serves leaves one access-log record in an Amazon S3 delivery destination
//! and one in a Firehose delivery destination, each carrying its OWN delivery's record fields,
//! and the records of one request join on the edge request id whatever each projection names.
//!
//! RULE: a vended-log pipeline is a fan-out of the SENDING resource — `PutDeliverySource`
//! represents "the resource that is actually sending the logs", `CreateDelivery` pairs "exactly
//! one delivery source and one delivery destination", and a destination "can represent a log
//! group in CloudWatch Logs, an Amazon S3 bucket, a delivery stream in Firehose, or X-Ray" — so
//! each request the sender serves becomes ONE record in EVERY live delivery of its source,
//! whichever kind of destination each names. What a record SAYS is that delivery's own to state:
//! `Delivery$recordFields` is "the list of record fields to be delivered to the destination, in
//! order", so a record carries exactly the fields its delivery names, in that order and no
//! others, with every value read off the request and the answer it was given. Projections of one
//! source may therefore differ from each other while still describing one request, and what joins
//! them is the identifier the answer carried to the client: a CloudFront edge answer carries its
//! own `X-Amz-Cf-Id`, and `x-edge-request-id` is "an encrypted string that uniquely identifies a
//! request" — the same request — so two destinations' records of one request agree on every field
//! both projections name.
//!
//! Only a cross-service suite can pin this: the sending side is CloudFront's edge over a private
//! Amazon S3 origin, the pipeline is CloudWatch Logs' own, and the Firehose leg lands in Amazon S3
//! only once the stream behind it flushes, under the role IAM holds for it. The sibling suites
//! [`super::cloudfront_logging_v2_reaches_a_buffered_firehose_destination`] and
//! [`super::cloudfront_access_log_join_survives_a_minutes_long_firehose_window`] drive both kinds
//! of destination under ONE shared field list, and
//! [`super::cloudfront_access_log_deliveries_carry_each_edge_request`] varies the field list
//! between two LOG GROUP deliveries; none states that a bucket destination and a stream
//! destination of one source may carry unlike projections of the same request and still join.
//!
//! The rows span what the rule generalises over: per delivery, the KIND of destination it writes
//! to (an Amazon S3 bucket, a Firehose delivery stream) crossed with the record layout (which
//! fields it names, how many, and in what order — the four of a joining consumer, the join field
//! alone, a longer list in another order including the two calendar fields of the serving instant,
//! and a two-field list that names the join field last); and, per request, the ANSWER it got (an
//! object the origin serves, the same read again, which the managed caching policy answers from
//! the edge cache, an object under a nested prefix, and a key the bucket does not hold, which the
//! origin's grant does not let the edge list — two statuses, two result classifications and three
//! path forms).
//!
//! The field names each row selects are held to the catalogue the pipeline itself publishes for
//! this log type and destination kind (`ConfigurationTemplate$allowedFields`, "the allowed fields
//! that a caller can use in the `recordFields` parameter of a `CreateDelivery`"), read through
//! `DescribeConfigurationTemplates` rather than restated here.
//!
//! No case sleeps a wait out or reads the wall clock: every destination is polled until it holds
//! the records its pipeline owes, under one deadline generous beside every span the clock owes
//! this pipeline, so a loaded host never fails a delivery the clock would have made.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The deployment poll is the one the sibling edge suites already share, so no two suites of this
// target wait for a distribution differently.
use super::cloudfront_apigateway_origin_edge::wait_until_deployed;
// The pipeline harness — the five services on one engine, the Firehose and IAM calls, the record
// reader and the destination descriptions — is the sibling suite's, reused rather than repeated.
use super::cloudfront_logging_v2_reaches_a_buffered_firehose_destination::{
    emulator, firehose, iam, records, Leg, ACTIVE, CACHING_OPTIMIZED, FH, LOG_TYPE, OUTPUT_FORMAT,
    S3,
};
use super::cloudfront_oac_s3_origin_edge::{
    create_bucket, create_distribution, create_origin_access_control, policy, put_bucket_policy,
    put_object, view, CLOUDFRONT_PRINCIPAL, REGION,
};
use super::logs_delivery_source_cloudfront_resource::logs;

/// The service a delivery source over a CloudFront distribution represents, which is the
/// `DescribeConfigurationTemplates` filter that selects this log type's own templates.
const CLOUDFRONT_SERVICE: &str = "cloudfront";

/// The origin bucket, the two keys it holds and the bytes it holds under each.
const ORIGIN_BUCKET: &str = "logv2-projection-origin";
const KEY: &str = "report.txt";
const NESTED_KEY: &str = "reports/2026/deep.txt";
const PAYLOAD: &str = "the object the edge serves and logs";
const NESTED_PAYLOAD: &str = "the nested object the edge serves and logs";

/// The role every destination stream's own Amazon S3 delivery is made under.
const ROLE: &str = "logv2-projection-firehose";

/// How long a stream is polled for `ACTIVE`, and a destination for the records its pipeline owes,
/// before a case fails — and how often each is looked at again.
///
/// Far past every span the clock owes this pipeline, so a loaded host never fails a transition or
/// a delivery the clock would have made; neither bounds anything a case measures.
const DEADLINE: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(50);

/// One delivery of the pipeline: the kind of destination it writes to, and the record layout it
/// writes under.
struct Row {
    case: &'static str,
    /// The `DeliveryDestinationType` the destination resource reads back as.
    kind: &'static str,
    /// `Delivery$recordFields` — "the list of record fields to be delivered to the destination,
    /// in order". Every name is held to the catalogue the pipeline publishes for this log type.
    fields: &'static [&'static str],
}

/// The rows: one delivery per destination kind and record layout.
fn rows() -> [Row; 4] {
    [
        Row {
            case: "a bucket destination carrying the fields a joining consumer reads",
            kind: S3,
            fields: &[
                "x-edge-request-id",
                "cs-uri-stem",
                "sc-status",
                "x-edge-result-type",
            ],
        },
        Row {
            case: "a bucket destination carrying the join field alone",
            kind: S3,
            fields: &["x-edge-request-id"],
        },
        Row {
            case: "a stream destination carrying more fields, in another order",
            kind: FH,
            fields: &[
                "date",
                "time",
                "sc-status",
                "x-host-header",
                "x-edge-request-id",
                "cs-method",
                "cs-uri-stem",
                "x-edge-result-type",
            ],
        },
        Row {
            case: "a stream destination carrying two fields, the join field last",
            kind: FH,
            fields: &["cs-uri-stem", "x-edge-request-id"],
        },
    ]
}

/// One viewer request of the table: the answer it must get, which is what its record states.
struct Request {
    case: &'static str,
    /// The path the viewer asks for, which is what `cs-uri-stem` states.
    path: &'static str,
    /// `sc-status` — the status the viewer was answered with.
    status: u16,
    /// `x-edge-result-type` — the first word of the answer's `X-Cache`.
    result_type: &'static str,
}

/// The requests every destination must then hold one record of each.
fn requests() -> [Request; 4] {
    [
        Request {
            case: "the read the origin answers",
            path: "/report.txt",
            status: 200,
            result_type: "Miss",
        },
        Request {
            case: "the same read again, which the edge cache answers",
            path: "/report.txt",
            status: 200,
            result_type: "Hit",
        },
        Request {
            case: "an object under a nested prefix",
            path: "/reports/2026/deep.txt",
            status: 200,
            result_type: "Miss",
        },
        Request {
            case: "a key the bucket does not hold, which the grant does not let the edge list",
            path: "/absent.txt",
            status: 403,
            result_type: "Error",
        },
    ]
}

/// The copies of ONE request the destinations hold: each leg's case beside its record, read as a
/// plain map of the fields that leg's delivery projected.
type Copies = Vec<(&'static str, BTreeMap<String, String>)>;

/// One wired leg: where the delivery's records land, and the projection it writes them under.
struct Wired {
    leg: Leg,
    fields: &'static [&'static str],
}

#[tokio::test]
async fn each_destination_kind_carries_its_own_projection_of_every_served_request() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let setup = emulator(&engine, false);
    let viewers = emulator(&engine, true);
    let case = "the pipeline of unlike projections";
    let account = engine::emulator_account_id();
    let table = rows();

    // The origin and the two objects it holds.
    create_bucket(&setup, case, ORIGIN_BUCKET).await;
    put_object(&setup, case, ORIGIN_BUCKET, KEY, PAYLOAD, &[]).await;
    put_object(
        &setup,
        case,
        ORIGIN_BUCKET,
        NESTED_KEY,
        NESTED_PAYLOAD,
        &[],
    )
    .await;

    // The role every destination stream's own delivery is made under.
    iam(
        &setup,
        case,
        "CreateRole",
        &[
            ("RoleName", ROLE),
            (
                "AssumeRolePolicyDocument",
                &json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": {"Service": "firehose.amazonaws.com"},
                        "Action": "sts:AssumeRole",
                    }],
                })
                .to_string(),
            ),
        ],
    )
    .await;
    iam(
        &setup,
        case,
        "PutRolePolicy",
        &[
            ("RoleName", ROLE),
            ("PolicyName", "deliver"),
            (
                "PolicyDocument",
                &json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Action": "s3:PutObject",
                        "Resource": "*",
                    }],
                })
                .to_string(),
            ),
        ],
    )
    .await;

    // The distribution whose edge sends the records, over the private origin. The grant is
    // `s3:GetObject` alone, so a key the bucket does not hold is refused rather than disclosed.
    let control =
        create_origin_access_control(&setup, case, &format!("{ORIGIN_BUCKET}-control"), "always")
            .await;
    let (id, domain, arn) = create_distribution(
        &setup,
        case,
        ORIGIN_BUCKET,
        ORIGIN_BUCKET,
        &control,
        CACHING_OPTIMIZED,
    )
    .await;
    put_bucket_policy(
        &setup,
        case,
        ORIGIN_BUCKET,
        &policy(
            CLOUDFRONT_PRINCIPAL,
            "s3:GetObject",
            &format!("arn:aws:s3:::{ORIGIN_BUCKET}/*"),
            Some(&format!(
                "{{\"StringEquals\":{{\"AWS:SourceArn\":\"{arn}\"}}}}"
            )),
        ),
    )
    .await;

    // The ONE delivery source every delivery below is paired with, which reports the distribution
    // it represents and the log type CloudFront sends.
    let source = format!("{ORIGIN_BUCKET}-source");
    let (status, answered) = logs(
        &setup,
        "PutDeliverySource",
        &json!({"name": &source, "resourceArn": &arn, "logType": LOG_TYPE}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutDeliverySource must be accepted, got {status} {answered}"
    );
    assert_eq!(
        (
            answered["deliverySource"]["service"].as_str(),
            answered["deliverySource"]["logType"].as_str(),
            answered["deliverySource"]["resourceArns"].as_array(),
        ),
        (
            Some(CLOUDFRONT_SERVICE),
            Some(LOG_TYPE),
            Some(&vec![Value::String(arn.clone())]),
        ),
        "case {case:?}: expected a {CLOUDFRONT_SERVICE} {LOG_TYPE} source over {arn:?}, got \
         {answered}"
    );

    // Every field a row names is one the pipeline itself publishes for this log type and this
    // kind of destination, so no row invents a field name.
    assert_allowed(&setup, &table).await;

    // One delivery per row: the destination resource, the destination, and the pairing.
    let mut wired: Vec<Wired> = Vec::new();
    for (ordinal, row) in table.iter().enumerate() {
        let leg = destination_resource(&setup, row, ordinal, account).await;
        let resource = match row.kind {
            S3 => format!("arn:aws:s3:::{}", leg.bucket),
            _ => format!(
                "arn:aws:firehose:{REGION}:{account}:deliverystream/{}",
                stream_name(ordinal)
            ),
        };
        let (status, answered) = logs(
            &setup,
            "PutDeliveryDestination",
            &json!({
                "name": format!("logv2-projection-destination-{ordinal}"),
                "outputFormat": OUTPUT_FORMAT,
                "deliveryDestinationConfiguration": {"destinationResourceArn": resource},
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: PutDeliveryDestination must be accepted, got {status} {answered}",
            row.case
        );
        assert_eq!(
            answered["deliveryDestination"]["deliveryDestinationType"].as_str(),
            Some(row.kind),
            "case {:?}: expected a {} destination, got {answered}",
            row.case,
            row.kind
        );
        let destination_arn = answered["deliveryDestination"]["arn"].clone();
        let (status, answered) = logs(
            &setup,
            "CreateDelivery",
            &json!({
                "deliverySourceName": &source,
                "deliveryDestinationArn": destination_arn,
                "recordFields": row.fields,
            }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateDelivery must be accepted, got {status} {answered}",
            row.case
        );
        assert_eq!(
            answered["delivery"]["recordFields"],
            json!(row.fields),
            "case {:?}: expected the delivery to carry the record fields it was created with, in \
             order, got {answered}",
            row.case
        );
        assert_eq!(
            answered["delivery"]["deliveryDestinationType"].as_str(),
            Some(row.kind),
            "case {:?}: expected the delivery to report a {} destination, got {answered}",
            row.case,
            row.kind
        );
        wired.push(Wired {
            leg,
            fields: row.fields,
        });
    }

    // Every stream takes puts, and the distribution is deployed: the state the edge serves a
    // viewer request in, and the one its records can travel from.
    wait_until_deployed(&setup, case, &id).await;
    for (ordinal, row) in table.iter().enumerate() {
        if row.kind == FH {
            await_active(&setup, &stream_name(ordinal)).await;
        }
    }

    // The traffic: the object, the same read again, the nested object, and a key the bucket does
    // not hold.
    let served = requests();
    let mut request_ids: Vec<String> = Vec::new();
    for request in &served {
        let viewed = view(&viewers, &domain, request.path).await;
        assert_eq!(
            viewed.status,
            request.status,
            "case {:?}: expected the edge to answer {}, got {} with {:?}",
            request.case,
            request.status,
            viewed.status,
            viewed.text()
        );
        let cache = viewed.header("x-cache");
        assert!(
            cache.starts_with(request.result_type),
            "case {:?}: expected an X-Cache naming {:?}, got {cache:?}",
            request.case,
            request.result_type
        );
        let request_id = viewed.header("x-amz-cf-id");
        assert!(
            !request_id.is_empty(),
            "case {:?}: the edge answered no X-Amz-Cf-Id (status {})",
            request.case,
            viewed.status
        );
        request_ids.push(request_id);
    }
    let distinct: BTreeSet<&String> = request_ids.iter().collect();
    assert_eq!(
        distinct.len(),
        served.len(),
        "case {case:?}: expected one identifier per served request, got {request_ids:?}"
    );

    // Every destination holds one record per served request, carrying exactly its own delivery's
    // fields with every value read off that request.
    let mut joined: BTreeMap<&str, Copies> = BTreeMap::new();
    for leg in &wired {
        let held = records_until(&setup, &leg.leg, served.len()).await;
        assert_eq!(
            held.len(),
            served.len(),
            "case {:?}: expected one record per served request ({}), got {held:?}",
            leg.leg.case,
            served.len()
        );
        for (request, request_id) in served.iter().zip(request_ids.iter()) {
            let record = held
                .iter()
                .find(|record| record["x-edge-request-id"].as_str() == Some(request_id.as_str()))
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?} ({}): expected a record of the request the edge identified, \
                         got {held:?}",
                        leg.leg.case, request.case
                    )
                });
            let carried: BTreeSet<&str> = record
                .as_object()
                .map(|fields| fields.keys().map(String::as_str).collect())
                .unwrap_or_default();
            let wanted: BTreeSet<&str> = leg.fields.iter().copied().collect();
            assert_eq!(
                carried, wanted,
                "case {:?} ({}): expected exactly this delivery's record fields, got {record}",
                leg.leg.case, request.case
            );
            for field in leg.fields {
                let held = record[*field].as_str().unwrap_or_default().to_string();
                if let Some(expected) = expected(field, request, &domain) {
                    assert_eq!(
                        held, expected,
                        "case {:?} ({}): expected {field} {expected:?}, got {record}",
                        leg.leg.case, request.case
                    );
                }
                assert!(
                    calendar_shaped(field, &held),
                    "case {:?} ({}): expected {field} to state a calendar half of the serving \
                     instant, got {held:?}",
                    leg.leg.case,
                    request.case
                );
            }
            joined
                .entry(request.case)
                .or_default()
                .push((leg.leg.case, flattened(record)));
        }
    }

    // And the copies two destinations hold of one request agree on every field BOTH projections
    // name, which is what a consumer joining them on the edge request id reads.
    for request in &served {
        let copies = joined.remove(request.case).unwrap_or_default();
        assert_eq!(
            copies.len(),
            wired.len(),
            "case {:?}: expected the record of this request in every destination ({}), got \
             {copies:?}",
            request.case,
            wired.len()
        );
        for (first_case, first) in &copies {
            for (other_case, other) in &copies {
                for (field, value) in first {
                    if let Some(theirs) = other.get(field) {
                        assert_eq!(
                            value, theirs,
                            "case {:?}: {first_case:?} and {other_case:?} must agree on {field}, \
                             got {value:?} beside {theirs:?}",
                            request.case
                        );
                    }
                }
            }
        }
    }
}

/// The name of the destination stream of the row at `ordinal`.
fn stream_name(ordinal: usize) -> String {
    format!("logv2-projection-stream-{ordinal}")
}

/// Create the resource `row`'s destination names, and answer where its records are then read: a
/// bucket of its own for a bucket destination, and for a stream destination the bucket that
/// stream delivers its own records into.
async fn destination_resource(
    router: &MultiServiceRouter,
    row: &Row,
    ordinal: usize,
    account: &str,
) -> Leg {
    if row.kind == S3 {
        let bucket = format!("logv2-projection-vended-{ordinal}");
        create_bucket(router, row.case, &bucket).await;
        return Leg {
            case: row.case,
            bucket,
            // The published object layout a vended-log delivery writes a bucket's files under.
            prefix: format!("AWSLogs/{account}/cloudfront/"),
            gzipped: true,
        };
    }
    let stream = stream_name(ordinal);
    let bucket = format!("logv2-projection-from-stream-{ordinal}");
    let prefix = format!("from-the-stream-{ordinal}/");
    create_bucket(router, row.case, &bucket).await;
    firehose(
        router,
        row.case,
        "CreateDeliveryStream",
        &json!({
            "DeliveryStreamName": &stream,
            "DeliveryStreamType": "DirectPut",
            "ExtendedS3DestinationConfiguration": {
                "RoleARN": format!("arn:aws:iam::{account}:role/{ROLE}"),
                "BucketARN": format!("arn:aws:s3:::{bucket}"),
                "Prefix": &prefix,
                "CompressionFormat": "UNCOMPRESSED",
                // The shortest window the member admits, so the stream holds nothing back.
                "BufferingHints": {"SizeInMBs": 1, "IntervalInSeconds": 0},
            },
        }),
    )
    .await;
    Leg {
        case: row.case,
        bucket,
        prefix,
        gzipped: false,
    }
}

/// Assert that every field the rows select is one this log type publishes for that kind of
/// destination — `ConfigurationTemplate$allowedFields`, "the allowed fields that a caller can use
/// in the `recordFields` parameter of a `CreateDelivery`" — read through the pipeline's own
/// `DescribeConfigurationTemplates` rather than restated in this file.
async fn assert_allowed(router: &MultiServiceRouter, table: &[Row]) {
    let (status, described) = logs(
        router,
        "DescribeConfigurationTemplates",
        &json!({"service": CLOUDFRONT_SERVICE, "logTypes": [LOG_TYPE]}),
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeConfigurationTemplates must be accepted, got {status} {described}"
    );
    for row in table {
        let allowed: BTreeSet<String> = described["configurationTemplates"]
            .as_array()
            .map(|templates| {
                templates
                    .iter()
                    .filter(|template| {
                        template["deliveryDestinationType"].as_str() == Some(row.kind)
                    })
                    .filter_map(|template| template["allowedFields"].as_array())
                    .flatten()
                    .filter_map(|field| field["name"].as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            !allowed.is_empty(),
            "case {:?}: expected {LOG_TYPE} to publish the fields a {} destination may carry, got \
             {described}",
            row.case,
            row.kind
        );
        for field in row.fields {
            assert!(
                allowed.contains(*field),
                "case {:?}: {field:?} must be among the fields {LOG_TYPE} publishes for a {} \
                 destination, got {allowed:?}",
                row.case,
                row.kind
            );
        }
    }
}

/// What this served request states for `field`, for the fields a VIEWER request pins — the ones
/// whose value is the request it made, the answer it was given or the address it dialled.
///
/// `None` for a field whose value is this run's own (the identifier the edge minted for the
/// request, the instant it finished answering, the viewer's address): nothing in a request states
/// those, so the cross-destination comparison is what pins them.
fn expected(field: &str, request: &Request, domain: &str) -> Option<String> {
    match field {
        // "The HTTP method of the viewer request."
        "cs-method" => Some("GET".to_string()),
        // "The portion of the URI that identifies the path and object."
        "cs-uri-stem" => Some(request.path.to_string()),
        // "The HTTP status code of the response."
        "sc-status" => Some(request.status.to_string()),
        // "How CloudFront classified the response."
        "x-edge-result-type" => Some(request.result_type.to_string()),
        // "The value of the Host header in the viewer request" — the name the viewer dialled.
        "x-host-header" => Some(domain.to_string()),
        _ => None,
    }
}

/// Whether `value` is shaped as the field `field` states its value: the calendar halves of the
/// serving instant are a UTC date (`2019-06-26`) and a UTC time of day (`01:42:39`), and every
/// other field is unconstrained here.
///
/// The INSTANT is this run's own, so only the form is pinned — never the value.
fn calendar_shaped(field: &str, value: &str) -> bool {
    let shaped = |parts: [usize; 3], separator: char| {
        let mut halves = value.split(separator);
        parts.iter().all(|width| {
            halves.next().is_some_and(|half| {
                half.len() == *width && half.chars().all(|digit| digit.is_ascii_digit())
            })
        }) && halves.next().is_none()
    };
    match field {
        "date" => shaped([4, 2, 2], '-'),
        "time" => shaped([2, 2, 2], ':'),
        _ => true,
    }
}

/// One record as a plain map of its members, so the copies two destinations hold of one request
/// are compared as records rather than as the text each destination stores them in.
fn flattened(record: &Value) -> BTreeMap<String, String> {
    record
        .as_object()
        .map(|members| {
            members
                .iter()
                .map(|(field, value)| {
                    let held = value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_string);
                    (field.clone(), held)
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Look at `leg`'s destination until it holds `wanted` records or [`DEADLINE`] passes, then answer
/// whatever it holds. Waits on the CONDITION, never on a span.
async fn records_until(router: &MultiServiceRouter, leg: &Leg, wanted: usize) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = records(router, leg).await;
        if held.len() >= wanted || Instant::now() >= deadline {
            return held;
        }
        ::tokio::time::sleep(POLL).await;
    }
}

/// Poll `stream` until Firehose reports it `ACTIVE`, which is the state a put is taken in.
///
/// The wait is on the CONDITION, never on a span of the clock.
async fn await_active(router: &MultiServiceRouter, stream: &str) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = firehose(
            router,
            stream,
            "DescribeDeliveryStream",
            &json!({"DeliveryStreamName": stream}),
        )
        .await;
        let status = described["DeliveryStreamDescription"]["DeliveryStreamStatus"].clone();
        if status == json!(ACTIVE) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {stream:?}: the destination stream must reach {ACTIVE}, last saw {status}"
        );
        ::tokio::time::sleep(POLL).await;
    }
}
