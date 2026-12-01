// SPDX-License-Identifier: CC0-1.0

//! CloudFront STANDARD LOGGING v2, driven against the emulator a customer STARTS: the built
//! binary, on its own port, with request authentication on, every control call signed, and the
//! viewer requests sent by a client holding nothing but the `DomainName` the distribution
//! published.
//!
//! RULE: **`Distribution$DomainName` is "the distribution's CloudFront domain name" — the
//! address a viewer is handed and DIALS — so the value a create publishes has to be an address
//! this emulator answers on and routes to that distribution, and the traffic it serves there is
//! what a vended-log pipeline then carries: a CloudWatch Logs delivery source for the
//! distribution's ARN with the one log type CloudFront sends fans every served viewer request
//! out as ONE record per delivery, into each destination a delivery names, carrying exactly the
//! delivery's own record fields — so the record one request leaves in an Amazon S3 destination
//! and the one it leaves in a Firehose destination are the same record, joinable on the
//! identifier the edge handed the viewer. A destination stream holds what it accepted for the
//! window its `BufferingHints` state — the configured `IntervalInSeconds`, or the documented
//! default where it states none — so the leg that travels a stream asking for the shortest
//! window its member admits is written into that stream's own destination while the case runs,
//! and a stream whose window is minutes away is still holding its records once every other leg
//! of the pipeline has delivered.**
//!
//! Why this suite is on a STARTED emulator rather than on a router a test assembles. The rule is
//! about an address a client was HANDED: on the emulator a customer runs, the distribution's
//! published address is a per-resource listener of that process — a socket outside the process
//! that opened it, terminating its TLS in band, with credentials verified at the front door and
//! the viewer request carrying none — while the edge's own origin fetch and every leg of the
//! log pipeline (the delivered object, the put record, the stream's own delivery) are nested
//! in-process calls on the binary's own runtime, each signed with the credentials THAT process
//! vends. A distribution whose published address answers nothing THERE, or a pipeline whose
//! records never arrive THERE, is indistinguishable from one that serves nothing at all to the
//! client holding the name. The sibling suite
//! [`crate::cloudfront_logging_v2_reaches_a_buffered_firehose_destination`] drives the same
//! pipeline in process, and spans what the buffering of a destination stream generalises over;
//! the CloudFront crate's `edge_standard_logging_v2` suite spans the record projection itself.
//!
//! The rows span what the rule generalises over on this address: the ANSWER each viewer request
//! gets — the origin's object, the same read again (which the managed caching policy answers
//! from the edge cache), and a key the origin does not hold (which an origin access control
//! granting only `s3:GetObject` refuses rather than disclosing) — the two KINDS of destination
//! the one delivery source fans out to, and the window each destination stream asks to hold its
//! records for before writing them into its own destination (the shortest its member admits,
//! which the case reads, and none stated at all, which is the documented default of minutes and
//! is therefore still running when the case ends).
//!
//! The pipeline is wired in the Region a CloudFront delivery source lives in, while the origin
//! and the viewer traffic are in another Region, which is the position a client of a global
//! distribution is in.
//!
//! Every clock-owed move is POLLED for until it holds, never slept for, and each deadline is
//! generous: a row asserts that the move HAPPENS, not how fast this host runs.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::cloudfront_oac_s3_origin_edge::is_published_edge_address;
use crate::query_wire::{element, form_encode};
use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::invocation_logging as logging;

/// The Region the vended-log pipeline is wired in: a delivery source for a CloudFront
/// distribution is created there and nowhere else, and it is the Region [`Started`] signs every
/// call for by default.
const PIPELINE_REGION: &str = crate::cfn_deployed_pipeline_on_a_started_emulator::REGION;

/// The Region the origin bucket is created in and the distribution's viewer traffic is served
/// from — another Region, which is where a client of a global distribution puts its origin.
const RUN_REGION: &str = "us-west-2";

/// CloudFront's API version, which every control route is under.
const API_VERSION: &str = "2020-05-31";

/// The AWS-managed cache policy `Managed-CachingOptimized`, by the id Amazon publishes for it:
/// the second of two identical viewer requests is answered from the edge cache under it.
const CACHING_OPTIMIZED: &str = "658327ea-f89d-4fab-a63d-7e88639e58f6";

