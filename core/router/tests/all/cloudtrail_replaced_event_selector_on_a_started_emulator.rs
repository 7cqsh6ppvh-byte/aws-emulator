// SPDX-License-Identifier: CC0-1.0

//! What a trail that is ALREADY logging delivers once its advanced event selectors are
//! REPLACED, on the emulator a customer STARTS — the binary, on its own port, with request
//! authentication on, reached over TLS with SigV4-signed calls.
//!
//! RULE: a trail's event selectors are evaluated PER CALL against the set in force when that
//! call is served — "when an event occurs in your account, CloudTrail evaluates the event
//! selectors or advanced event selectors in all trails. For each trail, if the event matches
//! any event selector, the trail processes and logs the event" (`PutEventSelectors`) — and
//! `PutEventSelectors` REPLACES that set wholesale ("if you apply AdvancedEventSelectors to a
//! trail, any existing EventSelectors are overwritten"). So a replacement applied to a logging
//! trail decides every LATER call and no earlier one: a resource the new set names is logged
//! from that point on, and one it stops naming is logged no longer.
//!
//! The data events the rule is read through here are EventBridge PUBLICATIONS: a call on the
//! CONTENTS of one event bus, which a trail's selector names by the `AWS::Events::EventBus`
//! resource type and that bus's ARN. The legs therefore span what the rule generalises over:
//! the set is WIDENED by one more ARN and then NARROWED back to the first, and each leg
//! publishes onto the bus the set in force names AND onto the bus it does not, so what arrived
//! is read against what that set admits rather than against one expected number.
//!
//! What a delivered FILE is (a gzip stream whose JSON holds its records under `Records`) and
//! what each RECORD carries are pinned where the gzip reader lives — the CloudTrail crate's own
//! `tests/all/data_event_selector_replacement.rs`, which reads the records of these very legs.
//! `core/router/Cargo.toml` is a pinned path in this repository, so this test crate can take no
//! decompressor; here a delivery is asserted by its key layout and by HOW MANY files arrived
//! under the trail's own area, which is what the selector in force decides.
//!
//! The started binary is driven through the harness this test crate publishes for exactly that
//! ([`crate::cfn_deployed_pipeline_on_a_started_emulator::Started`]), so how the emulator is
//! started, trusted and signed for is stated once for every suite that starts it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::elements;

/// The account every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`), which owns the
/// bucket, the buses and the trail and names every delivered log file's area.
const ACCOUNT: &str = "000000000000";

/// The bucket the trail delivers into, and the key prefix it delivers under.
const LOG_BUCKET: &str = "replaced-selector-trail-logs";
const KEY_PREFIX: &str = "replaced";

/// The trail whose selectors are replaced while it logs.
const TRAIL: &str = "replaced-selector-trail";

/// The two custom buses: the one the first set names, and the one the widened set adds.
const NAMED_BUS: &str = "replaced-selector-named";
const ADDED_BUS: &str = "replaced-selector-added";

/// CloudTrail's and EventBridge's `X-Amz-Target` prefixes, and the `awsJson1_1` content type
/// both speak.
const CLOUDTRAIL_TARGET_PREFIX: &str = "CloudTrail_20131101.";
const EVENTS_TARGET_PREFIX: &str = "AWSEvents.";
const JSON_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// The `eventCategory` an advanced event selector pins a data event by, and the type an event
/// bus is named by in a record's `resources` and in a selector's `resources.type` field.
const DATA_CATEGORY: &str = "Data";
const EVENT_BUS_RESOURCE_TYPE: &str = "AWS::Events::EventBus";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The three members an entry must carry for EventBridge to accept it.
const EVENT_SOURCE_NAME: &str = "com.example.orders";
const EVENT_DETAIL_TYPE: &str = "order placed";
const EVENT_DETAIL: &str = r#"{"orderId":"A-1"}"#;

/// How long a delivery is waited for, and how often it is looked for. The wait is on a
/// CONDITION and the span is generous, so a loaded host spends none of it; what it bounds is a
/// delivery that never comes.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How many times the trail's area is looked at again before an ABSENCE is believed. The
/// delivery is made while the call that caused it is being served — every positive leg below
/// finds its file on the first look — so an area still holding the same files after this many
/// looks holds them because the set in force admitted nothing more.
const ABSENCE_LOOKS: usize = 10;

/// How many callers publish at once, and how many times each, in the concurrent round: the set
/// in force is read per CALL, so each of those calls is one more delivery.
const CONCURRENT_CALLERS: usize = 4;
const CONCURRENT_ROUNDS: usize = 5;

