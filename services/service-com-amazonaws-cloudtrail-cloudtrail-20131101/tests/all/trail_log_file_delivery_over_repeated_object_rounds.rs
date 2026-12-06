// SPDX-License-Identifier: CC0-1.0

//! What two trails of ONE account keep delivering while a consumer goes ON calling: ROUND after
//! round of writes and reads on one bucket, watched by a control trail and by one whose selector
//! EXCLUDES a key prefix of that same bucket.
//!
//! RULE: a delivery is per CALL and per TRAIL — while a trail is logging, every call on the
//! contents of an object that one of its advanced event selectors admits is delivered into that
//! trail's bucket, under that trail's own `S3KeyPrefix` and the documented key layout
//! (`<key-prefix>/AWSLogs/<account>/CloudTrail/<region>/YYYY/MM/DD/<account>_CloudTrail_<region>_<minute>_<unique>.json.gz`),
//! and the trail reports the delivery it last made; a NEGATIVE operator on a field selector
//! withholds exactly the records it matches and nothing else. None of that is a property of the
//! FIRST call: it holds for the calls a client makes next, and the next, so what a consumer reads
//! out of the bucket keeps up with what the account served.
//!
//! WHAT THIS SUITE ADDS over its siblings, which drive ONE round each
//! ([`super::trail_log_file_delivery_of_s3_object_data_events`] spans the operations, the
//! operators and the two selector kinds; [`super::trail_log_file_delivery`] the management leg):
//! the rows here are the ROUNDS — what the rule generalises over is how many calls the account
//! has served, so a pipeline that delivered the first round and then stopped, or one whose
//! exclusion holds only until the first delivery, fails on a later round rather than passing. Two
//! trails deliver into ONE bucket under their own key prefixes, so what arrived for one selector
//! is never read as the other's, and the control prefix is the positive evidence the absence under
//! the excluding prefix is judged against.
//!
//! Two services are mounted on one engine, because the behaviour spans them: CloudTrail holds the
//! trails and decides each delivery, and Amazon S3 serves the object calls and is where the log
//! files land. Every object call goes over the wire the way a client makes it, and the bucket is
//! created, policied, listed and read through Amazon S3's OWN API over the same in-process
//! callback a handler uses — so a delivered log file counts only if the object store itself
//! answers with it. Nothing here waits: a delivery is made while the call that caused it is being
//! served, so every assertion is read straight after the round it is about.

use std::io::Read;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::emulator::{cloudtrail_bucket_policy, HOME_REGION, TARGET_PREFIX};

/// The `eventSource` CloudTrail stamps on an Amazon S3 record
/// (`smithy_query(query="service_info")` on that service ->
/// `awsService.cloudTrailEventSource: s3.amazonaws.com`).
const S3_EVENT_SOURCE: &str = "s3.amazonaws.com";

/// The `eventCategory` of a data event, which is what an advanced selector pins one by.
const DATA_CATEGORY: &str = "Data";

/// The type an object is named by in a record's `resources` and in a selector's `resources.type`
/// field — the one `DataResource$Type` lists for this service's object data events.
const OBJECT_RESOURCE_TYPE: &str = "AWS::S3::Object";

/// The member a log file's document holds its records in.
const RECORDS_MEMBER: &str = "Records";

/// The segments of a CloudTrail log-file key under the trail's own prefix, and what such a file's
/// name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The header an S3 response names the request it answers in, and CloudTrail's own.
const REQUEST_ID_HEADER: &str = "x-amz-request-id";
const CLOUDTRAIL_REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// How many ROUNDS of calls are served. Three, because the rule is about the calls that come
/// AFTER the first delivery: one round proves a delivery happened, the second that it happens
/// again, and the third that nothing about the first two bounded it.
const ROUNDS: usize = 3;

/// The key prefix of the data bucket the excluding trail's selector leaves out, and the one its
/// positive operand admits.
const EXCLUDED_KEY_PREFIX: &str = "excluded/";
const INCLUDED_KEY_PREFIX: &str = "included/";

/// What one dispatched request answered: its status, the id it named its request by, and its body.
struct Answered {
    status: u16,
    request_id: String,
    body: Value,
}