/// The one `logType` a CloudFront delivery source sends ("For CloudFront, the valid value is
/// ACCESS_LOGS", `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`).
const LOG_TYPE: &str = "ACCESS_LOGS";

/// `DeliveryDestination$outputFormat` every destination here is created under: the structured
/// one of `OutputFormat`'s own values (`smithy_query(query="shape",shape="OutputFormat")`), so
/// each record is a JSON object of its fields.
const OUTPUT_FORMAT: &str = "json";

/// The `DeliveryDestinationType` of a destination that is an Amazon S3 bucket, and of one that
/// is a Firehose delivery stream (`smithy_query(query="shape",shape="DeliveryDestinationType")`).
const S3: &str = "S3";
const FH: &str = "FH";

/// The record layout every delivery here carries: the fields a consumer joining an S3 record to
/// a Firehose record reads, in this order.
const FIELDS: [&str; 4] = [
    "x-edge-request-id",
    "cs-uri-stem",
    "sc-status",
    "x-edge-result-type",
];

/// The bucket the distribution's origin is, the bucket the S3 delivery destination names, and
/// the bucket the destination stream delivers its own records into.
const ORIGIN_BUCKET: &str = "started-logv2-origin";
const VENDED_BUCKET: &str = "started-logv2-vended";
const STREAM_BUCKET: &str = "started-logv2-stream";

/// The key the origin holds and the bytes it holds there, and a key it does not hold.
const KEY: &str = "report.txt";
const PAYLOAD: &str = "the object the edge serves and logs";
const ABSENT_KEY: &str = "nothing-here.txt";

/// The role every destination stream's own Amazon S3 delivery is made as.
const ROLE: &str = "started-logv2-firehose";

/// When a destination's own window makes the records it was handed readable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Due {
    /// While the case runs: a vended-log delivery's own bucket, and a stream asking for the
    /// shortest window its member admits.
    WhileTheCaseRuns,
    /// Not while it runs: the window the stream states is minutes away and its records are far
    /// below its size, so it is still holding them when the case ends.
    MinutesAway,
}

/// One Firehose delivery destination of the pipeline: the window its stream asks to hold its
/// records for before writing them into its own destination.
struct Stream {
    case: &'static str,
    /// `BufferingHints` as `(SizeInMBs, IntervalInSeconds)`; `None` leaves the member out
    /// altogether, which is the documented defaults ("The default value is 5", "The default
    /// value is 300").
    hints: Option<(i64, i64)>,
    due: Due,
}

/// The destination streams: the shortest window the member admits, and no window stated at all,
/// which is the documented default of 300 s — minutes away, so that stream is still buffering
/// while the case runs. The published range of `IntervalInSeconds` is 0..900
/// (`smithy_query(query="shape",shape="SizeInMBs,IntervalInSeconds")`); what the window rule
/// itself does with each value is the Firehose crate's `buffering_hints` suite.
fn streams() -> Vec<Stream> {
    vec![
        Stream {
            case: "a destination stream asking for the shortest window its member admits",
            hints: Some((1, 0)),
            due: Due::WhileTheCaseRuns,
        },
        Stream {
            case: "a destination stream stating no window at all, so the documented default \
                   stands",
            hints: None,
            due: Due::MinutesAway,
        },
    ]
}

/// The `X-Amz-Target` prefixes and the content type the two RPC wires here carry.
const FIREHOSE_TARGET: &str = "Firehose_20150804";
const LOGS_TARGET: &str = "Logs_20140328";
const JSON_1_1: &str = "application/x-amz-json-1.1";

/// The statuses a stream and a distribution reach, which each is polled for.
const ACTIVE: &str = "ACTIVE";
const DEPLOYED: &str = "Deployed";

/// How long any clock-owed move or delivery is polled for before a case fails, and how often it
/// is looked at again. Generous beside every span this emulator owes, so a loaded host never
/// fails a move the clock would have made; they bound nothing a case measures.
const SETTLE_DEADLINE: Duration = Duration::from_secs(90);
const LOOK_INTERVAL: Duration = Duration::from_millis(250);

/// One viewer request of the table: the answer it must get, which is what its record states.
struct Request {
    case: &'static str,
    /// The path the viewer asked for, which is the record's `cs-uri-stem`.
    path: String,
    /// `sc-status` — the status the viewer was answered with.
    status: u16,
    /// `x-edge-result-type` — the classification the answer's `X-Cache` opens with.
    result_type: &'static str,
}

