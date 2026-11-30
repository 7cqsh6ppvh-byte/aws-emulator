// SPDX-License-Identifier: CC0-1.0

//! STANDARD LOGGING v2 over TWO senders at once: which log group carries the access-log record
//! of a viewer request that DIALS the address a distribution published as its `DomainName`, and
//! what a `DeleteDelivery` on ONE of those senders stops.
//!
//! RULE: the address a service publishes for a client to dial is an address this emulator itself
//! answers on, and what answers there is the data plane of the resource that published it
//! (`Distribution$DomainName` is "the domain name that corresponds to the distribution … such as
//! `d111111abcdef8.cloudfront.net`", the one value a viewer is handed), so a connection opened
//! against that `host:port` is a request served by THAT resource. A vended-log delivery source
//! "represents the resource that is actually sending the logs" and a delivery pairs "exactly one
//! delivery source and one delivery destination", so the records a destination carries are
//! exactly those of the requests ITS OWN source's resource served, each carrying that delivery's
//! own `recordFields` with every value read off the request and the answer it was given — and
//! none of another sender's requests, however alike the two requests are. `DeleteDelivery` "only
//! deletes the connection between the delivery source and delivery destination", so it stops the
//! records of the one pairing it names: that destination keeps what it already holds and takes no
//! later request, while every other sender's pipeline keeps carrying its own.
//!
//! Only a cross-service suite can state this, and only one whose viewer holds a SOCKET: the
//! published addresses and the two edges are CloudFront's, the origin objects are Amazon S3's and
//! the records are CloudWatch Logs'.
//! [`super::cloudfront_access_log_deliveries_carry_each_edge_request`] pins the fan-out of ONE
//! sender to several deliveries and the delete, for requests dispatched in process, and
//! [`super::cloudfront_dialled_address_vends_each_access_log_record`] pins that same one sender
//! dialled on a socket; neither has a second sender, so neither can state which pipeline a served
//! request belongs to. What a record owes a request, the record reader, the dial and the edge
//! harness are each reused from those suites rather than built again here.
//!
//! The rows span what the rule generalises over: WHICH sender's published address the request was
//! dialled at, crossed with the answer it got (the sender's own object under HTTP 200 classified a
//! miss, and a key no bucket holds, which the grant does not let an edge list, under HTTP 403
//! classified an error) — the refused path being the SAME path at both senders, so a record is
//! joined to its sender by the request it describes and not by what it asked for.
//!
//! Every asserted value is computed from what the row declares or read off the answer the dial
//! received; the published addresses, the delivery ids and the request identifiers are the
//! emulator's to mint.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::cloudfront_access_log_deliveries_carry_each_edge_request::{
    expected_value, is_date, is_time, records, records_until, Row, FROM_CLOUDFRONT, PRIMARY_FIELDS,
};
use super::cloudfront_dialled_edge_address_over_a_private_s3_origin::{dial, is_dialable};
use super::cloudfront_oac_s3_origin_edge::{
    awaited_deployment, create_bucket, create_distribution, create_origin_access_control,
    edge_listener_authority, is_published_edge_address, policy, put_bucket_policy, put_object,
    CLOUDFRONT_PRINCIPAL, REGION,
};
use super::logs_delivery_source_cloudfront_resource::logs;

/// The AWS-managed cache policy `Managed-CachingDisabled`, whose TTLs are all zero: every viewer
/// request under it reaches the origin, so each dial is a request of its own to be logged rather
/// than an answer the edge cache repeated.
const CACHING_DISABLED: &str = "4135ea2d-6df8-44a3-9df3-4b5a84be39ad";

/// The one `logType` a CloudFront delivery source sends ("For CloudFront, the valid value is
/// ACCESS_LOGS", `smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`).
const LOG_TYPE: &str = "ACCESS_LOGS";

