// SPDX-License-Identifier: CC0-1.0

//! HOW a delivered record names the resource its call acted on: the `resources` entry a
//! consumer of a trail's log files joins the record to that resource by.
//!
//! Three services are mounted on ONE engine, because the behaviour spans them: CloudTrail
//! holds the trail and decides the delivery, Amazon S3 and Amazon Cognito Identity serve the
//! calls on the CONTENTS of their resources, and Amazon S3 is also where the log files land.
//! Every audited call goes over the wire the way a client makes it, and the log bucket is
//! created, policied, listed and read through Amazon S3's own API over the same in-process
//! callback a handler uses — so a delivered record counts only if the object store answers
//! with the file carrying it.
//!
//! The rule under test: **a record's `resources` entry names the resource by its `type` and
//! its `ARN`, and reports the owning account in `accountId` only where that resource's ARN
//! names an account** — an ARN whose account field is EMPTY names a resource that is not
//! addressed per account at all (the Amazon S3 form `arn:aws:s3:::<bucket>/<key>`, which
//! omits the Region and the account because a bucket name is globally unique), and the record
//! AWS delivers for a call on such a resource carries the type and the ARN alone, while the
//! record of a call on a resource whose ARN DOES name an account (an identity pool) carries
//! that account beside them.
//!
//! The rows differ along exactly that: the ARN FORM of the resource the call acted on — the
//! account-less form and the account-bearing one — each driven through the operation of its
//! own service, so one projection cannot answer for the other.

use std::io::Read;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::emulator::{cloudtrail_bucket_policy, TARGET_PREFIX};

/// The Region every call below is signed for, which is the Region the trail is homed in and
/// so the Region its log files land under.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefix Amazon Cognito Identity's `awsJson1_1` wire carries.
const COGNITO_TARGET_PREFIX: &str = "AWSCognitoIdentityService";

/// The `eventCategory` an advanced event selector pins a data event by.
const DATA_CATEGORY: &str = "Data";

/// The types the two resources below are named by in a delivered record's `resources` and in
/// an advanced event selector's `resources.type` field.
const OBJECT_RESOURCE_TYPE: &str = "AWS::S3::Object";
const IDENTITY_POOL_RESOURCE_TYPE: &str = "AWS::Cognito::IdentityPool";

/// The member a log file's document holds its records in.
const RECORDS_MEMBER: &str = "Records";

/// CloudTrail, Amazon Cognito Identity and the object store over one shared engine.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; a credential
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

    /// One `X-Amz-Target` RPC call signed for `signing_name`, answering its status and parsed
    /// body.
    async fn rpc(&self, signing_name: &str, target: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header("x-amz-target", target)
            .header("content-type", "application/x-amz-json-1.1")
            .header("authorization", authorization(signing_name))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One CloudTrail call that has to be served.
    async fn cloudtrail(&self, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .rpc("cloudtrail", &format!("{TARGET_PREFIX}{operation}"), body)
            .await;
        assert_eq!(
            status, 200,
            "setup: expected HTTP 200 from CloudTrail {operation}, got {status} with {parsed}"
        );
        parsed
    }

    /// One Amazon Cognito Identity call that has to be served.
    async fn cognito(&self, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .rpc(
                "cognito-identity",
                &format!("{COGNITO_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            status, 200,
            "setup: expected HTTP 200 from Cognito Identity {operation}, got {status} with \
             {parsed}"
        );
        parsed
    }

    /// One call on an OBJECT, made the way a client makes it: a path-style request to the
    /// Regional endpoint, signed for `s3`.
    async fn object_call(&self, method: &str, bucket: &str, key: &str, body: &str) -> u16 {
        let request = http::Request::builder()
            .method(method)
            .uri(format!("/{bucket}/{key}"))
            .header("host", format!("s3.{REGION}.amazonaws.com"))
            .header("content-type", "text/plain")
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        self.router.dispatch(request).await.status().as_u16()
    }

    /// The Amazon S3 client, over the same in-process callback the delivery uses — built by
    /// the same shared constructor, so this suite's transport is the delivery's by
    /// construction.
    fn s3(&self) -> aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, REGION)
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

    /// Create `bucket` and attach the policy that lets CloudTrail deliver into it.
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

    /// Every record the log files of `bucket` carry between them, each read through
    /// `GetObject` and gunzipped.
    ///
    /// The keys are listed FIRST and then read, so the files this reading itself may cause are
    /// not part of what it reports.
    async fn delivered(&self, bucket: &str) -> Vec<Value> {
        let listed = self
            .s3()
            .list_objects_v2()
            .bucket(bucket)
            .send()
            .await
            .unwrap_or_else(|error| panic!("listing {bucket} must succeed, got {error:?}"));
        let mut keys: Vec<String> = listed
            .contents()
            .iter()
            .filter_map(|object| object.key().map(str::to_string))
            .collect();
        keys.sort();
        let mut records: Vec<Value> = Vec::new();
        for key in keys {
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
            let carried = parsed
                .get(RECORDS_MEMBER)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| panic!("{key} must hold {RECORDS_MEMBER}, got {parsed}"));
            records.extend(carried);
        }
        records
    }
}

