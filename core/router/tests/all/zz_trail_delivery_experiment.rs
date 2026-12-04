// SPDX-License-Identifier: CC0-1.0

//! What a LOGGING trail delivers for the calls of an account on the emulator a customer
//! STARTS: the binary, on its own port, with request authentication on, reached over TLS with
//! SigV4-signed calls.
//!
//! RULE: while a trail is logging, EVERY management call the account serves that its selectors
//! admit is delivered into that trail's bucket as a log file of its own — not just the first
//! one — each under the documented key layout
//! (`AWSLogs/<account>/CloudTrail/<region>/YYYY/MM/DD/<account>_CloudTrail_<region>_<minute>_<unique>.json.gz`),
//! each readable back by a consumer of the bucket as the gzip stream it is, and the trail
//! reports the delivery it last made. A reader of the bucket is what makes a trail observable
//! at all, so the rule has to hold on the emulator as it is STARTED and not only on a router a
//! test assembles in its own process.
//!
//! The rows are the ROUNDS of one served call each: a delivery is per call, so what the rule
//! generalises over is how many calls the account serves — one, and then each further one —
//! and the count of delivered files has to keep up with them. The delivery area is read with
//! Amazon S3's own listing, and each file is fetched with its own `GetObject`, so a file counts
//! only if the object store answers with it; `core/router/Cargo.toml` is a pinned path in this
//! repository, so this test crate can take no decompressor and the gzip framing is asserted by
//! the stream's own first bytes (the records inside are pinned where a gunzip reader lives:
//! the CloudTrail crate's own `tests/all/record_source_address.rs` and its neighbours).
//!
//! The started binary is driven through the harness this test crate publishes for exactly that
//! ([`crate::cfn_deployed_pipeline_on_a_started_emulator::Started`]), so how the emulator is
//! started, trusted and signed for is stated once for every suite that starts it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::elements;

/// The account every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`), which owns
/// the bucket and the trail and names every delivered log file's prefix.
const ACCOUNT: &str = "000000000000";

/// The log bucket, and the trail delivering into it at the bucket's own root — the trail a
/// client creates when it states no `S3KeyPrefix`.
const BUCKET: &str = "trail-delivery-of-every-served-call";
const TRAIL: &str = "trail-delivery-of-every-served-call";

/// The `X-Amz-Target` prefix of each service called below, and the `awsJson1_1` content type
/// both speak.
const CLOUDTRAIL_TARGET_PREFIX: &str = "CloudTrail_20131101.";
const IDENTITY_TARGET_PREFIX: &str = "AWSCognitoIdentityService.";
const JSON_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The first two bytes of a gzip stream, which is what a delivered log file is.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// How many calls are served, one per round, after the trail is logging.
const ROUNDS: usize = 5;

/// How long a delivery is waited for, and how often it is looked for. The wait is on a
/// CONDITION and the span is generous, so a loaded host spends none of it; what it bounds is a
/// delivery that never comes.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// One signed `awsJson1_1` call that has to be served.
fn served(started: &Started, signing_name: &str, target: &str, body: &Value) -> Value {
    let (status, text) = started.rpc(signing_name, target, JSON_CONTENT_TYPE, body);
    assert_eq!(
        status,
        200,
        "{target} must answer 200, got {status} with {text}; the log:\n{}",
        started.log()
    );
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

/// One Amazon S3 call that has to be served, as its body text.
fn s3(started: &Started, method: &str, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> String {
    let (status, text) = started.call("s3", method, path, headers, body);
    assert!(
        (200..300).contains(&status),
        "s3 {method} {path} must succeed, got {status} with {text}; the log:\n{}",
        started.log()
    );
    text
}

/// The whole delivery area of the trail: where a consumer of the bucket looks for the files of
/// this Region's calls.
fn delivery_area() -> String {
    format!("{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/{LOG_FILE_SERVICE_SEGMENT}/{REGION}/")
}

/// Every object key the bucket holds under that area, as Amazon S3's own listing reports them.
fn delivered_keys(started: &Started) -> Vec<String> {
    let listed = s3(
        started,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix={}", delivery_area()),
        &[],
        Vec::new(),
    );
    let mut keys = elements(&listed, "Key");
    keys.sort();
    keys
}

/// Look under the area until it holds at least `wanted` objects, or [`SETTLE_DEADLINE`] has
/// passed — the CONDITION is what is waited for, and the deadline only bounds a wait that will
/// never be satisfied.
fn delivered(started: &Started, wanted: usize) -> Vec<String> {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let keys = delivered_keys(started);
        if keys.len() >= wanted || Instant::now() >= deadline {
            return keys;
        }
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// The log bucket, with the policy CloudTrail's own documentation states for a trail's
/// destination: the ACL check on the bucket, and the object write under the account's own log
/// prefix with the bucket-owner-full-control condition.
fn log_bucket(started: &Started) {
    s3(
        started,
        "PUT",
        &format!("/{BUCKET}"),
        &[("content-type", "application/xml")],
        Vec::new(),
    );
    let trail_arn = format!("arn:aws:cloudtrail:{REGION}:{ACCOUNT}:trail/{TRAIL}");
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "AWSCloudTrailAclCheck",
                "Effect": "Allow",
                "Principal": { "Service": "cloudtrail.amazonaws.com" },
                "Action": "s3:GetBucketAcl",
                "Resource": format!("arn:aws:s3:::{BUCKET}"),
                "Condition": { "StringEquals": { "aws:SourceArn": &trail_arn } },
            },
            {
                "Sid": "AWSCloudTrailWrite",
                "Effect": "Allow",
                "Principal": { "Service": "cloudtrail.amazonaws.com" },
                "Action": "s3:PutObject",
                "Resource": format!("arn:aws:s3:::{BUCKET}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/*"),
                "Condition": {
                    "StringEquals": {
                        "s3:x-amz-acl": "bucket-owner-full-control",
                        "aws:SourceArn": &trail_arn,
                    },
                },
            },
        ],
    })
    .to_string();
    s3(
        started,
        "PUT",
        &format!("/{BUCKET}?policy"),
        &[("content-type", "application/json")],
        policy.into_bytes(),
    );
}