/// CloudTrail and Amazon S3 over one shared engine.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; a credential scope is
        // still carried, because it is what names the Region and the service.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_s3_amazons3::EmulatedService::new(Arc::clone(&engine)),
        );
        let callback = EmbeddedEmulator::from_router(router.clone());
        Self { router, callback }
    }

    /// One CloudTrail call that has to be served.
    async fn cloudtrail(&self, case: &str, operation: &str, body: &Value) -> Value {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("x-amz-target", format!("{TARGET_PREFIX}{operation}"))
            .header("content-type", "application/x-amz-json-1.1")
            .header("host", format!("cloudtrail.{HOME_REGION}.amazonaws.com"))
            .header("authorization", authorization("cloudtrail"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let answered = self
            .dispatch(request, CLOUDTRAIL_REQUEST_ID_HEADER, true)
            .await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: expected HTTP 200 from CloudTrail {operation}, got {} with {}",
            answered.status, answered.body
        );
        answered.body
    }

    /// One call on an OBJECT, made the way a client makes it: a path-style request to the Regional
    /// endpoint, signed for `s3`.
    async fn object_call(&self, method: &str, uri: &str, body: &str) -> Answered {
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", format!("s3.{HOME_REGION}.amazonaws.com"))
            .header("content-type", "text/plain")
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        self.dispatch(request, REQUEST_ID_HEADER, false).await
    }

    /// Dispatch one request and read the id it named its request by out of `header`.
    async fn dispatch(
        &self,
        request: http::Request<bytes::Bytes>,
        header: &str,
        json_body: bool,
    ) -> Answered {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let request_id = response
            .headers()
            .get(header)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let body = if json_body {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        } else {
            Value::String(String::from_utf8_lossy(response.body()).into_owned())
        };
        Answered {
            status,
            request_id,
            body,
        }
    }

    /// The Amazon S3 client, over the same in-process callback the delivery uses — built by the
    /// same shared constructor, so the test's transport is the delivery's by construction.
    fn s3(&self) -> aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, HOME_REGION)
    }

    /// Create `bucket`.
    async fn bucket(&self, bucket: &str) {
        self.s3()
            .create_bucket()
            .bucket(bucket)
            .send()
            .await
            .unwrap_or_else(|error| panic!("creating {bucket} must succeed, got {error:?}"));
    }

    /// Create `bucket` and attach the policy CloudTrail's own documentation states for a trail's
    /// destination, which is what a client running trails in a bucket attaches.
    async fn log_bucket(&self, bucket: &str) {
        self.bucket(bucket).await;
        self.s3()
            .put_bucket_policy()
            .bucket(bucket)
            .policy(cloudtrail_bucket_policy(bucket))
            .send()
            .await
            .unwrap_or_else(|error| panic!("policying {bucket} must succeed, got {error:?}"));
    }

    /// Every object key the bucket holds under `prefix`, as Amazon S3's own listing reports them.
    async fn keys_under(&self, bucket: &str, prefix: &str) -> Vec<String> {
        let listed = self
            .s3()
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .send()
            .await
            .unwrap_or_else(|error| panic!("listing {bucket}/{prefix} must succeed, got {error:?}"));
        let mut keys: Vec<String> = listed
            .contents()
            .iter()
            .filter_map(|object| object.key().map(str::to_string))
            .collect();
        keys.sort();
        keys
    }

    /// Every DATA record of Amazon S3 the trail delivered under `prefix`, with the file each one
    /// arrived in — each file read through `GetObject` and gunzipped, which is what a consumer of
    /// the bucket does with it.
    ///
    /// The keys are listed FIRST and then read, so a file this reading itself might cause is not
    /// part of what it reports.
    async fn delivered_object_records(&self, bucket: &str, prefix: &str) -> Vec<(String, Value)> {
        let mut delivered = Vec::new();
        for key in self.keys_under(bucket, prefix).await {
            let object = self
                .s3()
                .get_object()
                .bucket(bucket)
                .key(&key)
                .send()
                .await
                .unwrap_or_else(|error| panic!("reading {key} must succeed, got {error:?}"));
            let body = object
                .body
                .collect()
                .await
                .unwrap_or_else(|error| panic!("reading {key}'s body must succeed, got {error:?}"))
                .into_bytes();
            let mut document = String::new();
            flate2::read::GzDecoder::new(body.as_ref())
                .read_to_string(&mut document)
                .unwrap_or_else(|error| panic!("{key} must be a gzip stream, got {error}"));
            let parsed: Value = serde_json::from_str(&document)
                .unwrap_or_else(|error| panic!("{key} must gunzip to JSON, got {error}"));
            let records = parsed
                .get(RECORDS_MEMBER)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| panic!("{key} must hold {RECORDS_MEMBER}, got {parsed}"));
            for record in records {
                if text(&record, "eventSource") == S3_EVENT_SOURCE
                    && text(&record, "eventCategory") == DATA_CATEGORY
                {
                    delivered.push((key.clone(), record));
                }
            }
        }
        delivered
    }
}

