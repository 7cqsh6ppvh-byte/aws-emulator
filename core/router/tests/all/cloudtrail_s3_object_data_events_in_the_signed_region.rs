// SPDX-License-Identifier: CC0-1.0

//! What two trails of one account deliver for the same S3 OBJECT calls, in WHICHEVER Region the
//! calls are signed for.
//!
//! RULE: a trail delivers one log file per call on the contents of an object that one of its
//! advanced event selectors admits, into its own bucket under
//! `<key-prefix>/AWSLogs/<account>/CloudTrail/<region>/YYYY/MM/DD/`, where `<region>` is the
//! Region the recorded call was served in — the Region a single-Region trail is homed in is the
//! Region its calls are signed for, so the delivery follows the signed Region rather than any
//! one Region's name. A NEGATIVE operator stated on the same field selector as the positive one
//! it narrows withholds exactly what it matches and keeps everything else.
//!
//! The rows differ along the REGION the whole configuration is signed for, which is what this
//! suite adds to its siblings: `cloudtrail_s3_object_data_event_delivery` spans the operations,
//! the outcomes and the principals in one Region, and
//! `cloudtrail_s3_arn_prefix_exclusion_on_a_started_emulator` spans the same exclusion on the
//! started binary. A client configured for another Region reaches the same emulator, so a
//! delivery that holds only in the partition's leader Region is a failure this suite reports.
//!
//! Four services are not needed here: Amazon S3 serves the object calls and holds the log
//! bucket, and CloudTrail holds the trails whose selectors decide the delivery. Both are mounted
//! on ONE engine, exactly as `core/router/src/lib.rs` mounts them.
//!
//! What a delivered FILE carries (the gzip framing, each record's fields) is pinned where the
//! gzip reader lives — the CloudTrail crate's own
//! `tests/all/trail_log_file_delivery_of_s3_object_data_events.rs`; here a delivered file is
//! asserted by its key layout and by WHICH trail's prefix it arrived under, which is what the
//! selector decides.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::elements;

/// The account every generated emulator presents, which owns the buckets and the trails and
/// names every delivered log file's prefix.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The access key id every call below carries. A key no session and no IAM user holds speaks for
/// the account itself.
const ACCOUNT_KEY: &str = "AKIDTEST";

/// CloudTrail's `X-Amz-Target` prefix and the `awsJson1_1` content type it speaks.
const CLOUDTRAIL_TARGET_PREFIX: &str = "CloudTrail_20131101.";
const JSON_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// The `eventCategory` an advanced event selector pins a data event by, and the type an object is
/// named by in a record's `resources` and in a selector's `resources.type` field.
const DATA_CATEGORY: &str = "Data";
const OBJECT_RESOURCE_TYPE: &str = "AWS::S3::Object";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The key prefix each trail delivers under: the one whose selector carries the exclusion, and
/// the one whose selector carries only the positive narrowing.
const EXCLUDING_PREFIX: &str = "excl";
const CONTROL_PREFIX: &str = "ctrl";

/// The key prefix of the data bucket the excluding trail's selector leaves out, and the one its
/// positive operand admits.
const EXCLUDED_KEY_PREFIX: &str = "excluded/";
const INCLUDED_KEY_PREFIX: &str = "included/";

/// The Region whose endpoint takes a `CreateBucket` with no location constraint: "if you don't
/// specify a Region, the bucket is created in the US East (N. Virginia) Region" — so every other
/// Region's create carries the constraint a client's SDK puts there.
const CONSTRAINT_FREE_REGION: &str = "us-east-1";

/// How often, and how many times at most, a poll looks for a log file the delivery writes while
/// the call is being served. One look is normally enough; the loop is what keeps a loaded host
/// waiting rather than failing.
const LOOK: Duration = Duration::from_millis(50);
const LOOKS: usize = 400;

/// One answer as its caller reads it.
struct Answered {
    status: u16,
    bytes: Bytes,
    text: String,
}

/// CloudTrail and Amazon S3 over ONE shared engine.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signing is not the subject here, so the signatures are not verified; the credential scope
    // is still carried, because it is what names the Region and the caller.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name` and `region` — the scope
