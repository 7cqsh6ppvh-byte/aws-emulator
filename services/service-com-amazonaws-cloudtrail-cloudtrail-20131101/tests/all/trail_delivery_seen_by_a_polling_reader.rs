// SPDX-License-Identifier: CC0-1.0

//! What a CONSUMER of a trail's bucket observes while it POLLS that bucket, round after
//! round: the shape every audit pipeline over a trail has — list the delivery area, fetch
//! each object it has not seen, inflate it, and look in the records for the call it is
//! waiting for.
//!
//! Three services are mounted on ONE engine, because the behaviour spans them: CloudTrail
//! holds the trail and decides the delivery, Amazon Cognito Identity serves the identity
//! pool's administration and its data plane, and the object store is where the log files
//! land. The bucket is created, policied, listed and READ through Amazon S3's own API over
//! the same in-process callback a handler uses, so a record counts only if the object store
//! itself answers with the object carrying it.
//!
//! The rule under test: while a trail is logging, every call of the account whose class the
//! trail's selectors IN FORCE admit becomes observable to such a consumer within a BOUNDED
//! number of polls, and a call of a class no selector of that trail admits is observable in
//! none of them — however many polls are made. The consumer's own listings are part of the
//! rule rather than beside it: a bucket-level call is a management event, so each listing the
//! consumer makes is itself logged and delivered into the very area it is polling, and that
//! growth must neither hide nor delay the records it is looking for.
//!
//! The rows span what the rule generalises over rather than the one call that motivated it:
//! the CLASS of the call (the administration of an identity pool — served and refused — and
//! the identity flow that acts on a pool's CONTENTS) under each SELECTOR state (the selectors
//! a create gives a trail, and an advanced pair naming the `Data` category of the
//! identity-pool resource type beside the `Management` one) — the same pool throughout, so the
//! only thing a row changes is which selectors are in force. The WITHHELD row is read the way
//! a client proves an absence: a management call served AFTER the withheld ones is polled for
//! first, so the withheld calls have demonstrably had their chance before the absence is
//! asserted.
//!
//! The neighbouring suites pin the content of one delivered record
//! (`trail_delivery_of_identity_pool_calls`, `trail_log_file_delivery_of_data_events`) and
//! the delivery of repeated rounds (`trail_log_file_delivery_over_repeated_object_rounds`).
//! What this one adds is the READER: a consumer that discovers the files by polling, which is
//! how a trail is consumed and the only way a data event is observable at all.

use std::collections::BTreeSet;
use std::io::Read;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::emulator::{AMBIENT_ACCESS_KEY_ID, TARGET_PREFIX};

/// The Region every call below is signed for, which is the Region the trail is homed in and
/// so the Region its log files land under.
const REGION: &str = "us-east-1";

/// Amazon Cognito Identity's `X-Amz-Target` prefix (that service's model declares the service
/// shape `AWSCognitoIdentityService`) and its `sigv4Name`.
const COGNITO_TARGET_PREFIX: &str = "AWSCognitoIdentityService";
const COGNITO_SIGNING_NAME: &str = "cognito-identity";

/// The `eventSource` CloudTrail stamps on an Amazon Cognito Identity record, and the one it
/// stamps on a call of the object store (each service's own `endpointPrefix`, as
/// `smithy_query(query="service_info")` reports it, in the `<prefix>.amazonaws.com` form).
const COGNITO_EVENT_SOURCE: &str = "cognito-identity.amazonaws.com";
const OBJECT_STORE_EVENT_SOURCE: &str = "s3.amazonaws.com";

/// The operation a consumer discovers a trail's files with, which is a BUCKET-level call and
/// so a management event of the account.
const LISTING_OPERATION: &str = "ListObjectsV2";

/// The operation a MANAGEMENT row of this suite is made with: the tagging write of an
/// identity pool, which is administration of the pool rather than a call on its contents.
const TAGGING_OPERATION: &str = "TagResource";

/// A well-formed identity-pool id (`IdentityPoolId`: "an identity pool ID in the format
/// REGION:GUID") this account holds no pool under, so a call addressing it is REFUSED and its
/// record carries the refusal the caller was answered with.
const ABSENT_POOL_ID: &str = "us-east-1:00000000-0000-0000-0000-000000000000";

