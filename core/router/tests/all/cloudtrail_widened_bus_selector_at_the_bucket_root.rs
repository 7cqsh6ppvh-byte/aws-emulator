// SPDX-License-Identifier: CC0-1.0

//! What a trail delivering at its bucket's ROOT logs once its data-event selector is WIDENED,
//! on the emulator a customer STARTS — the binary, on its own port, with request
//! authentication on, reached over TLS with SigV4-signed calls.
//!
//! RULE: a trail's event selectors are evaluated PER CALL against the set in force when that
//! call is served — "when an event occurs in your account, CloudTrail evaluates the event
//! selectors or advanced event selectors in all trails. For each trail, if the event matches
//! any event selector, the trail processes and logs the event" (`PutEventSelectors`) — and
//! `PutEventSelectors` REPLACES that set wholesale ("if you apply AdvancedEventSelectors to a
//! trail, any existing EventSelectors are overwritten"). So a resource the new set names is
//! logged from the moment it is applied, a resource it does not name is logged no more than
//! before, and none of that depends on the trail's destination layout, on how the set was
//! widened, on how the publication addressed its bus, or on the Region the account is driven
//! in.
//!
//! WHAT THIS SUITE ADDS over the CloudTrail crate's own `data_event_selector_replacement`,
//! which drives the same rule in process and reads the delivered RECORDS: the legs here run
//! against the STARTED binary over its own socket, and they span the dimensions that suite
//! holds fixed — a destination with NO `S3KeyPrefix`, so the files land under `AWSLogs/` at
//! the bucket's root and the bucket policy grants the write the way CloudTrail documents it
//! (scoped to that area and to the TRAIL the delivery is made for); a widening written as one
//! more ARN on the one selector and as one more SELECTOR; a publication addressing its bus by
//! name, by ARN and by naming no bus at all (the account's own `default` bus); the delivered
//! files READ back between the legs; and the whole scenario driven from a second Region.
//!
//! Each leg reads the trail's area STRAIGHT AFTER the call it is about and waits for nothing:
//! a delivery is made while the call that caused it is being served, so it is already there on
//! the first look — the same timing the sibling delivery suites rest on.
//!
//! A delivered file is counted by its KEY here, and the negative legs are what make that
//! count mean something: `core/router/Cargo.toml` is a pinned path in this repository, so this
//! test crate can take no decompressor. What a delivered RECORD carries is pinned where the
//! gzip reader lives, in the CloudTrail crate's own
//! `tests/all/data_event_selector_replacement.rs`.

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::elements;

/// The account every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`), which owns
/// the bucket, the buses and the trail and names every delivered log file's area.
const ACCOUNT: &str = "000000000000";

/// A Region other than the one the emulator's published configuration names, for the phase
/// that drives the whole scenario from a second Region.
const OTHER_REGION: &str = "us-west-2";

/// CloudTrail's and EventBridge's `X-Amz-Target` prefixes, and the `awsJson1_1` content type
/// both speak.
const CLOUDTRAIL_TARGET_PREFIX: &str = "CloudTrail_20131101.";
const EVENTS_TARGET_PREFIX: &str = "AWSEvents.";
const JSON_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// The `eventCategory` an advanced event selector pins a data event by, and the type an event
/// bus is named by in a record's `resources` and in a selector's `resources.type` field.
const DATA_CATEGORY: &str = "Data";
const EVENT_BUS_RESOURCE_TYPE: &str = "AWS::Events::EventBus";

/// The account's own event bus, which an entry naming no bus publishes onto
/// (`PutEventsRequestEntry$EventBusName`: "if you do not specify a value for this parameter,
/// then the default event bus is used").
const DEFAULT_BUS_NAME: &str = "default";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The three members an entry must carry for EventBridge to accept it.
const EVENT_SOURCE_NAME: &str = "com.example.orders";
const EVENT_DETAIL_TYPE: &str = "order placed";
const EVENT_DETAIL: &str = r#"{"orderId":"A-1"}"#;

/// How many times the trail's area is looked at again before an ABSENCE is believed. The
/// delivery is made while the call that caused it is served — every positive leg finds its
/// file on the first look — so an area still holding the same files after this many looks
/// holds them because the set in force admitted nothing more.
const ABSENCE_LOOKS: usize = 10;