/// is what names the Region a call is served in.
fn authorization(signing_name: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20260101/{region}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=not-verified"
    )
}

/// Dispatch one request signed for `region` and read back its status and body.
#[allow(clippy::too_many_arguments)]
async fn dispatch(
    router: &MultiServiceRouter,
    region: &str,
    signing_name: &str,
    method: &str,
    path: &str,
    content_type: &str,
    target: Option<&str>,
    body: Vec<u8>,
) -> Answered {
    dispatch_with(
        router,
        region,
        signing_name,
        method,
        path,
        content_type,
        target,
        &[],
        body,
    )
    .await
}

/// The same dispatch carrying `extra` headers as well — what a client's own SDK puts on a
/// request beside the headers every call carries, the transfer framing of an upload among them.
#[allow(clippy::too_many_arguments)]
async fn dispatch_with(
    router: &MultiServiceRouter,
    region: &str,
    signing_name: &str,
    method: &str,
    path: &str,
    content_type: &str,
    target: Option<&str>,
    extra: &[(&str, &str)],
    body: Vec<u8>,
) -> Answered {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("{signing_name}.{region}.amazonaws.com"))
        .header("content-type", content_type)
        .header("authorization", authorization(signing_name, region));
    if let Some(target) = target {
        builder = builder.header("x-amz-target", target);
    }
    for (name, value) in extra {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let text = String::from_utf8_lossy(&bytes).to_string();
    Answered {
        status,
        bytes,
        text,
    }
}

/// One S3 call on the path-style address, signed for `region`.
async fn s3(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    path: &str,
    body: Vec<u8>,
) -> Answered {
    dispatch(
        router,
        region,
        "s3",
        method,
        path,
        "application/octet-stream",
        None,
        body,
    )
    .await
}

/// One CloudTrail `awsJson1_1` call that has to be served, as its parsed answer.
async fn cloudtrail(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let target = format!("{CLOUDTRAIL_TARGET_PREFIX}{operation}");
    let answered = dispatch(
        router,
        region,
        "cloudtrail",
        "POST",
        "/",
        JSON_CONTENT_TYPE,
        Some(&target),
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case {region:?}: CloudTrail {operation} must be served, got {} with {}",
        answered.status, answered.text
    );
    serde_json::from_slice(&answered.bytes).unwrap_or(Value::Null)
}

/// Create `named` in `region`, as a client configured for that Region does: with the location
/// constraint every Region but [`CONSTRAINT_FREE_REGION`] requires.
async fn create_bucket(router: &MultiServiceRouter, region: &str, named: &str) {
    let body = if region == CONSTRAINT_FREE_REGION {
        Vec::new()
    } else {
        format!(
            "<CreateBucketConfiguration><LocationConstraint>{region}\
             </LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes()
    };
    let created = s3(router, region, "PUT", &format!("/{named}"), body).await;
    assert_eq!(
        created.status, 200,
        "case {region:?}: CreateBucket({named:?}) must be served, got {} with {}",
        created.status, created.text
    );
}

/// Attach the policy CloudTrail's own documentation states for a log bucket, written once per key
/// prefix: the ACL check on the bucket, and the object write under each prefix's own delivery
/// area — `<key-prefix>/AWSLogs/<account>/*`, which is exactly the area the delivery writes into.
async fn grant_delivery(
    router: &MultiServiceRouter,
    region: &str,
    named: &str,
    key_prefixes: &[&str],
) {
    let mut statements = vec![json!({
        "Sid": "AWSCloudTrailAclCheck",
        "Effect": "Allow",
        "Principal": {"Service": "cloudtrail.amazonaws.com"},
        "Action": "s3:GetBucketAcl",
        "Resource": format!("arn:aws:s3:::{named}"),
    })];
    for key_prefix in key_prefixes {
        statements.push(json!({
            "Sid": format!("AWSCloudTrailWrite-{key_prefix}"),
            "Effect": "Allow",
            "Principal": {"Service": "cloudtrail.amazonaws.com"},
            "Action": "s3:PutObject",
            "Resource": format!(
                "arn:aws:s3:::{named}/{key_prefix}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/*"
            ),
            "Condition": {"StringEquals": {"s3:x-amz-acl": "bucket-owner-full-control"}},
        }));
    }
    let document = json!({"Version": "2012-10-17", "Statement": statements}).to_string();
    let policied = s3(
        router,
        region,
        "PUT",
        &format!("/{named}?policy"),
        document.into_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&policied.status),
        "case {region:?}: PutBucketPolicy({named:?}) must be served, got {} with {}",
        policied.status,
        policied.text
    );
}