/// The three requests every destination must then hold a record of: the read the origin answers,
/// the same read again, which the edge cache answers, and a key the origin does not hold, which
/// the origin access control's grant refuses rather than disclosing.
fn requests() -> Vec<Request> {
    vec![
        Request {
            case: "the read the origin answers",
            path: format!("/{KEY}"),
            status: 200,
            result_type: "Miss",
        },
        Request {
            case: "the same read again, which the edge cache answers",
            path: format!("/{KEY}"),
            status: 200,
            result_type: "Hit",
        },
        Request {
            case: "a key the origin does not hold, under a grant that admits only reads of an \
                   object",
            path: format!("/{ABSENT_KEY}"),
            status: 403,
            result_type: "Error",
        },
    ]
}

/// One wired leg of the pipeline: where its records land and how a consumer reads them.
struct Leg {
    case: &'static str,
    bucket: String,
    prefix: String,
    /// Whether the objects are the gzipped log files a vended-log delivery writes into a
    /// bucket, or the records a delivery stream put into its own destination uncompressed.
    gzipped: bool,
    due: Due,
}

#[test]
fn a_started_emulators_published_edge_address_feeds_every_vended_log_destination() {
    let started = Started::start();

    // The origin, in the Region the viewer traffic is served from.
    create_bucket(&started, RUN_REGION, ORIGIN_BUCKET);
    let (status, body) = s3_text(
        &started,
        RUN_REGION,
        "PUT",
        &format!("/{ORIGIN_BUCKET}/{KEY}"),
        &[("content-type", "text/plain")],
        PAYLOAD.as_bytes().to_vec(),
    );
    assert_eq!(
        status, 200,
        "setup: the origin object must be written, got {status} with {body}"
    );

    // The distribution over that private origin, and the grant its origin access control's
    // signed request is admitted by: `s3:GetObject` alone, so a key the bucket does not hold is
    // refused rather than disclosed.
    let control = create_origin_access_control(&started);
    let (id, domain, arn) = create_distribution(&started, &control);
    assert!(
        is_published_edge_address(&domain),
        "the published DomainName must be an address this emulator answers on, got {domain:?}; \
         the log:\n{}",
        started.log()
    );
    put_bucket_policy(
        &started,
        RUN_REGION,
        ORIGIN_BUCKET,
        &json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": "cloudfront.amazonaws.com"},
                "Action": "s3:GetObject",
                "Resource": format!("arn:aws:s3:::{ORIGIN_BUCKET}/*"),
                "Condition": {"StringEquals": {"AWS:SourceArn": &arn}},
            }],
        })
        .to_string(),
    );

    // The two destinations, in the Region the pipeline lives in: the bucket a vended-log
    // delivery writes its objects into, and the bucket the destination stream delivers its own
    // records into.
    create_bucket(&started, PIPELINE_REGION, VENDED_BUCKET);
    create_bucket(&started, PIPELINE_REGION, STREAM_BUCKET);
    put_bucket_policy(
        &started,
        PIPELINE_REGION,
        VENDED_BUCKET,
        &json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": "delivery.logs.amazonaws.com"},
                "Action": "s3:PutObject",
                "Resource": format!("arn:aws:s3:::{VENDED_BUCKET}/*"),
            }],
        })
        .to_string(),
    );

    // The role every destination stream's own delivery is made under, and the streams.
    let role_arn = create_role(&started);
    let mut streams_created: Vec<String> = Vec::new();
    let mut legs: Vec<Leg> = vec![Leg {
        case: "the destination bucket",
        bucket: VENDED_BUCKET.to_string(),
        // The root of the published object layout a vended-log delivery writes a bucket's
        // files under.
        prefix: "AWSLogs/".to_string(),
        gzipped: true,
        due: Due::WhileTheCaseRuns,
    }];
    let mut wiring: Vec<(&'static str, String, &'static str)> = vec![(
        "the destination bucket",
        format!("arn:aws:s3:::{VENDED_BUCKET}"),
        S3,
    )];
    for (ordinal, stream) in streams().into_iter().enumerate() {
        let name = format!("started-logv2-stream-{ordinal}");
        let prefix = format!("from-the-stream-{ordinal}/");
        let mut destination = json!({
            "RoleARN": &role_arn,
            "BucketARN": format!("arn:aws:s3:::{STREAM_BUCKET}"),
            "Prefix": &prefix,
            "CompressionFormat": "UNCOMPRESSED",
        });
        if let Some((size, interval)) = stream.hints {
            destination["BufferingHints"] = json!({
                "SizeInMBs": size,
                "IntervalInSeconds": interval,
            });
        }
        firehose(
            &started,
            "CreateDeliveryStream",
            &json!({
                "DeliveryStreamName": &name,
                "DeliveryStreamType": "DirectPut",
                "ExtendedS3DestinationConfiguration": destination,
            }),
        );
        wiring.push((
            stream.case,
            format!(
                "arn:aws:firehose:{PIPELINE_REGION}:{}:deliverystream/{name}",
                engine::emulator_account_id()
            ),
            FH,
        ));
        legs.push(Leg {
            case: stream.case,
            bucket: STREAM_BUCKET.to_string(),
            prefix,
            gzipped: false,
            due: stream.due,
        });
        streams_created.push(name);
    }

    // The ONE delivery source, and one delivery per destination kind.
    let source = format!("{ORIGIN_BUCKET}-source");
    let answered = logs(
        &started,
        "PutDeliverySource",
        &json!({"name": &source, "resourceArn": &arn, "logType": LOG_TYPE}),
    );
    assert_eq!(
        answered["deliverySource"]["service"].as_str(),
        Some("cloudfront"),
        "the delivery source must report the service that sends its logs, got {answered}"
    );
    assert_eq!(
        answered["deliverySource"]["resourceArns"],
        json!([&arn]),
        "the delivery source must represent the distribution, got {answered}"
    );
    for (index, (case, resource, kind)) in wiring.iter().enumerate() {
        let answered = logs(
            &started,
            "PutDeliveryDestination",
            &json!({
                "name": format!("started-logv2-destination-{index}"),
                "outputFormat": OUTPUT_FORMAT,
                "deliveryDestinationConfiguration": {"destinationResourceArn": resource},
            }),
        );
        assert_eq!(
            answered["deliveryDestination"]["deliveryDestinationType"].as_str(),
            Some(*kind),
            "case {case:?}: expected a {kind} destination, got {answered}"
        );
        let destination_arn = answered["deliveryDestination"]["arn"].clone();
        let created = logs(
            &started,
            "CreateDelivery",
            &json!({
                "deliverySourceName": &source,
                "deliveryDestinationArn": destination_arn,
                "recordFields": FIELDS,
            }),
        );
        assert_eq!(
            created["delivery"]["deliveryDestinationType"].as_str(),
            Some(*kind),
            "case {case:?}: the delivery must name a {kind} destination, got {created}"
        );
    }

    // The state the edge serves viewer traffic in, and the one its records travel from.
    wait_until(&started, "the distribution reports itself deployed", || {
        let (status, read) = cloudfront(
            &started,
            "GET",
            &format!("/{API_VERSION}/distribution/{id}"),
            "",
        );
        assert_eq!(
            status, 200,
            "GetDistribution must be served, got {status} with {read}"
        );
        (element(&read, "Status") == DEPLOYED).then_some(read)
    });
    for name in &streams_created {
        wait_until(&started, "the destination stream takes puts", || {
            let described = firehose(
                &started,
                "DescribeDeliveryStream",
                &json!({"DeliveryStreamName": name}),
            );
            (described["DeliveryStreamDescription"]["DeliveryStreamStatus"] == json!(ACTIVE))
                .then_some(described)
        });
    }

    // The traffic, sent to the published address by a client holding nothing else.
    let table = requests();
    let mut request_ids: Vec<String> = Vec::new();
    for request in &table {
        let answered = view(&started, request.case, &domain, &request.path);
        assert_eq!(
            answered.status, request.status,
            "case {:?}: expected the edge to answer {}, got {} with {:?}; the log:\n{}",
            request.case,
            request.status,
            answered.status,
            answered.body,
            started.log()
        );
        assert!(
            answered.cache.starts_with(request.result_type),
            "case {:?}: expected an X-Cache naming {:?}, got {:?}",
            request.case,
            request.result_type,
            answered.cache
        );
        assert!(
            !answered.request_id.is_empty(),
            "case {:?}: the edge answered no X-Amz-Cf-Id (status {})",
            request.case,
            answered.status
        );
        request_ids.push(answered.request_id);
    }
    let distinct: BTreeSet<&String> = request_ids.iter().collect();
    assert_eq!(
        distinct.len(),
        table.len(),
        "expected one identifier per served request, got {request_ids:?}"
    );

    // And every destination whose own window the case reads holds one record per served request,
    // carrying exactly the fields the deliveries were created with — the same record in both,
    // joinable on the identifier the edge handed the viewer.
    let mut joined: Vec<Vec<Value>> = Vec::new();
    for leg in legs
        .iter()
        .filter(|leg| leg.due == Due::WhileTheCaseRuns)
    {
        let held = records_until(&started, leg, table.len());
        assert_eq!(
            held.len(),
            table.len(),
            "case {:?}: expected one record per served request ({}), got {held:?}; the log:\n{}",
            leg.case,
            table.len(),
            started.log()
        );
        let mut ordered: Vec<Value> = Vec::new();
        for (request, request_id) in table.iter().zip(request_ids.iter()) {
            let record = held
                .iter()
                .find(|record| record["x-edge-request-id"].as_str() == Some(request_id.as_str()))
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?} ({}): expected a record of the request the edge identified, \
                         got {held:?}",
                        leg.case, request.case
                    )
                });
            let fields: BTreeSet<&str> = record
                .as_object()
                .map(|fields| fields.keys().map(String::as_str).collect())
                .unwrap_or_default();
            let wanted: BTreeSet<&str> = FIELDS.iter().copied().collect();
            assert_eq!(
                fields, wanted,
                "case {:?} ({}): expected exactly the delivery's record fields, got {record}",
                leg.case, request.case
            );
            for (field, expected) in [
                ("cs-uri-stem", request.path.clone()),
                ("sc-status", request.status.to_string()),
                ("x-edge-result-type", request.result_type.to_string()),
            ] {
                assert_eq!(
                    record[field].as_str(),
                    Some(expected.as_str()),
                    "case {:?} ({}): expected {field} {expected:?}, got {record}",
                    leg.case,
                    request.case
                );
            }
            ordered.push(record.clone());
        }
        joined.push(ordered);
    }
    for ordered in &joined {
        assert_eq!(
            ordered, &joined[0],
            "the record one request leaves in each destination is the same record, got {joined:?}"
        );
    }

    // And the destination whose stream asked for a window of minutes is still holding what it
    // was handed: the records above are in, so the pipeline fanned every request out to it too,
    // and the only thing between them and its own destination is the window it stated.
    for leg in legs.iter().filter(|leg| leg.due == Due::MinutesAway) {
        let held = records(&started, leg);
        assert!(
            held.is_empty(),
            "case {:?}: a window of minutes is the whole wait its records get, so nothing may \
             be written while the case runs, got {held:?}",
            leg.case
        );
    }
}