/// How one phase widens the trail's set — the two ways a client writes the same widening.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Widened {
    /// One selector whose `resources.ARN` condition gains the second bus.
    OneMoreArn,
    /// A SECOND selector naming the bus the first does not.
    OneMoreSelector,
}

/// One phase of the rule: the same legs, driven a different way.
struct Phase {
    case: &'static str,
    /// The Region every call of the phase is signed for.
    region: &'static str,
    /// What the bucket, the trail and the buses the phase owns are named after.
    slug: &'static str,
    /// How the widened set is written.
    widened: Widened,
    /// Whether a published entry names its bus by ARN rather than by name.
    publish_by_arn: bool,
    /// Whether the selector calls address the trail by its bare NAME rather than by its ARN.
    address_trail_by_name: bool,
    /// Whether the delivered files are READ back (`GetObject`) between the legs, which is what
    /// a client inspecting the records does.
    read_between_legs: bool,
    /// Whether the publication after the widening names BOTH buses rather than the added one.
    publish_both_after: bool,
    /// Whether the bus the widened set ADDS is the account's own `default` bus, which a
    /// publication reaches by naming no bus at all.
    added_is_default: bool,
}

/// One CloudTrail call that has to be served.
fn cloudtrail(started: &Started, region: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc_in_region(
        region,
        "cloudtrail",
        &format!("{CLOUDTRAIL_TARGET_PREFIX}{operation}"),
        JSON_CONTENT_TYPE,
        body,
    );
    assert_eq!(
        status, 200,
        "CloudTrail {operation} must answer 200, got {status} with {text}; the log:\n{}",
        started.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One EventBridge call that has to be served.
fn events(started: &Started, region: &str, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc_in_region(
        region,
        "events",
        &format!("{EVENTS_TARGET_PREFIX}{operation}"),
        JSON_CONTENT_TYPE,
        body,
    );
    assert_eq!(
        status, 200,
        "EventBridge {operation} must answer 200, got {status} with {text}; the log:\n{}",
        started.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// Create the log bucket, naming its Region the way a client outside the emulator's own Region
/// has to.
fn create_bucket(started: &Started, region: &str, named: &str) {
    let body = if region == REGION {
        Vec::new()
    } else {
        format!(
            "<CreateBucketConfiguration><LocationConstraint>{region}\
             </LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes()
    };
    let (status, text) = started.call_in_region(
        region,
        "s3",
        "PUT",
        &format!("/{named}"),
        &[("content-type", "application/xml")],
        body,
    );
    assert_eq!(
        status, 200,
        "CreateBucket({named:?}) must succeed, got {status} with {text}"
    );
}

/// The ARN of the trail a phase creates, which the bucket policy is written for BEFORE the
/// trail exists — the order a client sets a destination up in.
fn trail_arn(phase: &Phase) -> String {
    format!(
        "arn:aws:cloudtrail:{}:{ACCOUNT}:trail/{}-trail",
        phase.region, phase.slug
    )
}

/// How the phase's selector calls name the trail.
fn trail_identifier(phase: &Phase) -> String {
    if phase.address_trail_by_name {
        format!("{}-trail", phase.slug)
    } else {
        trail_arn(phase)
    }
}

/// Attach the policy that lets CloudTrail deliver into the phase's bucket at its ROOT: the ACL
/// check on the bucket, and the object write under `AWSLogs/<account>/*` for this trail alone.
fn grant_delivery(started: &Started, phase: &Phase, named: &str) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "AWSCloudTrailAclCheck",
                "Effect": "Allow",
                "Principal": {"Service": "cloudtrail.amazonaws.com"},
                "Action": "s3:GetBucketAcl",
                "Resource": format!("arn:aws:s3:::{named}"),
                "Condition": {"StringEquals": {"aws:SourceArn": trail_arn(phase)}},
            },
            {
                "Sid": "AWSCloudTrailWrite",
                "Effect": "Allow",
                "Principal": {"Service": "cloudtrail.amazonaws.com"},
                "Action": "s3:PutObject",
                "Resource": format!("arn:aws:s3:::{named}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/*"),
                "Condition": {"StringEquals": {
                    "s3:x-amz-acl": "bucket-owner-full-control",
                    "aws:SourceArn": trail_arn(phase),
                }},
            },
        ],
    })
    .to_string();
    let (status, text) = started.call_in_region(
        phase.region,
        "s3",
        "PUT",
        &format!("/{named}?policy"),
        &[("content-type", "application/json")],
        document.into_bytes(),
    );
    assert!(
        (200..300).contains(&status),
        "PutBucketPolicy({named:?}) must succeed, got {status} with {text}"
    );
}