/// The `eventCategory` of a call on a resource's contents, and of a control-plane call.
const DATA_CATEGORY: &str = "Data";
const MANAGEMENT_CATEGORY: &str = "Management";

/// The resource type an identity pool is named by in a record's `resources` and in an
/// advanced selector's `resources.type` field.
const IDENTITY_POOL_TYPE: &str = "AWS::Cognito::IdentityPool";

/// What CloudTrail writes in place of a value it withholds
/// (`service_common::management_events::HIDDEN_SENSITIVE_VALUE`).
const HIDDEN: &str = "HIDDEN_DUE_TO_SECURITY_REASONS";

/// The public login provider the fixture pool declares and the token presented under it. The
/// token is a SECRET by the model (`LoginsMap`'s value targets the `@sensitive`
/// `IdentityProviderToken`), so no byte the reader inflates may carry it.
const LOGIN_PROVIDER: &str = "graph.facebook.com";
const LOGIN_TOKEN: &str = "polled-reader-token-must-not-be-delivered";

/// The header a response names the request it answers in, lowercased as HTTP compares it.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The member a log file's document holds its records in.
const RECORDS_MEMBER: &str = "Records";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The first two bytes of a gzip stream, which is what a delivered log file is.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// How many polls a consumer makes at most before the record it is waiting for counts as
/// undelivered.
///
/// The delivery is made while the call is being served, so one poll is enough; the bound is
/// far above that on purpose — what it bounds is a record that never arrives, and nothing
/// here waits on the clock, since every poll is a round of real calls rather than a sleep.
const MAX_POLLS: usize = 20;

/// One answer as its caller reads it: the parsed body and the id the response named the
/// request by.
struct Answered {
    body: Value,
    request_id: String,
}

