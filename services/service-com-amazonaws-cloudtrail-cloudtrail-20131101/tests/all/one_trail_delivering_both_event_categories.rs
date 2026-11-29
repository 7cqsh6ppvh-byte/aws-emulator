// SPDX-License-Identifier: CC0-1.0

//! What ONE trail delivers when its selectors name BOTH event categories — the configuration a
//! client that audits a service's control plane and one class of its data events writes.
//!
//! RULE: a trail delivers a served call into its bucket exactly while its selectors in force
//! admit a record of that call's CATEGORY, whichever category that is — the management calls of
//! the account while a selector admits the `Management` category (which the selectors a create
//! gives a trail do), and the calls on the CONTENTS of a resource while an advanced selector
//! admits the `Data` category together with the TYPE of that resource — and both land in the one
//! documented key layout under the trail's own key prefix, a trail carrying none delivering at
//! the bucket's root.
//!
//! WHAT THIS SUITE ADDS to the two beside it: `trail_log_file_delivery` pins the management leg
//! and `trail_log_file_delivery_of_data_events` the data leg, each on a trail whose selectors
//! admit ONE category, each delivering under a key prefix of its own, and both on a bucket whose
//! policy grants the write over the whole bucket. Here ONE trail carries both kinds of selector
//! at once and delivers at the bucket's ROOT, so the two categories' records land under the same
//! prefix and a reader of that prefix sees the file of every call the trail logs; and the bucket
//! carries the NARROWER grant CloudTrail's own documentation states — `s3:PutObject` over
//! `arn:aws:s3:::<bucket>/AWSLogs/<account-id>/*` rather than over the bucket — so a delivery
//! that lands outside the area the destination policy was judged over is a failure here.
//!
//! The rows span what the rule generalises over: the selectors in force (the ones a create
//! gives a trail, an advanced set naming both categories, and an advanced set naming the data
//! category alone), each with the one management call and the two data calls of the same
//! account, so every row states for both categories whether the selectors in force deliver it.
//! Three services are mounted on one engine — CloudTrail holds the trail, Amazon Cognito
//! Identity serves the identity data plane, and the object store is where the files land — and
//! the bucket is created, tagged, policied, listed and read through Amazon S3's own API.

use std::io::Read;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::emulator::{AMBIENT_ACCESS_KEY_ID, TARGET_PREFIX};

/// The Region every call below is signed for, which is the Region the trail is homed in and so
/// the Region its log files land under.
const REGION: &str = "us-east-1";

/// Amazon Cognito Identity's `X-Amz-Target` prefix and its `sigv4Name`.
const COGNITO_TARGET_PREFIX: &str = "AWSCognitoIdentityService";
const COGNITO_SIGNING_NAME: &str = "cognito-identity";

/// The `eventSource` CloudTrail stamps on an Amazon Cognito Identity record.
const COGNITO_EVENT_SOURCE: &str = "cognito-identity.amazonaws.com";

/// The two event categories a selector names.
const DATA_CATEGORY: &str = "Data";
const MANAGEMENT_CATEGORY: &str = "Management";

/// The resource type an identity pool is named by in a record and in a selector's
/// `resources.type` field.
const IDENTITY_POOL_TYPE: &str = "AWS::Cognito::IdentityPool";

/// What CloudTrail writes in place of a value it withholds
/// (`service_common::management_events::HIDDEN_SENSITIVE_VALUE`).
const HIDDEN: &str = "HIDDEN_DUE_TO_SECURITY_REASONS";

/// The member a log file's document holds its records in, and the segments of its key.
const RECORDS_MEMBER: &str = "Records";
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";

/// The public login provider the fixture pool declares and the token presented under it. The
/// token is a SECRET by the model (`LoginsMap`'s value targets the `@sensitive`
/// `IdentityProviderToken`), so no delivered byte may carry it.
const LOGIN_PROVIDER: &str = "graph.facebook.com";
const LOGIN_TOKEN: &str = "a-live-provider-token-that-must-never-be-delivered";

/// The management call every row makes: a tag written on the pool the data calls act on.
const MARKER_TAG_KEY: &str = "delivery";
const MARKER_TAG_VALUE: &str = "management-marker";

