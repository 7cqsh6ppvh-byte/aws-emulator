// SPDX-License-Identifier: CC0-1.0

//! What a logging trail delivers for S3 OBJECT calls on the emulator a customer STARTS — the
//! binary, on its own port, with request authentication on, reached over TLS with SigV4-signed
//! calls — when the client is configured for a Region OTHER than the partition's leader.
//!
//! RULE: a trail delivers one log file per call on the contents of an object that one of its
//! advanced event selectors admits, under the documented key layout beneath its own
//! `S3KeyPrefix`, in whichever Region the account's client is configured for — the Region every
//! one of those calls is signed for, which is the Region the trail is homed in and the Region
//! its files land under.
//!
//! Its sibling [`crate::cloudtrail_s3_arn_prefix_exclusion_on_a_started_emulator`] pins the same
//! delivery, and the `NotStartsWith` exclusion on it, on the started binary in the leader Region;
//! this suite is the one that pins it for a client that is NOT in that Region. The two differ in
//! exactly one way, which is why they are separate suites: every fallback this emulator takes
//! when something cannot be read off a request lands on the leader Region, so a Region that is
//! not it is where a reading taken from the wrong place stops matching the trail it must reach.
//!
//! What a delivered FILE is (a gzip stream whose JSON holds its records under `Records`) and what
//! each RECORD carries are pinned where the gzip reader lives: the CloudTrail crate's own
//! `tests/all/trail_log_file_delivery_of_s3_object_data_events.rs`. Here a delivered file is
//! asserted by its key layout, which is what carries the Region.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::elements;

/// The Region this suite's client is configured for: one that is NOT the partition's leader, so
/// a Region read off the wrong place does not happen to be this one.
const REGION: &str = "us-west-2";

/// The account every generated emulator presents, which owns the buckets and the trail and names
/// every delivered log file's prefix.
const ACCOUNT: &str = "000000000000";

/// The bucket the trail delivers into, and the bucket whose objects the calls act on.
const LOG_BUCKET: &str = "s3-other-region-trail-logs";
const DATA_BUCKET: &str = "s3-other-region-subject";

/// The key prefix the trail delivers under, and the trail itself.
const KEY_PREFIX: &str = "obs";
const TRAIL: &str = "s3-other-region-trail";

/// CloudTrail's `X-Amz-Target` prefix and the `awsJson1_1` content type it speaks.
const CLOUDTRAIL_TARGET_PREFIX: &str = "CloudTrail_20131101.";
const JSON_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// The `eventCategory` an advanced event selector pins a data event by, and the type an object is
/// named by in a selector's `resources.type` field.
const DATA_CATEGORY: &str = "Data";
const OBJECT_RESOURCE_TYPE: &str = "AWS::S3::Object";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// How long a delivery is waited for, and how often it is looked for. The wait is on a CONDITION
/// and the span is generous, so a loaded host spends none of it; what it bounds is a delivery
/// that never comes.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// One CloudTrail call, signed for this suite's Region, that has to be served.
fn cloudtrail(started: &Started, operation: &str, body: &Value) -> Value {
    let (status, text) = started.rpc_in_region(
        REGION,
        "cloudtrail",
        &format!("{CLOUDTRAIL_TARGET_PREFIX}{operation}"),
        JSON_CONTENT_TYPE,
        body,
    );
    assert_eq!(
        status,
        200,
        "CloudTrail {operation} must answer 200, got {status} with {text}; the log:\n{}",
        started.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One S3 call signed for this suite's Region.
fn s3(started: &Started, method: &str, path: &str, body: Vec<u8>) -> (u16, String) {
    started.call_in_region(
        REGION,
        "s3",
        method,
        path,
        &[("content-type", "application/octet-stream")],
        body,
    )
}

/// Create `named` in this suite's Region, as a client configured for it does: with the location
/// constraint that names the Region, which every Region but the leader's requires.
fn create_bucket(started: &Started, named: &str) {
    let configuration = format!(
        "<CreateBucketConfiguration><LocationConstraint>{REGION}\
         </LocationConstraint></CreateBucketConfiguration>"
    );
    let (status, text) = s3(
        started,
        "PUT",
        &format!("/{named}"),
        configuration.into_bytes(),
    );
    assert_eq!(
        status, 200,
        "CreateBucket({named:?}) in {REGION} must succeed, got {status} with {text}"
    );
}

/// Attach the policy CloudTrail's own documentation states for a log bucket: the ACL check on the
/// bucket, and the object write under the trail's own delivery area.
fn grant_delivery(started: &Started, named: &str, key_prefix: &str) {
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
                    "arn:aws:s3:::{named}/{key_prefix}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/*"
                ),
                "Condition": {"StringEquals": {"s3:x-amz-acl": "bucket-owner-full-control"}},
            },
        ],
    })
    .to_string();
    let (status, text) = s3(
        started,
        "PUT",
        &format!("/{named}?policy"),
        document.into_bytes(),
    );
    assert!(
        (200..300).contains(&status),
        "PutBucketPolicy({named:?}) must succeed, got {status} with {text}"
    );
}