/// CloudTrail, Amazon Cognito Identity and the object store over one shared engine.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; the credential
        // scope is still carried, because it is what names the Region and the caller.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_cognitoidentity_awscognitoidentityservice::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_s3_amazons3::EmulatedService::new(Arc::clone(&engine)),
        );
        let callback = EmbeddedEmulator::from_router(router.clone());
        Self { router, callback }
    }

    /// One `X-Amz-Target` RPC call signed for `signing_name`: its status, parsed body and the
    /// id it was answered under.
    async fn rpc(&self, signing_name: &str, target: &str, body: &Value) -> (u16, Answered) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential={AMBIENT_ACCESS_KEY_ID}/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header("x-amz-target", target)
            .header("content-type", "application/x-amz-json-1.1")
            .header("authorization", authorization)
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let request_id = response
            .headers()
            .get(REQUEST_ID_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (
            status,
            Answered {
                body: parsed,
                request_id,
            },
        )
    }

    /// One CloudTrail call that has to be served.
    async fn cloudtrail(&self, case: &str, operation: &str, body: &Value) -> Answered {
        let (status, answered) = self
            .rpc("cloudtrail", &format!("{TARGET_PREFIX}{operation}"), body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CloudTrail {operation}, got {status} with {}",
            answered.body
        );
        answered
    }

    /// One Amazon Cognito Identity call, served or refused: its status and its answer.
    async fn cognito_call(&self, operation: &str, body: &Value) -> (u16, Answered) {
        self.rpc(
            COGNITO_SIGNING_NAME,
            &format!("{COGNITO_TARGET_PREFIX}.{operation}"),
            body,
        )
        .await
    }

    /// One Amazon Cognito Identity call that has to be served.
    async fn cognito(&self, case: &str, operation: &str, body: &Value) -> Answered {
        let (status, answered) = self.cognito_call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {operation}, got {status} with {}",
            answered.body
        );
        answered
    }

    /// One Amazon Cognito Identity call that has to be REFUSED: the exception class the
    /// caller was answered with, and the id it was answered under.
    async fn cognito_refused(&self, case: &str, operation: &str, body: &Value) -> (String, String) {
        let (status, answered) = self.cognito_call(operation, body).await;
        assert_ne!(
            status, 200,
            "case {case:?}: expected {operation} refused, got {status} with {}",
            answered.body
        );
        let class = answered.body["__type"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: a refusal names its exception class, got {}",
                    answered.body
                )
            })
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string();
        (class, answered.request_id)
    }

    /// The Amazon S3 client, over the same in-process callback the delivery uses — built by
    /// the same shared constructor, so the reader's transport is the delivery's by
    /// construction.
    fn s3(&self) -> aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, REGION)
    }

    /// Create `bucket` and attach the policy CloudTrail's own documentation states for a
    /// trail's destination, scoped to the AREA the delivery writes under —
    /// `<bucket>/AWSLogs/<account-id>/*` — rather than to the whole bucket.
    async fn log_bucket(&self, bucket: &str) {
        self.s3()
            .create_bucket()
            .bucket(bucket)
            .send()
            .await
            .unwrap_or_else(|error| panic!("creating {bucket} must succeed, got {error:?}"));
        let policy = json!({
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Sid": "AWSCloudTrailAclCheck",
                    "Effect": "Allow",
                    "Principal": {"Service": "cloudtrail.amazonaws.com"},
                    "Action": "s3:GetBucketAcl",
                    "Resource": format!("arn:aws:s3:::{bucket}"),
                },
                {
                    "Sid": "AWSCloudTrailWrite",
                    "Effect": "Allow",
                    "Principal": {"Service": "cloudtrail.amazonaws.com"},
                    "Action": "s3:PutObject",
                    "Resource": format!(
                        "arn:aws:s3:::{bucket}/{LOG_FILE_ROOT_SEGMENT}/{}/*",
                        account()
                    ),
                    "Condition": {
                        "StringEquals": {"s3:x-amz-acl": "bucket-owner-full-control"},
                    },
                },
            ],
        })
        .to_string();
        self.s3()
            .put_bucket_policy()
            .bucket(bucket)
            .policy(policy)
            .send()
            .await
            .unwrap_or_else(|error| panic!("policying {bucket} must succeed, got {error:?}"));
    }

    /// Every object key the bucket holds under `prefix`, as Amazon S3 lists them — the call a
    /// consumer discovers a trail's files with.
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

    /// One delivered object as a consumer reads it: the gzip stream fetched with `GetObject`
    /// and inflated, answered as the document's text and the records it holds.
    async fn inflated(&self, bucket: &str, key: &str) -> (String, Vec<Value>) {
        let object = self
            .s3()
            .get_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await
            .unwrap_or_else(|error| panic!("reading {key} must succeed, got {error:?}"));
        let body = object
            .body
            .collect()
            .await
            .unwrap_or_else(|error| panic!("reading {key}'s body must succeed, got {error:?}"))
            .into_bytes();
        assert_eq!(
            body.get(..GZIP_MAGIC.len()),
            Some(GZIP_MAGIC.as_slice()),
            "case \"a delivered object\": {key} must be a gzip stream, got the first bytes {:?}",
            body.get(..GZIP_MAGIC.len())
        );
        let mut document = String::new();
        flate2::read::GzDecoder::new(body.as_ref())
            .read_to_string(&mut document)
            .unwrap_or_else(|error| panic!("{key} must inflate, got {error}"));
        let parsed: Value = serde_json::from_str(&document)
            .unwrap_or_else(|error| panic!("{key} must inflate to JSON, got {error}"));
        let records = parsed
            .get(RECORDS_MEMBER)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| panic!("{key} must hold {RECORDS_MEMBER}, got {parsed}"));
        (document, records)
    }
}

/// A consumer of the trail's bucket: what it has seen, and what it has read out of it.
struct Reader<'a> {
    emulator: &'a Emulator,
    bucket: &'a str,
    /// The objects already fetched, so each one is read once — the shape a pipeline polling a
    /// growing area has.
    seen: BTreeSet<String>,
    /// Every record read, with the key it arrived in.
    records: Vec<(String, Value)>,
    /// Every inflated document, as text: what a consumer actually holds, and where a secret
    /// would show up if one had been delivered.
    documents: Vec<String>,
}