/// Create one custom event bus and answer the ARN EventBridge minted for it.
fn event_bus(started: &Started, region: &str, name: &str) -> String {
    events(started, region, "CreateEventBus", &json!({"Name": name}))["EventBusArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateEventBus({name:?}) must report an EventBusArn"))
        .to_string()
}

/// One field selector stating `Equals` over `values`.
fn equals(field: &str, values: &[&str]) -> Value {
    json!({"Field": field, "Equals": values})
}

/// A data-event selector over the event-bus type, narrowed to the buses `bus_arns` names.
fn bus_selector_entry(name: &str, bus_arns: &[&str]) -> Value {
    json!({
        "Name": name,
        "FieldSelectors": [
            equals("eventCategory", &[DATA_CATEGORY]),
            equals("resources.type", &[EVENT_BUS_RESOURCE_TYPE]),
            equals("resources.ARN", bus_arns),
        ],
    })
}

/// Install `selectors` on the phase's trail and read them back, which is what a client does to
/// confirm the configuration it asked for is the one the trail now carries.
fn apply_selectors(started: &Started, phase: &Phase, leg: &str, selectors: &Value) {
    let identifier = trail_identifier(phase);
    let applied = cloudtrail(
        started,
        phase.region,
        "PutEventSelectors",
        &json!({"TrailName": identifier, "AdvancedEventSelectors": selectors}),
    );
    assert_eq!(
        applied.get("AdvancedEventSelectors"),
        Some(selectors),
        "case {:?} ({leg}): PutEventSelectors must echo the selectors it stored, got {applied}",
        phase.case
    );
    let read = cloudtrail(
        started,
        phase.region,
        "GetEventSelectors",
        &json!({"TrailName": identifier}),
    );
    assert_eq!(
        read.get("AdvancedEventSelectors"),
        Some(selectors),
        "case {:?} ({leg}): GetEventSelectors must report the selectors as submitted, got {read}",
        phase.case
    );
}

/// Create the phase's trail with NO key prefix, install `selectors`, start it logging and
/// confirm it reports itself logging — the calls a client installs such a configuration with.
fn logging_trail(started: &Started, phase: &Phase, bucket: &str, selectors: &Value) {
    let created = cloudtrail(
        started,
        phase.region,
        "CreateTrail",
        &json!({
            "Name": format!("{}-trail", phase.slug),
            "S3BucketName": bucket,
            "IsMultiRegionTrail": false,
            "IncludeGlobalServiceEvents": false,
        }),
    );
    assert_eq!(
        created["TrailARN"],
        json!(trail_arn(phase)),
        "case {:?}: CreateTrail must report the trail's own ARN, got {created}",
        phase.case
    );
    apply_selectors(started, phase, "the set the trail starts with", selectors);
    cloudtrail(
        started,
        phase.region,
        "StartLogging",
        &json!({"Name": trail_identifier(phase)}),
    );
    let status = cloudtrail(
        started,
        phase.region,
        "GetTrailStatus",
        &json!({"Name": trail_identifier(phase)}),
    );
    assert_eq!(
        status["IsLogging"],
        json!(true),
        "case {:?}: the trail must report it is logging, got {status}; the log:\n{}",
        phase.case,
        started.log()
    );
}

/// One published entry addressed to the bus `bus` names — or, for an EMPTY `bus`, an entry
/// naming no bus at all, which publishes onto the account's default bus.
fn entry(bus: &str) -> Value {
    let mut entry = json!({
        "Source": EVENT_SOURCE_NAME,
        "DetailType": EVENT_DETAIL_TYPE,
        "Detail": EVENT_DETAIL,
    });
    if !bus.is_empty() {
        entry["EventBusName"] = json!(bus);
    }
    entry
}