/// The `Authorization` header a request signed for `signing_name` in [`HOME_REGION`] carries.
/// Neither the key id nor the signature is verified — the harness turns request authentication
/// off — but the credential SCOPE is what names the service and the Region.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{HOME_REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=not-verified"
    )
}

/// The account every trail, bucket and record below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The trail's whole delivery area under the key prefix it was created with, which is where a
/// consumer of the trail looks for its files.
fn delivery_prefix(key_prefix: &str) -> String {
    format!(
        "{key_prefix}/{LOG_FILE_ROOT_SEGMENT}/{}/{LOG_FILE_SERVICE_SEGMENT}/",
        account()
    )
}

/// The ARN of the object `key` in `bucket`, which is how a record names the resource the call
/// acted on: `arn:aws:s3:::<bucket>/<key>` carries no Region and no account, because a bucket name
/// is globally unique.
fn object_arn(bucket: &str, key: &str) -> String {
    format!("arn:aws:s3:::{bucket}/{key}")
}

/// The text a record holds at `member`, or `""` for one that holds none.
fn text(record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The advanced event selector that admits the object data events of ONE bucket, with `exclusion`
/// — an operator member and its operand — stated on the SAME `resources.ARN` field selector as the
/// positive narrowing when there is one.
fn object_selector(name: &str, bucket: &str, exclusion: Option<(&str, String)>) -> Value {
    let mut arn_statement = json!({
        "Field": "resources.ARN",
        "StartsWith": [format!("arn:aws:s3:::{bucket}/")],
    });
    if let Some((operator, operand)) = exclusion {
        arn_statement[operator] = json!([operand]);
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

/// Point a trail at `bucket` under `key_prefix`, install `selectors` on it addressed by the ARN its
/// create answered, read them back and start it logging — the five calls a client installs such a
/// configuration with, each of which must be served. Answers the trail's ARN.
async fn logging_trail(
    emulator: &Emulator,
    trail: &str,
    bucket: &str,
    key_prefix: &str,
    selectors: &Value,
) -> String {
    let created = emulator
        .cloudtrail(
            "setup",
            "CreateTrail",
            &json!({
                "Name": trail,
                "S3BucketName": bucket,
                "S3KeyPrefix": key_prefix,
                "IsMultiRegionTrail": false,
                "IncludeGlobalServiceEvents": false,
            }),
        )
        .await;
    let trail_arn = created["TrailARN"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateTrail must report a TrailARN, got {created}"))
        .to_string();
    emulator
        .cloudtrail(
            "setup",
            "PutEventSelectors",
            &json!({"TrailName": &trail_arn, "AdvancedEventSelectors": selectors}),
        )
        .await;
    let read = emulator
        .cloudtrail(
            "setup",
            "GetEventSelectors",
            &json!({"TrailName": &trail_arn}),
        )
        .await;
    assert_eq!(
        read.get("AdvancedEventSelectors"),
        Some(selectors),
        "setup, trail {trail:?}: expected the selectors to read back as submitted, got {read}"
    );
    emulator
        .cloudtrail("setup", "StartLogging", &json!({"Name": &trail_arn}))
        .await;
    let status = emulator
        .cloudtrail("setup", "GetTrailStatus", &json!({"Name": &trail_arn}))
        .await;
    assert_eq!(
        status.get("IsLogging"),
        Some(&json!(true)),
        "setup, trail {trail:?}: expected it to report itself logging, got {status}"
    );
    trail_arn
}

/// What `GetTrailStatus` reports as the instant the trail last DELIVERED, or `None` while it has
/// delivered nothing.
async fn latest_delivery(emulator: &Emulator, trail_arn: &str) -> Option<f64> {
    let status = emulator
        .cloudtrail("delivery", "GetTrailStatus", &json!({"Name": trail_arn}))
        .await;
    status.get("LatestDeliveryTime").and_then(Value::as_f64)
}

/// Assert `key` is a log-file key of the trail delivering under `key_prefix`: the documented layout
/// down to the DAY, and a file name carrying the account, the service and the Region.
fn assert_log_file_key(case: &str, key_prefix: &str, key: &str) {
    let area = format!("{}{HOME_REGION}/", delivery_prefix(key_prefix));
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
    let expected_name = format!("{}_{LOG_FILE_SERVICE_SEGMENT}_{HOME_REGION}_", account());
    assert!(
        name.starts_with(&expected_name) && name.ends_with(LOG_FILE_SUFFIX),
        "case {case:?}: expected a file named {expected_name}<minute>_<unique>{LOG_FILE_SUFFIX}, \
         got {name:?}"
    );
}

/// One call of a round, and what the record delivered for it has to say.
struct Call {
    case: &'static str,
    /// The HTTP method the client used, which decides the operation it reaches.
    method: &'static str,
    /// The object it acted on.
    key: String,
}

impl Call {
    /// The `eventName` the record of this call carries: the operation the method reaches.
    fn event_name(&self) -> &'static str {
        match self.method {
            "PUT" => "PutObject",
            _ => "GetObject",
        }
    }

    /// Whether this call only REPORTED state, which the record carries as `readOnly`.
    fn read_only(&self) -> bool {
        self.method == "GET"
    }
}

/// The five calls of one round: the admitted object written and read, the excluded object written
/// and read — so the excluded calls are as eligible for delivery as the rest — and a last write of
/// an admitted object, which is what tells a WITHHELD record from one that had not landed yet.
fn round_calls(round: usize) -> Vec<Call> {
    let admitted = format!("{INCLUDED_KEY_PREFIX}report-{round}.csv");
    let excluded = format!("{EXCLUDED_KEY_PREFIX}report-{round}.csv");
    let barrier = format!("{INCLUDED_KEY_PREFIX}barrier-{round}.csv");
    vec![
        Call {
            case: "a write inside the ARN scope",
            method: "PUT",
            key: admitted.clone(),
        },
        Call {
            case: "a read inside the ARN scope",
            method: "GET",
            key: admitted,
        },
        Call {
            case: "a write of an excluded object",
            method: "PUT",
            key: excluded.clone(),
        },
        Call {
            case: "a read of an excluded object",
            method: "GET",
            key: excluded,
        },
        Call {
            case: "the last write inside the ARN scope",
            method: "PUT",
            key: barrier,
        },
    ]
}

#[tokio::test]
async fn every_later_round_of_object_calls_is_delivered_and_the_exclusion_still_holds() {
    let emulator = Emulator::new();
    let (log_bucket, data_bucket) = ("rounds-trail-logs", "rounds-object-subject");
    let (control_prefix, excluding_prefix) = ("ctrl", "excl");
    emulator.log_bucket(log_bucket).await;
    emulator.bucket(data_bucket).await;

    // Both selectors admit the object data events of the one bucket; the excluding trail's leaves
    // out one key prefix of it, stated on the same field selector as the positive narrowing.
    let control_trail = logging_trail(
        &emulator,
        "rounds-control",
        log_bucket,
        control_prefix,
        &object_selector("all-objects-in-bucket", data_bucket, None),
    )
    .await;
    let excluding_trail = logging_trail(
        &emulator,
        "rounds-excluding",
        log_bucket,
        excluding_prefix,
        &object_selector(
            "objects-except-excluded-prefix",
            data_bucket,
            Some((
                "NotStartsWith",
                object_arn(data_bucket, EXCLUDED_KEY_PREFIX),
            )),
        ),
    )
    .await;

    // What each leg has to hold once a round has been served: every call of the round for the
    // control leg, and the calls outside the excluded key prefix for the excluding one.
    let mut control_expected: Vec<(String, String, bool)> = Vec::new();
    let mut excluding_expected: Vec<(String, String, bool)> = Vec::new();
    let mut control_delivered_at: Option<f64> = None;
    let mut excluding_delivered_at: Option<f64> = None;

    for round in 1..=ROUNDS {
        for call in round_calls(round) {
            let answered = emulator
                .object_call(
                    call.method,
                    &format!("/{data_bucket}/{}", call.key),
                    "ledger",
                )
                .await;
            assert_eq!(
                answered.status, 200,
                "round {round} of {ROUNDS}, case {:?}: {} {:?} must be served, got {} with {}",
                call.case, call.method, call.key, answered.status, answered.body
            );
            assert!(
                !answered.request_id.is_empty(),
                "round {round} of {ROUNDS}, case {:?}: the answer must name its request",
                call.case
            );
            let expected = (
                call.event_name().to_string(),
                object_arn(data_bucket, &call.key),
                call.read_only(),
            );
            control_expected.push(expected.clone());
            if !call.key.starts_with(EXCLUDED_KEY_PREFIX) {
                excluding_expected.push(expected);
            }
        }

        for (leg, key_prefix, expected) in [
            ("control", control_prefix, &control_expected),
            ("excluding", excluding_prefix, &excluding_expected),
        ] {
            let case = format!("round {round} of {ROUNDS}, the {leg} trail");
            let delivered = emulator
                .delivered_object_records(log_bucket, &delivery_prefix(key_prefix))
                .await;
            // EVERY call served so far that this trail's selector admits, and no other record:
            // the count keeps up with the rounds, so a delivery that stopped after the first one
            // fails here.
            let mut named: Vec<(String, String, bool)> = delivered
                .iter()
                .map(|(_, record)| {
                    (
                        text(record, "eventName"),
                        record
                            .pointer("/resources/0/ARN")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        record
                            .get("readOnly")
                            .and_then(Value::as_bool)
                            .unwrap_or_default(),
                    )
                })
                .collect();
            named.sort();
            let mut wanted = expected.clone();
            wanted.sort();
            assert_eq!(
                named, wanted,
                "case {case:?}: expected one delivered record per admitted call of every round \
                 served so far ({} of them), got {} ({named:?})",
                wanted.len(),
                named.len()
            );
            // Each record is the whole record of its own call, and each arrived in a file named
            // the way CloudTrail names one under this trail's key prefix.
            for (file, record) in &delivered {
                assert_log_file_key(&case, key_prefix, file);
                let key = record
                    .pointer("/requestParameters/key")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                assert_eq!(
                    (
                        record.pointer("/requestParameters/bucketName"),
                        record.pointer("/resources/0/type"),
                        record.pointer("/resources/0/ARN"),
                        record.get("managementEvent"),
                    ),
                    (
                        Some(&json!(data_bucket)),
                        Some(&json!(OBJECT_RESOURCE_TYPE)),
                        Some(&json!(object_arn(data_bucket, &key))),
                        Some(&json!(false)),
                    ),
                    "case {case:?}: expected the record of a call on {key:?} to name the object \
                     it acted on, got {record}"
                );
                assert!(
                    !text(record, "requestID").is_empty(),
                    "case {case:?}: expected the record to name the request the caller was \
                     answered under, got {record}"
                );
            }
            // ...and nothing the exclusion names ever reached the excluding leg, in this round or
            // in any earlier one: the leak a consumer would read as an exclusion that does not
            // hold.
            if leg == "excluding" {
                let leaked: Vec<String> = delivered
                    .iter()
                    .filter(|(_, record)| {
                        record
                            .pointer("/resources/0/ARN")
                            .and_then(Value::as_str)
                            .is_some_and(|arn| {
                                arn.starts_with(&object_arn(data_bucket, EXCLUDED_KEY_PREFIX))
                            })
                    })
                    .map(|(_, record)| text(record, "eventName"))
                    .collect();
                assert!(
                    leaked.is_empty(),
                    "case {case:?}: expected every call under {EXCLUDED_KEY_PREFIX:?} to be \
                     withheld, got the records of {leaked:?}"
                );
            }
        }

        // A trail that has delivered reports WHEN it last did, under its own key prefix, and that
        // instant is never older than the one it reported a round ago.
        for (leg, trail_arn, previous) in [
            ("control", &control_trail, &mut control_delivered_at),
            ("excluding", &excluding_trail, &mut excluding_delivered_at),
        ] {
            let reported = latest_delivery(&emulator, trail_arn).await;
            let Some(reported) = reported else {
                panic!(
                    "case \"round {round} of {ROUNDS}, the {leg} trail\": expected a \
                     LatestDeliveryTime once the trail has delivered, got none"
                );
            };
            if let Some(previous) = *previous {
                assert!(
                    reported >= previous,
                    "case \"round {round} of {ROUNDS}, the {leg} trail\": expected the reported \
                     delivery not to move backwards, got {reported} after {previous}"
                );
            }
            *previous = Some(reported);
        }
    }
}