impl<'a> Reader<'a> {
    fn new(emulator: &'a Emulator, bucket: &'a str) -> Self {
        Self {
            emulator,
            bucket,
            seen: BTreeSet::new(),
            records: Vec::new(),
            documents: Vec::new(),
        }
    }

    /// One poll: list the delivery area, then fetch and inflate every object not seen before.
    /// Answers how many objects this poll added.
    async fn refresh(&mut self) -> usize {
        let keys = self
            .emulator
            .keys_under(self.bucket, &delivery_area())
            .await;
        let mut fresh = 0;
        for key in keys {
            if !self.seen.insert(key.clone()) {
                continue;
            }
            assert!(
                key.ends_with(LOG_FILE_SUFFIX),
                "case \"a polled object\": expected a {LOG_FILE_SUFFIX} log file under {:?}, \
                 got {key:?}",
                delivery_area()
            );
            let (document, records) = self.emulator.inflated(self.bucket, &key).await;
            self.documents.push(document);
            for record in records {
                self.records.push((key.clone(), record));
            }
            fresh += 1;
        }
        fresh
    }

    /// Poll until `wanted` holds of everything read so far, answering the poll it held on —
    /// or fail, naming what the reader did see.
    async fn poll_until(
        &mut self,
        case: &str,
        wanted: impl Fn(&[(String, Value)]) -> bool,
    ) -> usize {
        for poll in 1..=MAX_POLLS {
            self.refresh().await;
            if wanted(&self.records) {
                return poll;
            }
        }
        let observed: Vec<String> = self
            .records
            .iter()
            .map(|(_, record)| {
                format!(
                    "{}:{}",
                    text(record, "eventSource"),
                    text(record, "eventName")
                )
            })
            .collect();
        panic!(
            "case {case:?}: expected the record within {MAX_POLLS} polls of the trail's area, \
             got records of {observed:?}"
        )
    }

    /// The record of the call answered as `request_id`, or `None` when none was delivered.
    fn record_of(&self, request_id: &str) -> Option<&(String, Value)> {
        record_of(&self.records, request_id)
    }
}

/// The record of the call answered as `request_id` among `records`.
fn record_of<'a>(
    records: &'a [(String, Value)],
    request_id: &str,
) -> Option<&'a (String, Value)> {
    records
        .iter()
        .find(|(_, record)| text(record, "requestID") == request_id)
}

/// The account every trail, bucket, pool and record below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The area a trail carrying NO key prefix delivers this Region's calls into, which is where a
/// consumer of that trail polls: `AWSLogs/<account-id>/CloudTrail/<region>/`.
fn delivery_area() -> String {
    format!(
        "{LOG_FILE_ROOT_SEGMENT}/{}/{LOG_FILE_SERVICE_SEGMENT}/{REGION}/",
        account()
    )
}

/// The ARN of the identity pool `pool_id`: how a record names the resource a data call acted
/// on, and how a client addresses the pool in a tagging call.
fn pool_arn(pool_id: &str) -> String {
    format!(
        "arn:aws:cognito-identity:{REGION}:{}:identitypool/{pool_id}",
        account()
    )
}