/// CloudTrail, Amazon Cognito Identity and the object store over one shared engine.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; a credential scope
        // is still carried where the client sends one, because it is what names the Region and
        // the caller.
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
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        let callback = EmbeddedEmulator::from_router(router.clone());
        Self { router, callback }
    }

    /// One `X-Amz-Target` RPC call — signed for `signing_name` when `signed`, and carrying no
    /// credential at all otherwise, which is how the identity flow is called.
    async fn rpc(&self, signed: bool, signing_name: &str, target: &str, body: &Value) -> (u16, Value) {
        let mut request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("x-amz-target", target)
            .header("content-type", "application/x-amz-json-1.1");
        if signed {
            request = request
                .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
                .header(
                    "authorization",
                    format!(
                        "AWS4-HMAC-SHA256 \
                         Credential={AMBIENT_ACCESS_KEY_ID}/20260101/{REGION}/{signing_name}/aws4_request, \
                         SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
                    ),
                );
        }
        let request = request
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One CloudTrail call that has to be served.
    async fn cloudtrail(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, answered) = self
            .rpc(true, "cloudtrail", &format!("{TARGET_PREFIX}{operation}"), body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CloudTrail {operation}, got {status} with \
             {answered}"
        );
        answered
    }

    /// One Amazon Cognito Identity call that has to be served, signed or anonymous.
    async fn cognito(&self, case: &str, signed: bool, operation: &str, body: &Value) -> Value {
        let (status, answered) = self
            .rpc(
                signed,
                COGNITO_SIGNING_NAME,
                &format!("{COGNITO_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {operation}, got {status} with {answered}"
        );
        answered
    }

    /// The Amazon S3 client, over the same in-process callback the delivery uses.
    fn s3(&self) -> aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, REGION)
    }

    /// The log bucket as a client prepares it: created, tagged, and carrying the policy
    /// CloudTrail's documentation states — the ACL check on the bucket and the object write
    /// narrowed to the account's own log-file area.
    async fn log_bucket(&self, case: &str, bucket: &str) {
        self.s3()
            .create_bucket()
            .bucket(bucket)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: creating {bucket} must succeed, got {error:?}"));
        self.s3()
            .put_bucket_tagging()
            .bucket(bucket)
            .tagging(
                aws_sdk_s3::types::Tagging::builder()
                    .tag_set(
                        aws_sdk_s3::types::Tag::builder()
                            .key("purpose")
                            .value("cloudtrail-logs")
                            .build()
                            .expect("a well-formed tag"),
                    )
                    .build()
                    .expect("a well-formed tag set"),
            )
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: tagging {bucket} must succeed, got {error:?}"));
        self.s3()
            .put_bucket_policy()
            .bucket(bucket)
            .policy(documented_bucket_policy(bucket))
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: policying {bucket} must succeed, got {error:?}"));
    }

    /// Every object key the bucket holds under `prefix`, as Amazon S3 lists them.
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

    /// One delivered log file as its consumer reads it: the gzip stream's bytes and the records
    /// its JSON holds.
    async fn log_file(&self, bucket: &str, key: &str) -> (Vec<u8>, Vec<Value>) {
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
        (body.to_vec(), records)
    }

    /// Every record the bucket holds under `prefix`, with every delivered byte beside them —
    /// what a consumer of the trail's log-file area reads.
    async fn delivered(&self, bucket: &str, prefix: &str) -> (Vec<u8>, Vec<Value>) {
        let mut bytes = Vec::new();
        let mut records = Vec::new();
        for key in self.keys_under(bucket, prefix).await {
            let (body, held) = self.log_file(bucket, &key).await;
            bytes.extend(body);
            records.extend(held);
        }
        (bytes, records)
    }
}

/// The account every trail, bucket, pool and record below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The whole log-file area of a trail carrying NO key prefix: the layout at the bucket's root.
fn delivery_prefix() -> String {
    format!(
        "{LOG_FILE_ROOT_SEGMENT}/{}/{LOG_FILE_SERVICE_SEGMENT}/",
        account()
    )
}