/// Publish onto each bus `buses` names in ONE call, which is one call on the contents of each
/// bus they name.
fn publish(started: &Started, phase: &Phase, buses: &[&str]) {
    let entries: Vec<Value> = buses.iter().map(|bus| entry(bus)).collect();
    let answered = events(
        started,
        phase.region,
        "PutEvents",
        &json!({"Entries": entries}),
    );
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {:?}: every published entry must be ingested, got {answered}",
        phase.case
    );
}

/// Every object key the phase's bucket holds under the trail's whole delivery area.
fn delivered_keys(started: &Started, phase: &Phase, bucket: &str) -> Vec<String> {
    let prefix = format!("{LOG_FILE_ROOT_SEGMENT}/");
    let (status, text) = started.call_in_region(
        phase.region,
        "s3",
        "GET",
        &format!("/{bucket}?list-type=2&prefix={prefix}"),
        &[],
        Vec::new(),
    );
    assert_eq!(
        status, 200,
        "ListObjectsV2({bucket:?}, {prefix:?}) must succeed, got {status} with {text}"
    );
    let mut keys = elements(&text, "Key");
    keys.sort();
    keys
}

/// Read every delivered file back, which is what a client inspecting the records does: the
/// bytes are a gzip stream this crate cannot inflate, so what is asserted is that the object
/// store answers with one.
fn read_delivered(started: &Started, phase: &Phase, bucket: &str, keys: &[String]) {
    for key in keys {
        let (status, body) = started.call_bytes_in_region(
            phase.region,
            "s3",
            "GET",
            &format!("/{bucket}/{key}"),
            &[],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "case {:?}: GetObject({key:?}) must succeed, got {status}",
            phase.case
        );
        assert!(
            body.starts_with(&[0x1f, 0x8b]),
            "case {:?}: expected {key:?} to answer a gzip stream, got {} byte(s)",
            phase.case,
            body.len()
        );
    }
}

/// Assert the trail's area holds exactly `wanted` log files, each under the documented layout.
///
/// Read STRAIGHT AFTER the call the files are owed for and with no wait: the delivery is made
/// while that call is being served. The area is then looked at again, so a leg that expects
/// nothing more is judged against an area that stays as it is rather than against one look.
fn assert_delivered(started: &Started, phase: &Phase, bucket: &str, wanted: usize) -> Vec<String> {
    let keys = delivered_keys(started, phase, bucket);
    assert_eq!(
        keys.len(),
        wanted,
        "case {:?}: expected {wanted} delivered log file(s) on the first look after the call, \
         got {keys:?}; the log:\n{}",
        phase.case,
        started.log()
    );
    for _ in 0..ABSENCE_LOOKS {
        let again = delivered_keys(started, phase, bucket);
        assert_eq!(
            again.len(),
            wanted,
            "case {:?}: expected the set in force to admit {wanted} log file(s) and no more, \
             got {again:?}; the log:\n{}",
            phase.case,
            started.log()
        );
    }
    let area = format!(
        "{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/{LOG_FILE_SERVICE_SEGMENT}/{}/",
        phase.region
    );
    for key in &keys {
        assert!(
            key.starts_with(&area) && key.ends_with(LOG_FILE_SUFFIX),
            "case {:?}: expected a log file under {area:?} ending {LOG_FILE_SUFFIX}, got {key:?}",
            phase.case
        );
    }
    keys
}