/// The advanced event selector that admits the object data events of `data_bucket`, with
/// `excluded` — an ARN prefix of that same bucket — stated as `NotStartsWith` on the SAME
/// `resources.ARN` field selector as the positive narrowing, when there is one.
fn object_selector(name: &str, data_bucket: &str, excluded: Option<&str>) -> Value {
    let mut arn_statement = json!({
        "Field": "resources.ARN",
        "StartsWith": [format!("arn:aws:s3:::{data_bucket}/")],
    });
    if let Some(excluded) = excluded {
        arn_statement["NotStartsWith"] = json!([format!("arn:aws:s3:::{data_bucket}/{excluded}")]);
    }
    json!([{
        "Name": name,
        "FieldSelectors": [
            {"Field": "eventCategory", "Equals": [DATA_CATEGORY]},
            {"Field": "resources.type", "Equals": [OBJECT_RESOURCE_TYPE]},
            arn_statement,
        ],
    }])
}

/// Point a trail at `log_bucket` under `key_prefix`, install `selectors` on it addressed by the
/// ARN its create answered, read them back and start it logging — the five calls a client
/// installs such a configuration with, every one of them signed for `region`.
async fn logging_trail(
    router: &MultiServiceRouter,
    region: &str,
    trail: &str,
    log_bucket: &str,
    key_prefix: &str,
    selectors: &Value,
) {
    let created = cloudtrail(
        router,
        region,
        "CreateTrail",
        &json!({
            "Name": trail,
            "S3BucketName": log_bucket,
            "S3KeyPrefix": key_prefix,
            "IsMultiRegionTrail": false,
            "IncludeGlobalServiceEvents": false,
        }),
    )
    .await;
    let trail_arn = created["TrailARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {region:?}: CreateTrail must answer a TrailARN, got {created}"))
        .to_string();
    cloudtrail(
        router,
        region,
        "PutEventSelectors",
        &json!({"TrailName": trail_arn, "AdvancedEventSelectors": selectors}),
    )
    .await;
    let read = cloudtrail(
        router,
        region,
        "GetEventSelectors",
        &json!({"TrailName": trail_arn}),
    )
    .await;
    assert_eq!(
        read.get("AdvancedEventSelectors"),
        Some(selectors),
        "case {region:?}: trail {trail:?} must read its selectors back as submitted, got {read}"
    );
    cloudtrail(router, region, "StartLogging", &json!({"Name": trail_arn})).await;
    let status = cloudtrail(
        router,
        region,
        "GetTrailStatus",
        &json!({"Name": trail_arn}),
    )
    .await;
    assert_eq!(
        status.get("IsLogging"),
        Some(&json!(true)),
        "case {region:?}: trail {trail:?} must report itself logging, got {status}"
    );
}

/// The whole delivery area of a trail created with `key_prefix`, which is where a consumer of
/// that trail looks for its files.
fn delivery_prefix(key_prefix: &str) -> String {
    format!("{key_prefix}/{LOG_FILE_ROOT_SEGMENT}/")
}

/// Every object key `named` holds under `prefix`, as Amazon S3's own `ListObjectsV2` reports
/// them.
async fn keys_under(
    router: &MultiServiceRouter,
    region: &str,
    named: &str,
    prefix: &str,
) -> BTreeSet<String> {
    let listed = s3(
        router,
        region,
        "GET",
        &format!("/{named}?list-type=2&prefix={prefix}"),
        Vec::new(),
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {region:?}: listing {named}/{prefix} must be served, got {} with {}",
        listed.status, listed.text
    );
    elements(&listed.text, "Key").into_iter().collect()
}