/// The `Authorization` header a request signed for `signing_name` in [`REGION`] carries.
/// Neither the key id nor the signature is verified — the harness turns request
/// authentication off — but the credential SCOPE is what names the service and the Region.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// The account every bucket, pool and trail below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The ARN of the object `key` in `bucket`: `arn:aws:s3:::<bucket>/<key>` carries no Region
/// and no account, because a bucket name is globally unique.
fn object_arn(bucket: &str, key: &str) -> String {
    format!("arn:aws:s3:::{bucket}/{key}")
}

/// The ARN of the identity pool `pool_id`, which names the Region and the account it lives in.
fn identity_pool_arn(pool_id: &str) -> String {
    format!(
        "arn:aws:cognito-identity:{REGION}:{}:identitypool/{pool_id}",
        account()
    )
}

/// The one record of `event_name` among `records`.
fn record_of<'a>(case: &str, records: &'a [Value], event_name: &str) -> &'a Value {
    let matching: Vec<&Value> = records
        .iter()
        .filter(|record| record.get("eventName") == Some(&json!(event_name)))
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "case {case:?}: expected exactly one delivered {event_name} record, got {:?}",
        records
            .iter()
            .map(|record| record.get("eventName").cloned().unwrap_or(Value::Null))
            .collect::<Vec<Value>>()
    );
    matching[0]
}

/// RULE: a delivered record's `resources` entry names the resource by its `type` and its
/// `ARN`, and carries `accountId` only where that resource's ARN names an account.
///
/// The rows differ along the ARN form of the resource the call acted on: the account-less
/// Amazon S3 object form, and the account-bearing identity-pool form.
#[tokio::test]
async fn a_delivered_records_resource_entry_names_the_account_only_where_its_arn_does() {
    let emulator = Emulator::new();
    let (log_bucket, data_bucket) = ("resource-entry-logs", "resource-entry-subject");
    let trail = "resource-entry-trail";
    emulator.log_bucket(log_bucket).await;
    emulator.bucket(data_bucket).await;

    let pool_id = emulator
        .cognito(
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": "resource-entry-pool",
                "AllowUnauthenticatedIdentities": true,
            }),
        )
        .await["IdentityPoolId"]
        .as_str()
        .expect("CreateIdentityPool answers an IdentityPoolId")
        .to_string();

    // One trail, with one advanced selector per data class the rows exercise: the object data
    // events of the subject bucket alone — so this suite's own reads of the LOG bucket are
    // admitted by nothing — and the identity-pool data events of the account.
    emulator
        .cloudtrail(
            "CreateTrail",
            &json!({
                "Name": trail,
                "S3BucketName": log_bucket,
                "IsMultiRegionTrail": false,
                "IncludeGlobalServiceEvents": false,
            }),
        )
        .await;
    emulator
        .cloudtrail(
            "PutEventSelectors",
            &json!({
                "TrailName": trail,
                "AdvancedEventSelectors": [
                    {
                        "Name": "subject-bucket-objects",
                        "FieldSelectors": [
                            {"Field": "eventCategory", "Equals": [DATA_CATEGORY]},
                            {"Field": "resources.type", "Equals": [OBJECT_RESOURCE_TYPE]},
                            {
                                "Field": "resources.ARN",
                                "StartsWith": [format!("arn:aws:s3:::{data_bucket}/")],
                            },
                        ],
                    },
                    {
                        "Name": "identity-pools",
                        "FieldSelectors": [
                            {"Field": "eventCategory", "Equals": [DATA_CATEGORY]},
                            {
                                "Field": "resources.type",
                                "Equals": [IDENTITY_POOL_RESOURCE_TYPE],
                            },
                        ],
                    },
                ],
            }),
        )
        .await;
    emulator
        .cloudtrail("StartLogging", &json!({"Name": trail}))
        .await;

    // The two audited calls, one per row: a write of an object, and an identity-pool call.
    let key = "ledger/entry.csv";
    let status = emulator.object_call("PUT", data_bucket, key, "entry").await;
    assert_eq!(
        status, 200,
        "setup: PutObject {key:?} must be served, got {status}"
    );
    emulator
        .cognito("GetId", &json!({"IdentityPoolId": &pool_id}))
        .await;

    let records = emulator.delivered(log_bucket).await;

    // (case, the operation whose record is read, the entry that record's `resources` holds)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a resource whose ARN names no account",
            "PutObject",
            json!([{
                "type": OBJECT_RESOURCE_TYPE,
                "ARN": object_arn(data_bucket, key),
            }]),
        ),
        (
            "a resource whose ARN names an account",
            "GetId",
            json!([{
                "accountId": account(),
                "type": IDENTITY_POOL_RESOURCE_TYPE,
                "ARN": identity_pool_arn(&pool_id),
            }]),
        ),
    ];
    for (case, event_name, expected) in rows {
        let record = record_of(case, &records, event_name);
        let actual = record.get("resources").cloned().unwrap_or(Value::Null);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected the record's resources to be {expected}, got {actual} in \
             {record}"
        );
    }
}