/// What one viewer request was answered.
struct Answered {
    status: u16,
    /// `X-Cache`, whose first word is the result classification.
    cache: String,
    /// `X-Amz-Cf-Id` — "an encrypted string that uniquely identifies a request".
    request_id: String,
    body: String,
}

/// One VIEWER request DIALLED at the published address over `https`, carrying no credential at
/// all — which is what a client handed a distribution's domain name sends. It goes over the
/// client that trusts the certificate this start published.
fn view(started: &Started, case: &str, domain: &str, path: &str) -> Answered {
    let url = format!("https://{domain}{path}");
    let answered = started
        .client()
        .get(&url)
        .send()
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the published address {url} answered nothing: {error}; the \
                 log:\n{}",
                started.log()
            )
        });
    let status = answered.status().as_u16();
    let header = |name: &str| {
        answered
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    let cache = header("x-cache");
    let request_id = header("x-amz-cf-id");
    Answered {
        status,
        cache,
        request_id,
        body: answered.text().unwrap_or_default(),
    }
}

/// `cloudfront:CreateOriginAccessControl` for an `s3` origin whose requests are always signed,
/// answering the control's id.
fn create_origin_access_control(started: &Started) -> String {
    let body = format!(
        "<OriginAccessControlConfig \
         xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <Name>{ORIGIN_BUCKET}-control</Name>\
         <SigningProtocol>sigv4</SigningProtocol>\
         <SigningBehavior>always</SigningBehavior>\
         <OriginAccessControlOriginType>s3</OriginAccessControlOriginType>\
         </OriginAccessControlConfig>"
    );
    let (status, answered) = cloudfront(
        started,
        "POST",
        &format!("/{API_VERSION}/origin-access-control"),
        &body,
    );
    assert_eq!(
        status, 201,
        "CreateOriginAccessControl must succeed, got {status} with {answered}"
    );
    let id = element(&answered, "Id");
    assert!(
        !id.is_empty(),
        "the created origin access control reports no Id: {answered}"
    );
    id
}