/// The keys a trail has delivered once its area holds at least `want` of them, or whatever it
/// holds when the looks run out — so a loaded host waits rather than failing, and a reading that
/// expects no further file reads the one count there is.
async fn delivered_at_least(
    router: &MultiServiceRouter,
    region: &str,
    named: &str,
    prefix: &str,
    want: usize,
) -> BTreeSet<String> {
    let mut keys = keys_under(router, region, named, prefix).await;
    for _ in 0..LOOKS {
        if keys.len() >= want {
            break;
        }
        tokio::time::sleep(LOOK).await;
        keys = keys_under(router, region, named, prefix).await;
    }
    keys
}

/// Assert `key` is laid out the way a CloudTrail log file of a trail under `key_prefix` is, with
/// `region` as the Region segment and in the file's own name.
fn assert_log_file_key(case: &str, region: &str, key_prefix: &str, key: &str) {
    let area = format!(
        "{key_prefix}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/{LOG_FILE_SERVICE_SEGMENT}/{region}/"
    );
    let Some(rest) = key.strip_prefix(&area) else {
        panic!("case {case:?}: expected a key under {area:?}, got {key:?}");
    };
    let segments: Vec<&str> = rest.split('/').collect();
    assert_eq!(
        segments.len(),
        4,
        "case {case:?}: expected <year>/<month>/<day>/<file> under {area:?}, got {key:?}"
    );
    for (index, width) in [(0_usize, 4_usize), (1, 2), (2, 2)] {
        let segment = segments[index];
        assert!(
            segment.len() == width && segment.chars().all(|digit| digit.is_ascii_digit()),
            "case {case:?}: expected a {width}-digit date segment, got {segment:?} in {key:?}"
        );
    }
    let file = segments[3];
    let expected_start = format!("{ACCOUNT}_{LOG_FILE_SERVICE_SEGMENT}_{region}_");
    assert!(
        file.starts_with(&expected_start) && file.ends_with(LOG_FILE_SUFFIX),
        "case {case:?}: expected a file named {expected_start}<minute>_<unique>\
         {LOG_FILE_SUFFIX}, got {file:?}"
    );
}

/// How many callers write at once, and how many objects each one writes, in the busy-account
/// reading below: enough concurrent requests for the emulator's own runtime to serve them on
/// several threads, and few enough that one test is quick.
const BUSY_CALLERS: usize = 6;
const BUSY_WRITES_PER_CALLER: usize = 10;