/// Assert `key` is a log-file key of the trail: the documented layout down to the DAY, and a
/// file name carrying the account, the service and the Region.
fn assert_log_file_key(case: &str, key: &str) {
    let area = delivery_area();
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

#[test]
fn a_logging_trail_delivers_a_log_file_for_every_call_it_logs() {
    let started = Started::start();
    log_bucket(&started);

    // The trail: no key prefix at all, and the selectors a create gives it — "trails created
    // without specific event selectors will be configured to log all read and write management
    // events, and no data events".
    let created = served(
        &started,
        "cloudtrail",
        &format!("{CLOUDTRAIL_TARGET_PREFIX}CreateTrail"),
        &json!({
            "Name": TRAIL,
            "S3BucketName": BUCKET,
            "IsMultiRegionTrail": false,
            "IncludeGlobalServiceEvents": false,
        }),
    );
    let trail_arn = created["TrailARN"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateTrail must report a TrailARN, got {created}"))
        .to_string();
    served(
        &started,
        "cloudtrail",
        &format!("{CLOUDTRAIL_TARGET_PREFIX}StartLogging"),
        &json!({ "Name": &trail_arn }),
    );
    let status = served(
        &started,
        "cloudtrail",
        &format!("{CLOUDTRAIL_TARGET_PREFIX}GetTrailStatus"),
        &json!({ "Name": &trail_arn }),
    );
    assert_eq!(
        status["IsLogging"],
        json!(true),
        "the trail must report it is logging, got {status}; the log:\n{}",
        started.log()
    );

    // The resource the served calls address, created after the trail started logging.
    let pool = served(
        &started,
        "cognito-identity",
        &format!("{IDENTITY_TARGET_PREFIX}CreateIdentityPool"),
        &json!({
            "IdentityPoolName": "every-served-call-pool",
            "AllowUnauthenticatedIdentities": false,
        }),
    );
    let pool_id = pool["IdentityPoolId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateIdentityPool must report an id, got {pool}"))
        .to_string();
    let pool_arn = format!("arn:aws:cognito-identity:{REGION}:{ACCOUNT}:identitypool/{pool_id}");

    // One management call per round, each of which has to add a delivered file: the count of
    // files under the area is at least the number of rounds served so far, so a pipeline that
    // delivered only the first call fails on the second round.
    for round in 1..=ROUNDS {
        served(
            &started,
            "cognito-identity",
            &format!("{IDENTITY_TARGET_PREFIX}TagResource"),
            &json!({
                "ResourceArn": &pool_arn,
                "Tags": { "round": format!("{round}") },
            }),
        );
        let keys = delivered(&started, round);
        assert!(
            keys.len() >= round,
            "case \"round {round} of {ROUNDS}\": expected at least {round} delivered log \
             file(s) under {:?}, got {} ({keys:?}); the log:\n{}",
            delivery_area(),
            keys.len(),
            started.log()
        );
        for key in &keys {
            assert_log_file_key(&format!("round {round} of {ROUNDS}"), key);
        }
    }

    // Each delivered file reads back as the gzip stream it is, which is what a consumer of the
    // bucket fetches and decompresses.
    for key in delivered_keys(&started) {
        let (status, body) =
            started.call_bytes_in_region(REGION, "s3", "GET", &format!("/{BUCKET}/{key}"), &[], Vec::new());
        assert_eq!(
            status, 200,
            "case \"reading a delivered file\": {key} must be readable, got {status}"
        );
        assert_eq!(
            body.iter().take(GZIP_MAGIC.len()).copied().collect::<Vec<u8>>(),
            GZIP_MAGIC.to_vec(),
            "case \"reading a delivered file\": {key} must be a gzip stream, got {} byte(s) \
             starting {:?}",
            body.len(),
            body.iter().take(GZIP_MAGIC.len()).collect::<Vec<_>>()
        );
    }

    // A trail that has delivered reports when it last did, and reports no delivery error.
    let status = served(
        &started,
        "cloudtrail",
        &format!("{CLOUDTRAIL_TARGET_PREFIX}GetTrailStatus"),
        &json!({ "Name": &trail_arn }),
    );
    assert!(
        status["LatestDeliveryTime"].is_number(),
        "case \"a trail that has delivered\": expected a LatestDeliveryTime, got {status}"
    );
    assert_eq!(
        status.get("LatestDeliveryError"),
        None,
        "case \"a trail that has delivered\": expected no delivery error, got {status}"
    );
}