/// `cloudfront:CreateDistribution` over the private origin with `control` attached, answering
/// `(Id, DomainName, ARN)`.
fn create_distribution(started: &Started, control: &str) -> (String, String, String) {
    let body = format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>started-logv2</CallerReference>\
         <Origins><Quantity>1</Quantity><Items><Origin>\
         <Id>origin-bucket</Id>\
         <DomainName>{ORIGIN_BUCKET}.s3.{RUN_REGION}.amazonaws.com</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         <OriginAccessControlId>{control}</OriginAccessControlId>\
         </Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>origin-bucket</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <CachePolicyId>{CACHING_OPTIMIZED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <Comment>standard logging v2 over a private s3 origin</Comment>\
         <Enabled>true</Enabled></DistributionConfig>"
    );
    let (status, answered) = cloudfront(
        started,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        &body,
    );
    assert_eq!(
        status, 201,
        "CreateDistribution must succeed, got {status} with {answered}; the log:\n{}",
        started.log()
    );
    let (id, domain, arn) = (
        element(&answered, "Id"),
        element(&answered, "DomainName"),
        element(&answered, "ARN"),
    );
    assert!(
        !id.is_empty() && !domain.is_empty() && !arn.is_empty(),
        "the created distribution reports no Id, DomainName or ARN: {answered}"
    );
    (id, domain, arn)
}