/// RULE: every call a trail's selector admits is delivered, whatever else the account is doing
/// at the same time — concurrent object callers, and another trail of the account being stopped
/// and started while they run (which is what recomputes the delivery projection).
///
/// A trail that reports itself logging and delivers nothing is the defect this reading is
/// against: the projection the delivery decides on is rebuilt by every trail-changing call, so a
/// rebuild racing the calls it must not affect is exactly what makes a logging trail silently
/// stop delivering.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_admitted_object_call_is_delivered_while_the_account_is_busy() {
    let region = "us-east-1";
    let router = Arc::new(router());
    let log_bucket = "ct-s3-busy-logs";
    let data_bucket = "ct-s3-busy-subject";
    let other_bucket = "ct-s3-busy-bystander";
    create_bucket(&router, region, log_bucket).await;
    grant_delivery(&router, region, log_bucket, &["subject", "churn"]).await;
    create_bucket(&router, region, data_bucket).await;
    create_bucket(&router, region, other_bucket).await;
    logging_trail(
        &router,
        region,
        "ct-s3-busy-subject-trail",
        log_bucket,
        "subject",
        &object_selector("objects-in-subject-bucket", data_bucket, None),
    )
    .await;
    // The second trail of the account delivers nothing of these calls (its selector names the
    // bystander bucket), so what it contributes is the projection rebuild its logging switches
    // cause while the writes below are in flight.
    let churn_arn = cloudtrail(
        &router,
        region,
        "CreateTrail",
        &json!({
            "Name": "ct-s3-busy-churn-trail",
            "S3BucketName": log_bucket,
            "S3KeyPrefix": "churn",
            "IsMultiRegionTrail": false,
            "IncludeGlobalServiceEvents": false,
        }),
    )
    .await["TrailARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case \"a busy account\": CreateTrail must answer a TrailARN"))
        .to_string();
    cloudtrail(
        &router,
        region,
        "PutEventSelectors",
        &json!({
            "TrailName": churn_arn,
            "AdvancedEventSelectors": object_selector(
                "objects-in-bystander-bucket",
                other_bucket,
                None,
            ),
        }),
    )
    .await;

    let writing = tokio::sync::Barrier::new(BUSY_CALLERS + 1);
    let writing = Arc::new(writing);
    let mut callers = Vec::new();
    for caller in 0..BUSY_CALLERS {
        let router = Arc::clone(&router);
        let writing = Arc::clone(&writing);
        callers.push(tokio::spawn(async move {
            writing.wait().await;
            for write in 0..BUSY_WRITES_PER_CALLER {
                let key = format!("busy/{caller}-{write}.csv");
                let answered = s3(
                    &router,
                    region,
                    "PUT",
                    &format!("/{data_bucket}/{key}"),
                    b"ledger".to_vec(),
                )
                .await;
                assert_eq!(
                    answered.status, 200,
                    "case \"a busy account\": PUT {key:?} must be served, got {} with {}",
                    answered.status, answered.text
                );
            }
        }));
    }
    // The projection rebuilds run beside the writes: the switch pair is driven until every
    // caller has finished, so a rebuild falls between a write and its delivery.
    let churning = {
        let router = Arc::clone(&router);
        let writing = Arc::clone(&writing);
        let churn_arn = churn_arn.clone();
        tokio::spawn(async move {
            writing.wait().await;
            for _ in 0..BUSY_CALLERS * BUSY_WRITES_PER_CALLER {
                cloudtrail(&router, region, "StartLogging", &json!({"Name": churn_arn})).await;
                cloudtrail(&router, region, "StopLogging", &json!({"Name": churn_arn})).await;
            }
        })
    };
    for caller in callers {
        caller.await.expect("every caller's writes are served");
    }
    churning.await.expect("the logging switches are served");

    let delivered = delivered_at_least(
        &router,
        region,
        log_bucket,
        &delivery_prefix("subject"),
        BUSY_CALLERS * BUSY_WRITES_PER_CALLER,
    )
    .await;
    assert_eq!(
        delivered.len(),
        BUSY_CALLERS * BUSY_WRITES_PER_CALLER,
        "case \"a busy account\": expected one delivered file per admitted write, got {}",
        delivered.len()
    );
}