/// Every object key the log bucket holds under the trail's whole delivery area, as Amazon S3's
/// own list reports them.
fn delivered_keys(started: &Started) -> Vec<String> {
    let prefix = format!("{KEY_PREFIX}/{LOG_FILE_ROOT_SEGMENT}/");
    let (status, text) = s3(
        started,
        "GET",
        &format!("/{LOG_BUCKET}?list-type=2&prefix={prefix}"),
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

#[test]
fn a_trail_of_a_client_outside_the_leader_region_delivers_its_object_data_events() {
    let started = Started::start();
    create_bucket(&started, LOG_BUCKET);
    grant_delivery(&started, LOG_BUCKET, KEY_PREFIX);
    create_bucket(&started, DATA_BUCKET);

    let created = cloudtrail(
        &started,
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
    let selectors = json!([{
        "Name": "objects-in-the-subject-bucket",
        "FieldSelectors": [
            {"Field": "eventCategory", "Equals": [DATA_CATEGORY]},
            {"Field": "resources.type", "Equals": [OBJECT_RESOURCE_TYPE]},
            {"Field": "resources.ARN", "StartsWith": [format!("arn:aws:s3:::{DATA_BUCKET}/")]},
        ],
    }]);
    cloudtrail(
        &started,
        "PutEventSelectors",
        &json!({"TrailName": trail_arn, "AdvancedEventSelectors": selectors}),
    );
    cloudtrail(&started, "StartLogging", &json!({"Name": trail_arn}));
    let status = cloudtrail(&started, "GetTrailStatus", &json!({"Name": trail_arn}));
    assert_eq!(
        status["IsLogging"],
        json!(true),
        "the trail must report it is logging, got {status}; the log:\n{}",
        started.log()
    );

    // One round of object calls the selector admits: a write and the read of what it wrote.
    let key = "reports/held.csv";
    for (case, method, body) in [
        ("a write inside the ARN scope", "PUT", b"ledger".to_vec()),
        ("a read inside the ARN scope", "GET", Vec::new()),
    ] {
        let (status, text) = s3(&started, method, &format!("/{DATA_BUCKET}/{key}"), body);
        assert_eq!(
            status, 200,
            "case {case:?}: {method} {key:?} must be served, got {status} with {text}"
        );
    }

    let delivered = settled(&started, 2);
    assert_eq!(
        delivered.len(),
        2,
        "case {REGION:?}: expected one delivered file per object call under {KEY_PREFIX:?}, got \
         {delivered:?}; the log:\n{}",
        started.log()
    );
    let area = format!(
        "{KEY_PREFIX}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/{LOG_FILE_SERVICE_SEGMENT}/{REGION}/"
    );
    for key in &delivered {
        let Some(rest) = key.strip_prefix(&area) else {
            panic!("case {REGION:?}: expected a key under {area:?}, got {key:?}");
        };
        let (day, name) = rest
            .rsplit_once('/')
            .unwrap_or_else(|| panic!("case {REGION:?}: expected a day folder in {rest:?}"));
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
            "case {REGION:?}: expected the YYYY/MM/DD of the records, got {day:?} in {key:?}"
        );
        let expected_name = format!("{ACCOUNT}_{LOG_FILE_SERVICE_SEGMENT}_{REGION}_");
        assert!(
            name.starts_with(&expected_name) && name.ends_with(LOG_FILE_SUFFIX),
            "case {REGION:?}: expected a file named {expected_name}<minute>_<unique>\
             {LOG_FILE_SUFFIX}, got {name:?}"
        );
    }
}