/// One CloudTrail call that has to be served.
fn cloudtrail(started: &Started, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc(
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
fn events(started: &Started, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc(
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

/// Create the log bucket.
fn create_bucket(started: &Started, named: &str) {
    let (status, text) = started.call(
        "s3",
        "PUT",
        &format!("/{named}"),
        &[("content-type", "application/xml")],
        Vec::new(),
    );
    assert_eq!(
        status, 200,
        "CreateBucket({named:?}) must succeed, got {status} with {text}"
    );
}

/// Attach the policy that lets CloudTrail deliver into `named` under the trail's own key
/// prefix: the ACL check on the bucket, and the object write under that prefix's delivery area —
/// `<key-prefix>/AWSLogs/<account>/*`, which is exactly the area the delivery writes into.
fn grant_delivery(started: &Started, named: &str) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "AWSCloudTrailAclCheck",
                "Effect": "Allow",
                "Principal": {"Service": "cloudtrail.amazonaws.com"},
                "Action": "s3:GetBucketAcl",
                "Resource": format!("arn:aws:s3:::{named}"),
            },
            {
                "Sid": "AWSCloudTrailWrite",
                "Effect": "Allow",
                "Principal": {"Service": "cloudtrail.amazonaws.com"},
                "Action": "s3:PutObject",
                "Resource": format!(
                    "arn:aws:s3:::{named}/{KEY_PREFIX}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/*"
                ),
                "Condition": {"StringEquals": {"s3:x-amz-acl": "bucket-owner-full-control"}},
            },
        ],
    })
    .to_string();
    let (status, text) = started.call(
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
fn event_bus(started: &Started, name: &str) -> String {
    events(started, "CreateEventBus", &json!({"Name": name}))["EventBusArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateEventBus({name:?}) must report an EventBusArn"))
        .to_string()
}

/// The advanced event selector that admits the publications onto the buses `bus_arns` names,
/// and onto no other bus.
fn bus_selector(bus_arns: &[&str]) -> Value {
    json!([{
        "Name": "the named buses",
        "FieldSelectors": [
            {"Field": "eventCategory", "Equals": [DATA_CATEGORY]},
            {"Field": "resources.type", "Equals": [EVENT_BUS_RESOURCE_TYPE]},
            {"Field": "resources.ARN", "Equals": bus_arns},
        ],
    }])
}

/// Install `selectors` on the trail `trail_arn` names and read them back, which is what a
/// client does to confirm the configuration it asked for is the one the trail now carries.
fn apply_selectors(started: &Started, case: &str, trail_arn: &str, selectors: &Value) {
    cloudtrail(
        started,
        "PutEventSelectors",
        &json!({"TrailName": trail_arn, "AdvancedEventSelectors": selectors}),
    );
    let read = cloudtrail(
        started,
        "GetEventSelectors",
        &json!({"TrailName": trail_arn}),
    );
    assert_eq!(
        read.get("AdvancedEventSelectors"),
        Some(selectors),
        "case {case:?}: GetEventSelectors must report the selectors as submitted, got {read}"
    );
}