/// One CloudFront control-plane call, answered with its status and its body.
fn cloudfront(started: &Started, method: &str, path: &str, document: &str) -> (u16, String) {
    let headers: Vec<(&str, &str)> = match document.is_empty() {
        true => Vec::new(),
        false => vec![("content-type", "application/xml")],
    };
    started.call(
        "cloudfront",
        method,
        path,
        &headers,
        document.as_bytes().to_vec(),
    )
}

/// One Firehose call, which must be accepted.
fn firehose(started: &Started, operation: &str, body: &Value) -> Value {
    rpc(started, "firehose", FIREHOSE_TARGET, operation, body)
}

/// One CloudWatch Logs call, which must be accepted.
fn logs(started: &Started, operation: &str, body: &Value) -> Value {
    rpc(started, "logs", LOGS_TARGET, operation, body)
}

/// One `X-Amz-Target` RPC call that must be accepted, answered with its parsed body.
fn rpc(
    started: &Started,
    signing_name: &str,
    target: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answered) = started.rpc(
        signing_name,
        &format!("{target}.{operation}"),
        JSON_1_1,
        body,
    );
    assert_eq!(
        status, 200,
        "{operation} must be accepted, got {status} with {answered}; the log:\n{}",
        started.log()
    );
    serde_json::from_str(&answered).unwrap_or(Value::Null)
}

/// The IAM role the destination stream's own delivery is made under, answering its ARN.
fn create_role(started: &Started) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "firehose.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let created = iam(
        started,
        "CreateRole",
        &[("RoleName", ROLE), ("AssumeRolePolicyDocument", &trust)],
    );
    let arn = element(&created, "Arn");
    assert!(!arn.is_empty(), "the created role reports no Arn: {created}");
    iam(
        started,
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
    );
    arn
}