/// RULE: what a trail delivers for a call on an object does not depend on the TRANSFER FRAMING
/// the client sent its payload in — `aws-chunked` is a transfer encoding, not a payload, so the
/// record of a chunked upload names the same object as the record of a plain one.
///
/// The rows differ along the framing: a plain body, and the `aws-chunked` framing a client's own
/// SDK puts on an upload whose payload it streams (declaring the payload's length in
/// `x-amz-decoded-content-length` and the chunk sizes in the body).
#[tokio::test]
async fn an_object_write_is_delivered_whatever_transfer_framing_carried_it() {
    let region = "us-east-1";
    let router = router();
    let log_bucket = "ct-s3-framing-logs";
    let data_bucket = "ct-s3-framing-subject";
    create_bucket(&router, region, log_bucket).await;
    grant_delivery(&router, region, log_bucket, &[CONTROL_PREFIX]).await;
    create_bucket(&router, region, data_bucket).await;
    logging_trail(
        &router,
        region,
        "ct-s3-framing-trail",
        log_bucket,
        CONTROL_PREFIX,
        &object_selector("objects-in-subject-bucket", data_bucket, None),
    )
    .await;

    let payload = b"ledger".to_vec();
    let chunked = format!(
        "{:x}\r\n{}\r\n0\r\n\r\n",
        payload.len(),
        String::from_utf8_lossy(&payload)
    );
    /// One row: the case, the key it writes, the headers that FRAME its payload, and the body
    /// those headers describe.
    type FramedWrite = (&'static str, &'static str, Vec<(&'static str, &'static str)>, Vec<u8>);
    let rows: Vec<FramedWrite> = vec![
        ("a plain body", "framing/plain.csv", Vec::new(), payload.clone()),
        (
            "an aws-chunked body",
            "framing/chunked.csv",
            vec![
                ("content-encoding", "aws-chunked"),
                ("x-amz-decoded-content-length", "6"),
            ],
            chunked.into_bytes(),
        ),
    ];
    let mut delivered_so_far = 0;
    for (case, key, extra, body) in rows {
        let answered = dispatch_with(
            &router,
            region,
            "s3",
            "PUT",
            &format!("/{data_bucket}/{key}"),
            "text/plain",
            None,
            &extra,
            body,
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: PUT {key:?} must be served, got {} with {}",
            answered.status, answered.text
        );
        let stored = s3(
            &router,
            region,
            "GET",
            &format!("/{data_bucket}/{key}"),
            Vec::new(),
        )
        .await;
        assert_eq!(
            stored.bytes.as_ref(),
            payload.as_slice(),
            "case {case:?}: the object must hold the payload the framing carried, got {:?}",
            stored.text
        );
        // One delivered file for the write, and one for the read that follows it.
        delivered_so_far += 2;
        let delivered = delivered_at_least(
            &router,
            region,
            log_bucket,
            &delivery_prefix(CONTROL_PREFIX),
            delivered_so_far,
        )
        .await;
        assert_eq!(
            delivered.len(),
            delivered_so_far,
            "case {case:?}: expected {delivered_so_far} delivered file(s) by now, got \
             {delivered:?}"
        );
    }
}

/// RULE: a call on the contents of an object is recorded in the Region the BUCKET is in, which
/// is the Region that serves it — so the trail homed in the bucket's Region delivers it however
/// the client signed, and a client addressing another Region's endpoint does not move the event
/// out of its trail's reach.
#[tokio::test]
async fn an_object_call_is_delivered_in_the_buckets_own_region() {
    let bucket_region = "us-west-2";
    let router = router();
    let log_bucket = "ct-s3-home-logs";
    let data_bucket = "ct-s3-home-subject";
    create_bucket(&router, bucket_region, log_bucket).await;
    grant_delivery(&router, bucket_region, log_bucket, &[CONTROL_PREFIX]).await;
    create_bucket(&router, bucket_region, data_bucket).await;
    logging_trail(
        &router,
        bucket_region,
        "ct-s3-home-trail",
        log_bucket,
        CONTROL_PREFIX,
        &object_selector("objects-in-subject-bucket", data_bucket, None),
    )
    .await;

    // The rows differ along the Region the CLIENT signed its object call for: the bucket's own,
    // and the Region a client reaching S3's global endpoint signs for.
    let mut delivered_so_far = 0;
    for (case, signed_for, key) in [
        ("signed for the bucket's own Region", bucket_region, "home/own.csv"),
        ("signed for another Region's endpoint", "us-east-1", "home/other.csv"),
    ] {
        let answered = s3(
            &router,
            signed_for,
            "PUT",
            &format!("/{data_bucket}/{key}"),
            b"ledger".to_vec(),
        )
        .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: PUT {key:?} must be served, got {} with {}",
            answered.status, answered.text
        );
        delivered_so_far += 1;
        let delivered = delivered_at_least(
            &router,
            bucket_region,
            log_bucket,
            &delivery_prefix(CONTROL_PREFIX),
            delivered_so_far,
        )
        .await;
        assert_eq!(
            delivered.len(),
            delivered_so_far,
            "case {case:?}: expected {delivered_so_far} delivered file(s) under the trail's \
             prefix, got {delivered:?}"
        );
        for key in &delivered {
            assert_log_file_key(case, bucket_region, CONTROL_PREFIX, key);
        }
    }
}