/// `DeliveryDestination$outputFormat` each destination here is created under: the structured one
/// of `OutputFormat`'s own values (`smithy_query(query="shape",shape="OutputFormat")`), so every
/// record is a JSON object of its fields.
const OUTPUT_FORMAT: &str = "json";

/// `DeliveryDestination$deliveryDestinationType` of a destination that is a log group
/// (`smithy_query(query="shape",shape="DeliveryDestinationType")`).
const CWL: &str = "CWL";

/// The path NEITHER bucket holds, dialled at both senders: the one request both pipelines could
/// claim if a record were joined to a delivery by anything but the sender that served it.
const ABSENT_PATH: &str = "/absent.txt";

/// One SENDER of the table: the private bucket its distribution takes its origin from, and the
/// one object that bucket holds.
struct Sender {
    case: &'static str,
    bucket: &'static str,
    key: &'static str,
    body: &'static str,
}

/// The two senders, each with an object of its own so a 200 at one address cannot be an answer
/// the other's origin produced.
const SENDERS: &[Sender] = &[
    Sender {
        case: "the first sender",
        bucket: "cloudfront-vended-sender-one",
        key: "one.txt",
        body: "the object of the first sender",
    },
    Sender {
        case: "the second sender",
        bucket: "cloudfront-vended-sender-two",
        key: "two.txt",
        body: "the object of the second sender",
    },
];

/// One dialled viewer request: the sender whose published address it is dialled at, and what the
/// edge has to answer it — stated as the sibling suite's own [`Row`], so what a record owes this
/// request is read there rather than restated here.
struct Dialled {
    /// The index into [`SENDERS`] of the sender this request is dialled at.
    sender: usize,
    row: Row,
}

/// The requests of the first phase: each sender's own object, and the key neither bucket holds
/// dialled at both.
const REQUESTS: &[Dialled] = &[
    Dialled {
        sender: 0,
        row: Row {
            case: "the first sender's own object",
            path: "/one.txt",
            status: 200,
            result_type: "Miss",
        },
    },
    Dialled {
        sender: 0,
        row: Row {
            case: "a key the first sender's bucket does not hold",
            path: ABSENT_PATH,
            status: 403,
            result_type: "Error",
        },
    },
    Dialled {
        sender: 1,
        row: Row {
            case: "the second sender's own object",
            path: "/two.txt",
            status: 200,
            result_type: "Miss",
        },
    },
    Dialled {
        sender: 1,
        row: Row {
            case: "a key the second sender's bucket does not hold",
            path: ABSENT_PATH,
            status: 403,
            result_type: "Error",
        },
    },
];

/// The requests of the second phase, one per sender: each sender's own object dialled once more
/// after the FIRST sender's delivery has been severed.
const LATER: &[Dialled] = &[
    Dialled {
        sender: 0,
        row: Row {
            case: "the severed sender's object, dialled after the delete",
            path: "/one.txt",
            status: 200,
            result_type: "Miss",
        },
    },
    Dialled {
        sender: 1,
        row: Row {
            case: "the kept sender's object, dialled after the delete",
            path: "/two.txt",
            status: 200,
            result_type: "Miss",
        },
    },
];

/// One wired sender: the address its distribution published, the address a viewer dials it at,
/// and the one delivery that carries its access logs.
struct Wired {
    case: &'static str,
    /// The value the create published as `Distribution$DomainName`.
    domain: String,
    /// The `host:port` this emulator opened for that distribution, which a dialling viewer opens
    /// its connection to.
    address: String,
    /// The log group its delivery's destination names.
    log_group: String,
    /// `Delivery$id`.
    delivery: String,
}

/// The three services this suite exercises, mounted on `engine` as the router mounts them, with
/// request authentication as `authenticated` says.
fn emulator(engine: &Arc<engine::InMemoryEngine>, authenticated: bool) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(authenticated);
    router.register_service(
        service_com_amazonaws_cloudfront_cloudfront2020_05_31::EmulatedService::new(Arc::clone(
            engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            engine,
        )),
    );
    router
}