/// One IAM action over its form wire, which must be accepted.
fn iam(started: &Started, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (key, value) in params {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let (status, answered) = started.call(
        "iam",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        body.into_bytes(),
    );
    assert_eq!(
        status, 200,
        "IAM {action} must be accepted, got {status} with {answered}"
    );
    answered
}

/// `s3:CreateBucket` in `region`, which is the Region the bucket is then addressed at.
fn create_bucket(started: &Started, region: &str, bucket: &str) {
    // "You can optionally specify an Amazon Web Services Region in your create bucket request"
    // (`CreateBucketConfiguration$LocationConstraint`); `us-east-1` is the one Region the
    // member does not name, so a create there carries no configuration at all.
    let body = match region == "us-east-1" {
        true => String::new(),
        false => format!(
            "<CreateBucketConfiguration \
             xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{region}</LocationConstraint></CreateBucketConfiguration>"
        ),
    };
    let (status, answered) = s3_text(
        started,
        region,
        "PUT",
        &format!("/{bucket}"),
        &[],
        body.into_bytes(),
    );
    assert_eq!(
        status, 200,
        "CreateBucket({bucket:?}) must succeed, got {status} with {answered}"
    );
}

/// `s3:PutBucketPolicy` in `region`.
fn put_bucket_policy(started: &Started, region: &str, bucket: &str, policy: &str) {
    let (status, answered) = s3_text(
        started,
        region,
        "PUT",
        &format!("/{bucket}?policy"),
        &[("content-type", "application/json")],
        policy.as_bytes().to_vec(),
    );
    assert!(
        (200..300).contains(&status),
        "PutBucketPolicy({bucket:?}) must succeed, got {status} with {answered}"
    );
}

/// One Amazon S3 call in `region`, answered as text.
fn s3_text(
    started: &Started,
    region: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, String) {
    let (status, answered) = started.call_bytes_in_region(region, "s3", method, path, headers, body);
    (status, String::from_utf8_lossy(&answered).to_string())
}

/// Every key `bucket` holds under `prefix`, in `region`.
fn keys_under(started: &Started, region: &str, bucket: &str, prefix: &str) -> Vec<String> {
    let (status, listed) = s3_text(
        started,
        region,
        "GET",
        &format!("/{bucket}?list-type=2&prefix={prefix}"),
        &[],
        Vec::new(),
    );
    assert_eq!(
        status, 200,
        "listing {bucket:?} under {prefix:?} must succeed, got {status} with {listed}"
    );
    listed
        .split("<Key>")
        .skip(1)
        .filter_map(|tail| tail.split("</Key>").next())
        .map(str::to_string)
        .collect()
}

/// The records one leg's destination holds, read the way a consumer of that kind of destination
/// reads them: the gzipped log file a vended-log delivery writes into a bucket, or the
/// newline-delimited records a delivery stream put into its own destination.
fn records(started: &Started, leg: &Leg) -> Vec<Value> {
    let mut held = Vec::new();
    for key in keys_under(started, PIPELINE_REGION, &leg.bucket, &leg.prefix) {
        let (status, fetched) = started.call_bytes_in_region(
            PIPELINE_REGION,
            "s3",
            "GET",
            &format!("/{}/{key}", leg.bucket),
            &[],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "case {:?}: reading {key:?} must succeed, got {status}",
            leg.case
        );
        if leg.gzipped {
            let parsed = logging::delivered_records(&fetched).unwrap_or_else(|| {
                panic!(
                    "case {:?}: the delivered object {key:?} is not a vended-log object, got {} \
                     byte(s)",
                    leg.case,
                    fetched.len()
                )
            });
            held.extend(parsed);
        } else {
            for line in String::from_utf8_lossy(&fetched).lines() {
                if line.trim().is_empty() {
                    continue;
                }
                held.push(serde_json::from_str(line).unwrap_or_else(|error| {
                    panic!(
                        "case {:?}: a record of {key:?} is not JSON ({error}): {line:?}",
                        leg.case
                    )
                }));
            }
        }
    }
    held
}

/// Look at `leg`'s destination until it holds `wanted` records or [`SETTLE_DEADLINE`] passes,
/// then answer whatever it holds. Waits on the CONDITION, never on a span.
fn records_until(started: &Started, leg: &Leg, wanted: usize) -> Vec<Value> {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let held = records(started, leg);
        if held.len() >= wanted || Instant::now() >= deadline {
            return held;
        }
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Look again until `probe` answers, or fail naming `what` once [`SETTLE_DEADLINE`] has passed.
fn wait_until<Answer>(
    started: &Started,
    what: &str,
    mut probe: impl FnMut() -> Option<Answer>,
) -> Answer {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        if let Some(answer) = probe() {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "{what} inside {SETTLE_DEADLINE:?}: it never did; the log:\n{}",
            started.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}