/// RULE: the delivery follows the Region the calls are signed for — a trail homed in that Region
/// delivers every object call its selector admits under that Region's own segment of its key
/// prefix, and the `NotStartsWith` operand withholds exactly the calls whose object ARN begins
/// with it.
///
/// The rows differ along the Region the whole configuration is signed for: the partition's leader
/// Region, and two Regions that are not it.
#[tokio::test]
async fn an_object_data_event_is_delivered_in_whichever_region_its_calls_are_signed_for() {
    for region in ["us-east-1", "us-west-2", "eu-central-1"] {
        let router = router();
        let log_bucket = format!("ct-s3-region-logs-{region}");
        let data_bucket = format!("ct-s3-region-subject-{region}");
        create_bucket(&router, region, &log_bucket).await;
        grant_delivery(
            &router,
            region,
            &log_bucket,
            &[EXCLUDING_PREFIX, CONTROL_PREFIX],
        )
        .await;
        create_bucket(&router, region, &data_bucket).await;

        logging_trail(
            &router,
            region,
            "ct-s3-region-excluding",
            &log_bucket,
            EXCLUDING_PREFIX,
            &object_selector(
                "objects-except-excluded-prefix",
                &data_bucket,
                Some(EXCLUDED_KEY_PREFIX),
            ),
        )
        .await;
        logging_trail(
            &router,
            region,
            "ct-s3-region-control",
            &log_bucket,
            CONTROL_PREFIX,
            &object_selector("all-objects-in-bucket", &data_bucket, None),
        )
        .await;

        // The calls of one round: the admitted object written and read, the excluded object
        // written and read — so the excluded calls are as eligible for delivery as the rest — and
        // a last write of an admitted object, which is what tells a withheld record from one that
        // had not landed yet.
        let admitted = format!("{INCLUDED_KEY_PREFIX}report.csv");
        let excluded = format!("{EXCLUDED_KEY_PREFIX}report.csv");
        let barrier = format!("{INCLUDED_KEY_PREFIX}barrier.csv");
        for (method, key) in [
            ("PUT", &admitted),
            ("GET", &admitted),
            ("PUT", &excluded),
            ("GET", &excluded),
            ("PUT", &barrier),
        ] {
            let body = if method == "PUT" {
                b"ledger".to_vec()
            } else {
                Vec::new()
            };
            let answered = s3(
                &router,
                region,
                method,
                &format!("/{data_bucket}/{key}"),
                body,
            )
            .await;
            assert_eq!(
                answered.status, 200,
                "case {region:?}: {method} {key:?} must be served, got {} with {}",
                answered.status, answered.text
            );
        }

        // The CONTROL trail, whose selector narrows the bucket and excludes nothing: one file per
        // call of the round.
        let control = delivered_at_least(
            &router,
            region,
            &log_bucket,
            &delivery_prefix(CONTROL_PREFIX),
            5,
        )
        .await;
        let case = format!("{region}: a selector that excludes nothing");
        assert_eq!(
            control.len(),
            5,
            "case {case:?}: expected one delivered file per object call under \
             {CONTROL_PREFIX:?}, got {control:?}"
        );
        for key in &control {
            assert_log_file_key(&case, region, CONTROL_PREFIX, key);
        }

        // The EXCLUDING trail: one file per call OUTSIDE the excluded key prefix, and nothing for
        // the two calls under it — read after the control leg's own files landed, so the absence
        // is judged after a delivery that demonstrably arrived.
        let excluding = delivered_at_least(
            &router,
            region,
            &log_bucket,
            &delivery_prefix(EXCLUDING_PREFIX),
            3,
        )
        .await;
        let case = format!("{region}: a selector excluding one key prefix of the same bucket");
        assert_eq!(
            excluding.len(),
            3,
            "case {case:?}: expected one delivered file per call outside \
             {EXCLUDED_KEY_PREFIX:?} and none under it, got {excluding:?}"
        );
        for key in &excluding {
            assert_log_file_key(&case, region, EXCLUDING_PREFIX, key);
        }
    }
}