/// Drive one phase: the set the trail starts with, the widened set, and a bus NEITHER set
/// names.
fn run(started: &Started, phase: &Phase) {
    let bucket = format!("{}-logs", phase.slug);
    let named_bus = format!("{}-named", phase.slug);
    let added_bus = format!("{}-added", phase.slug);
    // A bus no selector of this phase ever names, which is what makes the file COUNTS above
    // evidence of a selective delivery rather than of a delivery that logs everything.
    let unnamed_bus = format!("{}-unnamed", phase.slug);
    create_bucket(started, phase.region, &bucket);
    grant_delivery(started, phase, &bucket);
    let named_arn = event_bus(started, phase.region, &named_bus);
    let added_arn = if phase.added_is_default {
        // The account's default bus exists without being created, and a publication reaches it
        // by naming no bus at all.
        format!(
            "arn:aws:events:{}:{ACCOUNT}:event-bus/{DEFAULT_BUS_NAME}",
            phase.region
        )
    } else {
        event_bus(started, phase.region, &added_bus)
    };
    event_bus(started, phase.region, &unnamed_bus);
    let (named_addressed, added_addressed) = match (phase.added_is_default, phase.publish_by_arn) {
        (true, _) => (named_bus.clone(), String::new()),
        (false, true) => (named_arn.clone(), added_arn.clone()),
        (false, false) => (named_bus.clone(), added_bus.clone()),
    };

    let first = json!([bus_selector_entry("the named buses", &[&named_arn])]);
    logging_trail(started, phase, &bucket, &first);

    // One call onto BOTH buses: the set in force names one of them, so one record is delivered
    // and the other publication is withheld.
    publish(started, phase, &[&named_addressed, &added_addressed]);
    let delivered = assert_delivered(started, phase, &bucket, 1);
    if phase.read_between_legs {
        read_delivered(started, phase, &bucket, &delivered);
    }

    // WIDENED on the trail that is already logging: the bus the new set adds is delivered from
    // now on, and the bus it still names goes on being delivered.
    let widened = match phase.widened {
        Widened::OneMoreArn => json!([bus_selector_entry(
            "the named buses",
            &[&named_arn, &added_arn]
        )]),
        Widened::OneMoreSelector => json!([
            bus_selector_entry("the named buses", &[&named_arn]),
            bus_selector_entry("the bus just added", &[&added_arn]),
        ]),
    };
    apply_selectors(started, phase, "the widened set", &widened);
    let after: Vec<&str> = if phase.publish_both_after {
        vec![&named_addressed, &added_addressed]
    } else {
        vec![&added_addressed]
    };
    let expected = delivered.len() + if phase.publish_both_after { 2 } else { 1 };
    publish(started, phase, &after);
    assert_delivered(started, phase, &bucket, expected);

    // And the widened set is still a SET: a publication onto a bus it does not name is logged
    // no more after the widening than before it.
    publish(started, phase, &[&unnamed_bus]);
    assert_delivered(started, phase, &bucket, expected);
}

/// RULE: the selector set in force when a call is served decides whether that call is logged, so
/// a set widened on a trail that is already logging delivers the resource it adds from then on
/// and nothing else — at the bucket's root exactly as under a key prefix, however the set was
/// widened, however the publication addressed its bus, and whichever Region the account is
/// driven in.
#[test]
fn a_widened_bus_selector_delivers_the_bus_it_adds_at_the_bucket_root() {
    let started = Started::start();
    let phases = [
        Phase {
            case: "widened by one more ARN, published by bus name",
            region: REGION,
            slug: "widened-arn",
            widened: Widened::OneMoreArn,
            publish_by_arn: false,
            address_trail_by_name: false,
            read_between_legs: false,
            publish_both_after: false,
            added_is_default: false,
        },
        Phase {
            case: "the delivered files read back between the legs",
            region: REGION,
            slug: "widened-read",
            widened: Widened::OneMoreArn,
            publish_by_arn: false,
            address_trail_by_name: false,
            read_between_legs: true,
            publish_both_after: false,
            added_is_default: false,
        },
        Phase {
            case: "both buses published after the widening",
            region: REGION,
            slug: "widened-both",
            widened: Widened::OneMoreArn,
            publish_by_arn: false,
            address_trail_by_name: false,
            read_between_legs: true,
            publish_both_after: true,
            added_is_default: false,
        },
        Phase {
            case: "widened by one more selector, published by bus ARN",
            region: REGION,
            slug: "widened-selector",
            widened: Widened::OneMoreSelector,
            publish_by_arn: true,
            address_trail_by_name: true,
            read_between_legs: false,
            publish_both_after: false,
            added_is_default: false,
        },
        Phase {
            case: "the account's default bus added to the set",
            region: REGION,
            slug: "widened-default",
            widened: Widened::OneMoreArn,
            publish_by_arn: false,
            address_trail_by_name: false,
            read_between_legs: true,
            publish_both_after: false,
            added_is_default: true,
        },
        Phase {
            case: "driven entirely from another Region",
            region: OTHER_REGION,
            slug: "widened-region",
            widened: Widened::OneMoreArn,
            publish_by_arn: false,
            address_trail_by_name: true,
            read_between_legs: true,
            publish_both_after: true,
            added_is_default: false,
        },
    ];
    for phase in &phases {
        run(&started, phase);
    }
}