/// The text a record holds at `member`, or `""` for one that holds none.
fn text(record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Assert the delivered `record` is the one the account's CloudTrail writes for a call of
/// `operation` of this service in the given class: the serving service, the operation, the
/// category and its `managementEvent` flag, the Region and the account the record belongs to,
/// WHEN it was served (`eventTime`, in the whole-second UTC form a record carries it in), the
/// credential it was made with (`userIdentity.accessKeyId`), and its OUTCOME — the error code
/// the caller was answered with, or no error member at all for a call that was served.
fn assert_record(
    case: &str,
    operation: &str,
    category: &str,
    management_event: bool,
    refused_as: Option<&str>,
    record: &Value,
) {
    assert_eq!(
        (
            text(record, "eventName").as_str(),
            text(record, "eventSource").as_str(),
            text(record, "eventCategory").as_str(),
            record.get("managementEvent"),
        ),
        (
            operation,
            COGNITO_EVENT_SOURCE,
            category,
            Some(&json!(management_event)),
        ),
        "case {case:?}: expected the {category} record of {operation} by \
         {COGNITO_EVENT_SOURCE}, got {record}"
    );
    assert_eq!(
        (
            text(record, "awsRegion").as_str(),
            text(record, "recipientAccountId").as_str(),
        ),
        (REGION, account().as_str()),
        "case {case:?}: expected the account's own record of this Region, got {record}"
    );
    // WHEN the call was served, in the whole-second UTC form a CloudTrail record carries an
    // instant in — read back through the very type the model's timestamps are, so the
    // assertion is about the form and not about this run's value.
    let event_time = text(record, "eventTime");
    assert!(
        aws_smithy_types::DateTime::from_str(
            &event_time,
            aws_smithy_types::date_time::Format::DateTime,
        )
        .is_ok(),
        "case {case:?}: expected the instant the call was served, got {event_time:?} in {record}"
    );
    assert_eq!(
        record.pointer("/userIdentity/accessKeyId"),
        Some(&json!(AMBIENT_ACCESS_KEY_ID)),
        "case {case:?}: expected the credential the call was made with, got {record}"
    );
    match refused_as {
        Some(error_code) => assert_eq!(
            record.get("errorCode"),
            Some(&json!(error_code)),
            "case {case:?}: expected the record to carry the refusal the caller was answered \
             with, got {record}"
        ),
        None => assert_eq!(
            (record.get("errorCode"), record.get("errorMessage")),
            (None, None),
            "case {case:?}: expected a served call to be recorded with no error, got {record}"
        ),
    }
}

/// The two advanced event selectors a client installs to log identity-pool DATA events beside
/// the account's management events.
fn data_and_management_selectors() -> Value {
    json!([
        {
            "Name": "identity-pool-data",
            "FieldSelectors": [
                {"Field": "eventCategory", "Equals": [DATA_CATEGORY]},
                {"Field": "resources.type", "Equals": [IDENTITY_POOL_TYPE]},
            ],
        },
        {
            "Name": "management",
            "FieldSelectors": [{"Field": "eventCategory", "Equals": [MANAGEMENT_CATEGORY]}],
        },
    ])
}

/// The fixture pool: it declares the public provider the identity flow presents a login under.
async fn fixture_pool(emulator: &Emulator, name: &str) -> String {
    let created = emulator
        .cognito(
            "setup",
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": name,
                "AllowUnauthenticatedIdentities": true,
                "SupportedLoginProviders": {LOGIN_PROVIDER: "declared-app-id"},
            }),
        )
        .await;
    created.body["IdentityPoolId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "CreateIdentityPool must answer an IdentityPoolId, got {}",
                created.body
            )
        })
        .to_string()
}

/// The two calls of the identity flow against `pool_id`, each presenting the provider's token:
/// mint the identity, then mint its OpenID token. Answers the operation and the id each call
/// was answered under.
async fn identity_flow(
    emulator: &Emulator,
    case: &str,
    pool_id: &str,
) -> Vec<(&'static str, String)> {
    let minted = emulator
        .cognito(
            case,
            "GetId",
            &json!({
                "IdentityPoolId": pool_id,
                "Logins": {LOGIN_PROVIDER: LOGIN_TOKEN},
            }),
        )
        .await;
    let identity_id = minted.body["IdentityId"]
        .as_str()
        .unwrap_or_else(|| panic!("GetId must answer an IdentityId, got {}", minted.body))
        .to_string();
    let exchanged = emulator
        .cognito(
            case,
            "GetOpenIdToken",
            &json!({
                "IdentityId": identity_id,
                "Logins": {LOGIN_PROVIDER: LOGIN_TOKEN},
            }),
        )
        .await;
    vec![
        ("GetId", minted.request_id),
        ("GetOpenIdToken", exchanged.request_id),
    ]
}

/// Tag the pool — one MANAGEMENT call of this service — answering the id it was answered
/// under.
async fn tag_pool(emulator: &Emulator, case: &str, pool_id: &str, marker: &str) -> String {
    emulator
        .cognito(
            case,
            TAGGING_OPERATION,
            &json!({
                "ResourceArn": pool_arn(pool_id),
                "Tags": {"delivery": marker},
            }),
        )
        .await
        .request_id
}