/// An ARN of a log group of this Region, which is what a delivery destination names.
fn log_group_arn(group: &str) -> String {
    format!(
        "arn:aws:logs:{REGION}:{}:log-group:{group}",
        engine::emulator_account_id()
    )
}

/// Wire one sender end to end: a private bucket holding its object, a distribution over it
/// through an origin access control, a delivery source over that distribution and one delivery
/// into a log group of its own.
async fn wire(
    setup: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    sender: &'static Sender,
) -> Wired {
    let case = sender.case;
    create_bucket(setup, case, sender.bucket).await;
    put_object(setup, case, sender.bucket, sender.key, sender.body, &[]).await;
    let control =
        create_origin_access_control(setup, case, &format!("{}-control", sender.bucket), "always")
            .await;
    let (id, domain, arn) = create_distribution(
        setup,
        case,
        sender.bucket,
        sender.bucket,
        &control,
        CACHING_DISABLED,
    )
    .await;
    // The grant this origin bucket carries, written after the create because it is scoped to the
    // distribution's own ARN: one sender's grant admits no other sender's origin fetch.
    put_bucket_policy(
        setup,
        case,
        sender.bucket,
        &policy(
            CLOUDFRONT_PRINCIPAL,
            "s3:GetObject",
            &format!("arn:aws:s3:::{}/*", sender.bucket),
            Some(&format!(
                "{{\"StringEquals\":{{\"AWS:SourceArn\":\"{arn}\"}}}}"
            )),
        ),
    )
    .await;

    // The source represents THIS distribution: it is what sends the records of this pipeline.
    let source = format!("{}-source", sender.bucket);
    let (status, answered) = logs(
        setup,
        "PutDeliverySource",
        &json!({"name": &source, "resourceArn": &arn, "logType": LOG_TYPE}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutDeliverySource must be accepted, got {status} {answered}"
    );
    assert_eq!(
        answered["deliverySource"]["resourceArns"],
        json!([arn]),
        "case {case:?}: expected the source to represent {arn:?}, got {answered}"
    );

    let log_group = format!("/aws/vendedlogs/{}", sender.bucket);
    let (status, answered) =
        logs(setup, "CreateLogGroup", &json!({"logGroupName": &log_group})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLogGroup({log_group:?}) must succeed, got {status} {answered}"
    );
    let (status, answered) = logs(
        setup,
        "PutDeliveryDestination",
        &json!({
            "name": format!("{}-destination", sender.bucket),
            "outputFormat": OUTPUT_FORMAT,
            "deliveryDestinationConfiguration": {
                "destinationResourceArn": log_group_arn(&log_group),
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutDeliveryDestination must be accepted, got {status} {answered}"
    );
    assert_eq!(
        answered["deliveryDestination"]["deliveryDestinationType"].as_str(),
        Some(CWL),
        "case {case:?}: expected a {CWL} destination, got {answered}"
    );
    let destination_arn = answered["deliveryDestination"]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !destination_arn.is_empty(),
        "case {case:?}: the created destination reports no ARN: {answered}"
    );
    let (status, answered) = logs(
        setup,
        "CreateDelivery",
        &json!({
            "deliverySourceName": &source,
            "deliveryDestinationArn": &destination_arn,
            "recordFields": PRIMARY_FIELDS,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateDelivery must be accepted, got {status} {answered}"
    );
    let delivery = answered["delivery"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !delivery.is_empty(),
        "case {case:?}: the created delivery reports no id: {answered}"
    );

    awaited_deployment(setup, case, &id).await;

    // There is nothing for a viewer to dial unless the published value is an address this
    // emulator answers on, and the address it opened for THIS distribution is the one a viewer
    // reaches that sender at.
    assert!(
        is_published_edge_address(&domain),
        "case {case:?}: expected an address this emulator answers on (host:port) as the \
         published DomainName, got {domain:?}"
    );
    let address = edge_listener_authority(engine, &id)
        .unwrap_or_else(|| panic!("case {case:?}: this emulator opened no address for {id}"));
    assert!(
        is_dialable(&address),
        "case {case:?}: expected a host:port a viewer can dial for {domain:?}, got {address:?}"
    );

    Wired {
        case,
        domain,
        address,
        log_group,
        delivery,
    }
}

/// Dial `wired`'s published address for `row` and answer the identifier the edge stamped on what
/// came back, having held the answer to the status and the classification the row declares.
async fn dialled(wired: &Wired, row: &Row) -> String {
    let served = dial(row.case, &wired.address, &wired.domain, row.path).await;
    assert_eq!(
        served.status, row.status,
        "case {:?}: expected the published address of {:?} to answer {}, got {} with {:?}",
        row.case, wired.case, row.status, served.status, served.body
    );
    let wanted = format!("{}{FROM_CLOUDFRONT}", row.result_type);
    let cache = served.header("x-cache");
    assert_eq!(
        cache, wanted,
        "case {:?}: expected X-Cache {wanted:?} at {:?}, got {cache:?}",
        row.case, wired.case
    );
    let request_id = served.header("x-amz-cf-id");
    assert!(
        !request_id.is_empty(),
        "case {:?}: expected the edge's own X-Amz-Cf-Id on the answer, got {:?}",
        row.case,
        served.raw
    );
    request_id
}

/// Hold `held` — every record one sender's destination carries — to being exactly one record per
/// request THAT sender served (`own`, each an answered request and the identifier it carried),
/// each joined to its request by that identifier and carrying exactly the delivery's own fields,
/// and to carrying no record of `foreign`, the identifiers of requests another sender served or
/// of requests served after this delivery was severed.
fn assert_own_records(
    wired: &Wired,
    held: &[Value],
    own: &[(&'static Row, String)],
    foreign: &[String],
) {
    let case = wired.case;
    assert_eq!(
        held.len(),
        own.len(),
        "case {case:?}: expected one record per request this sender served ({}), got {held:?}",
        own.len()
    );
    let wanted: BTreeSet<&str> = PRIMARY_FIELDS.iter().copied().collect();
    for (row, request_id) in own {
        let record = held
            .iter()
            .find(|record| record["x-edge-request-id"].as_str() == Some(request_id.as_str()))
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?} / {:?}: no record joins the answer's X-Amz-Cf-Id \
                     {request_id:?}, got {held:?}",
                    row.case
                )
            });
        let named: BTreeSet<&str> = record
            .as_object()
            .map(|members| members.keys().map(String::as_str).collect())
            .unwrap_or_default();
        assert_eq!(
            named, wanted,
            "case {case:?} / {:?}: expected exactly the delivery's own record fields, got \
             {record}",
            row.case
        );
        for field in PRIMARY_FIELDS.iter().copied() {
            let got = record[field].as_str().unwrap_or_default();
            if let Some(expected) = expected_value(row, request_id, field) {
                assert_eq!(
                    got, expected,
                    "case {case:?} / {:?}: expected {field:?} to be {expected:?}, got {got:?} in \
                     {record}",
                    row.case
                );
                continue;
            }
            // A field with no value of its own to compare is held to the FORM that field is
            // written in, through the same two predicates the sibling suites use.
            let well_formed = match field {
                "date" => is_date(got),
                "time" => is_time(got),
                _ => !got.is_empty(),
            };
            assert!(
                well_formed,
                "case {case:?} / {:?}: {field:?} is not written as that field is written, got \
                 {got:?} in {record}",
                row.case
            );
        }
    }
    for other in foreign {
        assert!(
            held.iter()
                .all(|record| record["x-edge-request-id"].as_str() != Some(other.as_str())),
            "case {case:?}: this delivery carries only the requests its own sender served while \
             it was live; {other:?} is not one of them, got {held:?}"
        );
    }
}

/// The requests of `served` that `sender` served, and the identifiers the others were answered
/// with — the two halves every destination is held to.
fn split(
    served: &[(usize, &'static Row, String)],
    sender: usize,
) -> (Vec<(&'static Row, String)>, Vec<String>) {
    let own = served
        .iter()
        .filter(|(index, _, _)| *index == sender)
        .map(|(_, row, request_id)| (*row, request_id.clone()))
        .collect();
    let foreign = served
        .iter()
        .filter(|(index, _, _)| *index != sender)
        .map(|(_, _, request_id)| request_id.clone())
        .collect();
    (own, foreign)
}

#[tokio::test]
async fn each_senders_delivery_carries_only_the_requests_its_own_address_served() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let setup = emulator(&engine, false);

    let mut wired: Vec<Wired> = Vec::new();
    for sender in SENDERS {
        wired.push(wire(&setup, &engine, sender).await);
    }
    // Each sender publishes an address of its own, which is what makes a dial a choice of sender.
    assert_ne!(
        wired[0].domain, wired[1].domain,
        "expected each sender to publish an address of its own, got {:?} twice",
        wired[0].domain
    );

    // Phase one: every request dialled at its own sender's published address, and the identifier
    // the edge stamped on each answer, which is what joins an answer to its record.
    let mut served: Vec<(usize, &'static Row, String)> = Vec::new();
    for request in REQUESTS {
        let request_id = dialled(&wired[request.sender], &request.row).await;
        served.push((request.sender, &request.row, request_id));
    }
    let identifiers: Vec<&str> = served
        .iter()
        .map(|(_, _, request_id)| request_id.as_str())
        .collect();
    let distinct: BTreeSet<&str> = identifiers.iter().copied().collect();
    assert_eq!(
        distinct.len(),
        REQUESTS.len(),
        "case \"the dialled phase\": expected {} distinct X-Amz-Cf-Id values, got {identifiers:?}",
        REQUESTS.len()
    );

    // Each sender's destination carries exactly the requests that sender served, and none of the
    // other's — the refused path being the same at both, so only the sender tells them apart.
    for (index, sender) in wired.iter().enumerate() {
        let (own, foreign) = split(&served, index);
        let held = records_until(&setup, &sender.log_group, own.len()).await;
        assert_own_records(sender, &held, &own, &foreign);
    }

    // Phase two: the FIRST sender's delivery is severed, and both addresses are dialled once
    // more.
    let (status, answered) = logs(
        &setup,
        "DeleteDelivery",
        &json!({"id": &wired[0].delivery}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the delete itself\": expected DeleteDelivery to be accepted, got {status} \
         {answered}"
    );

    let mut later: Vec<(usize, &'static Row, String)> = Vec::new();
    for request in LATER {
        let request_id = dialled(&wired[request.sender], &request.row).await;
        later.push((request.sender, &request.row, request_id));
    }

    // The sender whose delivery was left alone keeps carrying what its address serves: its own
    // later request included, and still nothing of the other sender's.
    let (mut kept_own, mut kept_foreign) = split(&served, 1);
    let (later_kept, later_foreign) = split(&later, 1);
    kept_own.extend(later_kept);
    kept_foreign.extend(later_foreign);
    let carried = records_until(&setup, &wired[1].log_group, kept_own.len()).await;
    assert_own_records(&wired[1], &carried, &kept_own, &kept_foreign);

    // And the severed delivery's destination keeps the records it already had and takes neither
    // the later request of its own sender nor anything of the other's — read at a point where the
    // sibling has already taken its later request, so this is not a look taken too early.
    let (severed_own, mut severed_absent) = split(&served, 0);
    severed_absent.extend(
        later
            .iter()
            .map(|(_, _, request_id)| request_id.clone())
            .collect::<Vec<String>>(),
    );
    let left = records(&setup, &wired[0].log_group).await;
    assert_own_records(&wired[0], &left, &severed_own, &severed_absent);
}