/// Point the trail at the log bucket under its key prefix, install `selectors` on it, start it
/// logging and confirm it reports itself logging — the calls a client installs such a
/// configuration with — and answer the trail's ARN.
fn logging_trail(started: &Started, selectors: &Value) -> String {
    let created = cloudtrail(
        started,
        "CreateTrail",
        &json!({
            "Name": TRAIL,
            "S3BucketName": LOG_BUCKET,
            "S3KeyPrefix": KEY_PREFIX,
            "IsMultiRegionTrail": false,
            "IncludeGlobalServiceEvents": false,
        }),
    );
    let trail_arn = created["TrailARN"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateTrail must report a TrailARN, got {created}"))
        .to_string();
    apply_selectors(started, "the set the trail starts with", &trail_arn, selectors);
    cloudtrail(started, "StartLogging", &json!({"Name": trail_arn}));
    let status = cloudtrail(started, "GetTrailStatus", &json!({"Name": trail_arn}));
    assert_eq!(
        status["IsLogging"],
        json!(true),
        "the trail must report it is logging, got {status}; the log:\n{}",
        started.log()
    );
    trail_arn
}

/// Publish one event onto the bus `bus` names, which is one call on that bus's CONTENTS.
fn publish(started: &Started, bus: &str) {
    events(
        started,
        "PutEvents",
        &json!({"Entries": [{
            "Source": EVENT_SOURCE_NAME,
            "DetailType": EVENT_DETAIL_TYPE,
            "Detail": EVENT_DETAIL,
            "EventBusName": bus,
        }]}),
    );
}

/// Every object key the log bucket holds under the trail's whole delivery area, as Amazon S3's
/// own list reports them.
fn delivered_keys(started: &Started) -> Vec<String> {
    let prefix = format!("{KEY_PREFIX}/{LOG_FILE_ROOT_SEGMENT}/");
    let (status, text) = started.call(
        "s3",
        "GET",
        &format!("/{LOG_BUCKET}?list-type=2&prefix={prefix}"),
        &[],
        Vec::new(),
    );
    assert_eq!(
        status, 200,
        "ListObjectsV2({LOG_BUCKET:?}, {prefix:?}) must succeed, got {status} with {text}"
    );
    let mut keys = elements(&text, "Key");
    keys.sort();
    keys
}

/// Look under the trail's delivery area until it holds at least `wanted` objects, or
/// [`SETTLE_DEADLINE`] has passed — the CONDITION is what is waited for, and the deadline only
/// bounds a wait that will never be satisfied.
fn settled(started: &Started, wanted: usize) -> Vec<String> {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let keys = delivered_keys(started);
        if keys.len() >= wanted || Instant::now() >= deadline {
            return keys;
        }
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// Assert the trail's area holds exactly `wanted` log files of its own, waiting for them to
/// arrive and then looking again to be sure the set in force admits nothing more.
fn assert_delivered(started: &Started, case: &str, wanted: usize) -> usize {
    let keys = settled(started, wanted);
    assert_eq!(
        keys.len(),
        wanted,
        "case {case:?}: expected {wanted} delivered log file(s), got {keys:?}; the log:\n{}",
        started.log()
    );
    for _ in 0..ABSENCE_LOOKS {
        let again = delivered_keys(started);
        assert_eq!(
            again.len(),
            wanted,
            "case {case:?}: expected the set in force to admit {wanted} log file(s) and no \
             more, got {again:?}; the log:\n{}",
            started.log()
        );
    }
    for key in &keys {
        assert_log_file_key(case, key);
    }
    keys.len()
}

/// Assert `key` is a log-file key of this trail: the documented layout down to the DAY, and a
/// file name carrying the account, the service and the Region.
fn assert_log_file_key(case: &str, key: &str) {
    let area = format!(
        "{KEY_PREFIX}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/{LOG_FILE_SERVICE_SEGMENT}/{REGION}/"
    );
    let Some(rest) = key.strip_prefix(&area) else {
        panic!("case {case:?}: expected a key under {area:?}, got {key:?}");
    };
    let (day, name) = rest
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: expected a day folder in {rest:?}"));
    let parts: Vec<&str> = day.split('/').collect();
    let dated = parts.len() == 3
        && parts[0].len() == 4
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts
            .iter()
            .all(|part| part.chars().all(|digit| digit.is_ascii_digit()));
    assert!(
        dated,
        "case {case:?}: expected the YYYY/MM/DD of the records, got {day:?} in {key:?}"
    );
    let expected_name = format!("{ACCOUNT}_{LOG_FILE_SERVICE_SEGMENT}_{REGION}_");
    assert!(
        name.starts_with(&expected_name) && name.ends_with(LOG_FILE_SUFFIX),
        "case {case:?}: expected a file named {expected_name}<minute>_<unique>\
         {LOG_FILE_SUFFIX}, got {name:?}"
    );
}

/// RULE: the selectors a trail carries decide every LATER call, so a set applied to a trail
/// that is already logging takes effect for the calls served after it and for no call served
/// before it — a bus the widened set names is delivered from then on, and one the narrowed set
/// drops is delivered no longer.
#[test]
fn a_replaced_event_selector_decides_the_publications_served_after_it() {
    let started = Started::start();
    create_bucket(&started, LOG_BUCKET);
    grant_delivery(&started, LOG_BUCKET);
    let named = event_bus(&started, NAMED_BUS);
    let added = event_bus(&started, ADDED_BUS);

    // The trail starts logging with a set naming ONE of the two buses.
    let trail_arn = logging_trail(&started, &bus_selector(&[&named]));

    // Under that set: the named bus's publication is delivered and the other bus's is not.
    let case = "the set the trail started with";
    publish(&started, NAMED_BUS);
    publish(&started, ADDED_BUS);
    let delivered = assert_delivered(&started, case, 1);

    // WIDENED, on the trail that is already logging: the bus the new set adds is delivered from
    // now on, and the bus it still names goes on being delivered.
    let case = "widened by one more ARN";
    apply_selectors(&started, case, &trail_arn, &bus_selector(&[&named, &added]));
    publish(&started, ADDED_BUS);
    publish(&started, NAMED_BUS);
    let delivered = assert_delivered(&started, case, delivered + 2);

    // Every publication of a CONCURRENT round is one more delivery too: the set in force is
    // read per call, not once per client.
    let case = "a concurrent round under the widened set";
    std::thread::scope(|scope| {
        for _ in 0..CONCURRENT_CALLERS {
            scope.spawn(|| {
                for _ in 0..CONCURRENT_ROUNDS {
                    publish(&started, ADDED_BUS);
                }
            });
        }
    });
    let delivered = assert_delivered(
        &started,
        case,
        delivered + CONCURRENT_CALLERS * CONCURRENT_ROUNDS,
    );

    // NARROWED back to the first bus: what the new set no longer names is delivered no longer,
    // while the bus it kept still is.
    let case = "narrowed back to the first ARN";
    apply_selectors(&started, case, &trail_arn, &bus_selector(&[&named]));
    publish(&started, ADDED_BUS);
    publish(&started, ADDED_BUS);
    publish(&started, NAMED_BUS);
    assert_delivered(&started, case, delivered + 1);
}