/// The bucket policy CloudTrail's own documentation states for a trail's destination: the ACL
/// check on the bucket, and the object write granted over the ACCOUNT's log-file area —
/// `arn:aws:s3:::<bucket>/AWSLogs/<account-id>/*` — rather than over the whole bucket, scoped by
/// the canned ACL the delivery carries.
fn documented_bucket_policy(bucket: &str) -> String {
    json!({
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
    .to_string()
}

/// The ARN of the identity pool `pool_id`, which is how a record names the resource the call
/// acted on.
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

/// The advanced event selector naming the identity-pool data events, as AWS publishes it.
fn data_selector() -> Value {
    json!({
        "Name": "identity-pool-data",
        "FieldSelectors": [
            {"Field": "eventCategory", "Equals": [DATA_CATEGORY]},
            {"Field": "resources.type", "Equals": [IDENTITY_POOL_TYPE]},
        ],
    })
}

/// The advanced event selector naming the account's management events.
fn management_selector() -> Value {
    json!({
        "Name": "management",
        "FieldSelectors": [{"Field": "eventCategory", "Equals": [MANAGEMENT_CATEGORY]}],
    })
}

/// One row: the selectors in force, and which category each one delivers.
struct Row {
    case: &'static str,
    /// The advanced selectors the row installs, or `None` for a trail left with the selectors
    /// its create gave it.
    selectors: Option<Value>,
    /// Whether a management call of the account is delivered under those selectors.
    management_delivered: bool,
    /// Whether an identity-pool data call is.
    data_delivered: bool,
}

#[tokio::test]
async fn one_trails_selectors_decide_which_categories_it_delivers() {
    let rows = [
        Row {
            case: "the selectors a create gives a trail",
            selectors: None,
            management_delivered: true,
            data_delivered: false,
        },
        Row {
            case: "advanced selectors naming the data class AND the management category",
            selectors: Some(json!([data_selector(), management_selector()])),
            management_delivered: true,
            data_delivered: true,
        },
        Row {
            case: "an advanced selector naming the data class alone",
            selectors: Some(json!([data_selector()])),
            management_delivered: false,
            data_delivered: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let bucket = format!("both-categories-trail-logs-{index}");
        let trail = format!("both-categories-trail-{index}");
        let case = row.case;
        emulator.log_bucket(case, &bucket).await;

        // The trail delivers at the bucket's ROOT: no `S3KeyPrefix` at all, which is the trail
        // a client creates when it points one at a bucket of its own.
        emulator
            .cloudtrail(
                case,
                "CreateTrail",
                &json!({
                    "Name": &trail,
                    "S3BucketName": &bucket,
                    "IsMultiRegionTrail": false,
                    "IncludeGlobalServiceEvents": false,
                }),
            )
            .await;
        emulator
            .cloudtrail(case, "StartLogging", &json!({"Name": &trail}))
            .await;
        let status = emulator
            .cloudtrail(case, "GetTrailStatus", &json!({"Name": &trail}))
            .await;
        assert_eq!(
            status.get("IsLogging"),
            Some(&json!(true)),
            "case {case:?}: the trail must report itself logging, got {status}"
        );
        if let Some(selectors) = &row.selectors {
            let put = emulator
                .cloudtrail(
                    case,
                    "PutEventSelectors",
                    &json!({"TrailName": &trail, "AdvancedEventSelectors": selectors}),
                )
                .await;
            assert_eq!(
                put.get("AdvancedEventSelectors"),
                Some(selectors),
                "case {case:?}: PutEventSelectors must echo the submitted selectors, got {put}"
            );
        }

        // The pool the calls below act on, and the identity flow a client runs against it: the
        // MANAGEMENT call that tags the pool, then the two DATA calls that mint an identity and
        // exchange it for an OpenID token.
        let created = emulator
            .cognito(
                case,
                true,
                "CreateIdentityPool",
                &json!({
                    "IdentityPoolName": format!("both-categories-pool-{index}"),
                    "AllowUnauthenticatedIdentities": false,
                    "SupportedLoginProviders": {LOGIN_PROVIDER: "declared-app-id"},
                }),
            )
            .await;
        let pool_id = created["IdentityPoolId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: CreateIdentityPool answers an id, got {created}"))
            .to_string();
        emulator
            .cognito(
                case,
                true,
                "TagResource",
                &json!({
                    "ResourceArn": pool_arn(&pool_id),
                    "Tags": {MARKER_TAG_KEY: MARKER_TAG_VALUE},
                }),
            )
            .await;
        let minted = emulator
            .cognito(
                case,
                false,
                "GetId",
                &json!({
                    "IdentityPoolId": &pool_id,
                    "Logins": {LOGIN_PROVIDER: LOGIN_TOKEN},
                }),
            )
            .await;
        let identity_id = minted["IdentityId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: GetId answers an IdentityId, got {minted}"))
            .to_string();
        emulator
            .cognito(
                case,
                false,
                "GetOpenIdToken",
                &json!({
                    "IdentityId": &identity_id,
                    "Logins": {LOGIN_PROVIDER: LOGIN_TOKEN},
                }),
            )
            .await;

        // What the trail's log-file area holds now.
        let (bytes, records) = emulator.delivered(&bucket, &delivery_prefix()).await;
        let names: Vec<(String, String)> = records
            .iter()
            .map(|record| (text(record, "eventName"), text(record, "eventCategory")))
            .collect();

        let marker: Vec<&Value> = records
            .iter()
            .filter(|record| text(record, "eventName") == "TagResource")
            .collect();
        assert_eq!(
            !marker.is_empty(),
            row.management_delivered,
            "case {case:?}: expected the management call delivered == {}, got the records \
             {names:?}",
            row.management_delivered
        );
        if let Some(record) = marker.first() {
            assert_eq!(
                (
                    text(record, "eventCategory").as_str(),
                    record.get("managementEvent"),
                    text(record, "eventSource").as_str(),
                ),
                (
                    MANAGEMENT_CATEGORY,
                    Some(&json!(true)),
                    COGNITO_EVENT_SOURCE
                ),
                "case {case:?}: expected a management record of the tag, got {record}"
            );
        }

        for operation in ["GetId", "GetOpenIdToken"] {
            let delivered: Vec<&Value> = records
                .iter()
                .filter(|record| text(record, "eventName") == operation)
                .collect();
            assert_eq!(
                delivered.len(),
                usize::from(row.data_delivered),
                "case {case:?}: expected {operation} delivered == {}, got the records {names:?}",
                row.data_delivered
            );
            let Some(record) = delivered.first() else {
                continue;
            };
            assert_eq!(
                (
                    text(record, "eventCategory").as_str(),
                    record.get("managementEvent"),
                    text(record, "eventSource").as_str(),
                ),
                (DATA_CATEGORY, Some(&json!(false)), COGNITO_EVENT_SOURCE),
                "case {case:?}: expected the data record of {operation}, got {record}"
            );
            assert_eq!(
                (
                    record.pointer("/resources/0/type"),
                    record.pointer("/resources/0/ARN"),
                    record.pointer("/resources/0/accountId"),
                ),
                (
                    Some(&json!(IDENTITY_POOL_TYPE)),
                    Some(&json!(pool_arn(&pool_id))),
                    Some(&json!(account())),
                ),
                "case {case:?}: expected the pool as {operation}'s resource, got {record}"
            );
            assert_eq!(
                record.pointer(&format!("/requestParameters/logins/{LOGIN_PROVIDER}")),
                Some(&json!(HIDDEN)),
                "case {case:?}: expected the token presented under {LOGIN_PROVIDER:?} withheld \
                 in {operation}'s record, got {record}"
            );
        }

        // No delivered byte carries the token the calls presented, whatever was delivered.
        let delivered_text = String::from_utf8_lossy(&bytes).to_string();
        assert!(
            !delivered_text.contains(LOGIN_TOKEN),
            "case {case:?}: no delivered byte may carry the presented token"
        );

        // A trail that has delivered reports when it last did, and no delivery error.
        let status = emulator
            .cloudtrail(case, "GetTrailStatus", &json!({"Name": &trail}))
            .await;
        assert_eq!(
            status.get("LatestDeliveryTime").is_some(),
            !records.is_empty(),
            "case {case:?}: expected a LatestDeliveryTime == {}, got {status}",
            !records.is_empty()
        );
        assert_eq!(
            status.get("LatestDeliveryError"),
            None,
            "case {case:?}: a trail whose deliveries were made reports no delivery error, got \
             {status}"
        );

        // Event history serves MANAGEMENT events: the tag is there, and neither data call is.
        let looked_up = emulator
            .cloudtrail(case, "LookupEvents", &json!({"MaxResults": 50}))
            .await;
        let history: Vec<String> = looked_up
            .get("Events")
            .and_then(Value::as_array)
            .map(|events| {
                events
                    .iter()
                    .map(|event| text(event, "EventName"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            history.iter().any(|name| name == "TagResource"),
            "case {case:?}: event history must carry the management call, got {history:?}"
        );
        for operation in ["GetId", "GetOpenIdToken"] {
            assert!(
                !history.iter().any(|name| name == operation),
                "case {case:?}: event history serves no data event, got {history:?}"
            );
        }
    }
}