/// RULE: a consumer POLLING a logging trail's delivery area observes, within a bounded number
/// of polls, exactly the calls the trail's selectors in force admit — every management call
/// under the selectors a create gives the trail, and a call on a pool's CONTENTS only once one
/// of that trail's advanced selectors names data events of the pool's resource type — while
/// its own listings, which the trail logs and delivers into the same area, neither hide nor
/// delay what it is looking for.
#[tokio::test]
async fn a_polling_consumer_observes_the_records_the_trails_selectors_admit() {
    let emulator = Emulator::new();
    let bucket = "polled-trail-delivery";
    let trail = "polled-trail";
    emulator.log_bucket(bucket).await;
    let pool = fixture_pool(&emulator, "polled-reader-pool").await;

    // The trail: no key prefix at all, so its delivery area is the bucket's own root, and the
    // selectors a create gives it — "trails created without specific event selectors will be
    // configured to log all read and write management events, and no data events".
    emulator
        .cloudtrail(
            "setup",
            "CreateTrail",
            &json!({
                "Name": trail,
                "S3BucketName": bucket,
                "IsMultiRegionTrail": false,
                "IncludeGlobalServiceEvents": false,
            }),
        )
        .await;
    emulator
        .cloudtrail("setup", "StartLogging", &json!({"Name": trail}))
        .await;
    let status = emulator
        .cloudtrail("setup", "GetTrailStatus", &json!({"Name": trail}))
        .await;
    assert_eq!(
        status.body.get("IsLogging"),
        Some(&json!(true)),
        "setup: expected the trail to report itself logging, got {}",
        status.body
    );

    let mut reader = Reader::new(&emulator, bucket);

    // Row 1: a management call, under the selectors the create gave the trail and with no
    // selector change at all.
    let marker_case = "a management call under the selectors a create gives a trail";
    let marker = tag_pool(&emulator, marker_case, &pool, "first-marker").await;
    reader
        .poll_until(marker_case, |records| {
            record_of(records, &marker).is_some()
        })
        .await;
    let (key, record) = reader
        .record_of(&marker)
        .expect("the poll above returned on this record");
    assert_record(
        marker_case,
        TAGGING_OPERATION,
        MANAGEMENT_CATEGORY,
        true,
        None,
        record,
    );
    assert!(
        key.starts_with(&delivery_area()),
        "case {marker_case:?}: expected the record under {:?}, got {key:?}",
        delivery_area()
    );

    // Row 2: the same management call REFUSED — a tagging call addressing a pool this account
    // holds none of — which the trail delivers with the refusal the caller was answered with,
    // so a consumer can tell a refused control-plane call from one that never happened.
    let refused_case = "a management call the service refused";
    let (refused_as, refused) = emulator
        .cognito_refused(
            refused_case,
            TAGGING_OPERATION,
            &json!({
                "ResourceArn": pool_arn(ABSENT_POOL_ID),
                "Tags": {"delivery": "refused-marker"},
            }),
        )
        .await;
    reader
        .poll_until(refused_case, |records| {
            record_of(records, &refused).is_some()
        })
        .await;
    let (_, record) = reader
        .record_of(&refused)
        .expect("the poll above returned on this record");
    assert_record(
        refused_case,
        TAGGING_OPERATION,
        MANAGEMENT_CATEGORY,
        true,
        Some(&refused_as),
        record,
    );

    // Row 3: the identity flow while the trail's selectors name no data event. The absence is
    // read against a BARRIER — a management call served after it, polled for first — so the
    // withheld calls have had their chance before anything is asserted about them.
    let withheld_case = "the identity flow while the trail's selectors name no data event";
    let withheld = identity_flow(&emulator, withheld_case, &pool).await;
    let barrier = tag_pool(&emulator, withheld_case, &pool, "barrier").await;
    reader
        .poll_until(withheld_case, |records| {
            record_of(records, &barrier).is_some()
        })
        .await;
    for (operation, request_id) in &withheld {
        assert!(
            reader.record_of(request_id).is_none(),
            "case {withheld_case:?}: expected the {operation} answered as {request_id:?} \
             delivered nowhere, got it in {:?}",
            reader.record_of(request_id).map(|(key, _)| key.clone())
        );
    }

    // The selectors that name identity-pool data events beside the account's management
    // events, accepted and read back in place of the basic ones.
    let selectors = data_and_management_selectors();
    let put = emulator
        .cloudtrail(
            "the identity-pool data selector",
            "PutEventSelectors",
            &json!({"TrailName": trail, "AdvancedEventSelectors": selectors}),
        )
        .await;
    assert_eq!(
        put.body.get("AdvancedEventSelectors"),
        Some(&selectors),
        "case \"the identity-pool data selector\": expected it echoed back unchanged, got {}",
        put.body
    );
    let read = emulator
        .cloudtrail(
            "the identity-pool data selector",
            "GetEventSelectors",
            &json!({"TrailName": trail}),
        )
        .await;
    assert_eq!(
        (
            read.body.get("AdvancedEventSelectors"),
            read.body.get("EventSelectors"),
        ),
        (Some(&selectors), None),
        "case \"the identity-pool data selector\": expected it read back in place of the basic \
         selectors, got {}",
        read.body
    );

    // Row 4: the identical two calls, once a selector names the class they belong to.
    let selected_case = "the identity flow once a selector names identity-pool data events";
    let selected = identity_flow(&emulator, selected_case, &pool).await;
    for (operation, request_id) in &selected {
        reader
            .poll_until(selected_case, |records| {
                record_of(records, request_id).is_some()
            })
            .await;
        let (key, record) = reader
            .record_of(request_id)
            .expect("the poll above returned on this record");
        assert_record(selected_case, operation, DATA_CATEGORY, false, None, record);
        assert!(
            key.starts_with(&delivery_area()),
            "case {selected_case:?}: expected the {operation} record under {:?}, got {key:?}",
            delivery_area()
        );
        assert_eq!(
            (
                record.pointer("/resources/0/type"),
                record.pointer("/resources/0/ARN"),
                record.pointer("/resources/0/accountId"),
            ),
            (
                Some(&json!(IDENTITY_POOL_TYPE)),
                Some(&json!(pool_arn(&pool))),
                Some(&json!(account())),
            ),
            "case {selected_case:?}: expected the pool the {operation} addressed as the \
             record's resource, got {record}"
        );
        assert_eq!(
            record
                .pointer("/requestParameters/logins")
                .and_then(Value::as_object)
                .and_then(|logins| logins.get(LOGIN_PROVIDER)),
            Some(&json!(HIDDEN)),
            "case {selected_case:?}: expected the token the {operation} presented withheld \
             under its own provider key, got {record}"
        );
    }

    // Row 5: a management call once the advanced Management selector is the one in force.
    let second_case = "a management call once the advanced Management selector is in force";
    let second_marker = tag_pool(&emulator, second_case, &pool, "second-marker").await;
    reader
        .poll_until(second_case, |records| {
            record_of(records, &second_marker).is_some()
        })
        .await;
    let (_, record) = reader
        .record_of(&second_marker)
        .expect("the poll above returned on this record");
    assert_record(
        second_case,
        TAGGING_OPERATION,
        MANAGEMENT_CATEGORY,
        true,
        None,
        record,
    );

    // The consumer's OWN polling is part of the account's management events: each listing it
    // made is a bucket-level call the trail logs and delivers into the area being polled — the
    // growth every row above was read through.
    assert!(
        reader.records.iter().any(|(_, record)| {
            text(record, "eventSource") == OBJECT_STORE_EVENT_SOURCE
                && text(record, "eventName") == LISTING_OPERATION
        }),
        "case \"a consumer's own polling\": expected the trail to deliver the records of the \
         listings the reader made, got {} record(s) in {} file(s)",
        reader.records.len(),
        reader.documents.len()
    );

    // And no byte the consumer inflated carries the token the identity flow presented.
    for (index, document) in reader.documents.iter().enumerate() {
        assert!(
            !document.contains(LOGIN_TOKEN),
            "case \"every delivered file\": file {index} carries the token the flow presented"
        );
    }
}
