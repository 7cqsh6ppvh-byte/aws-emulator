// SPDX-License-Identifier: CC0-1.0

//! WHERE a recorded call came from: the `sourceIPAddress` every CloudTrail record carries.
//!
//! RULE: every record of a served call names the address the call came FROM — "the IP address
//! that the request was made from" — and it names it in both places a record is read: the
//! event history `LookupEvents` serves and the log file a logging trail delivers into its
//! bucket. The address is the CONNECTION's, so it is an IP literal and never a principal, a
//! header the client wrote or the text of an operation; the one record that carries something
//! else is the record of a call an AWS service made on a principal's behalf, which names that
//! service by its DNS name instead (pinned beside the renderer, in
//! `service_common::management_events`' own tests, because no operation of this service makes
//! such a call).
//!
//! It is a property of RECORDING a call rather than of any one operation, so the rows span
//! what that generalises over: which service served the call, the event CLASS its record falls
//! in (a control-plane call is a management event, a call on the contents of a pool is a data
//! event), the operation's read/write kind, and whether the caller signed the request at all —
//! the identity data plane is called with no credential, and a record of such a call names
//! where it came from exactly as a signed call's does.
//!
//! Three services are mounted on ONE engine, because the behaviour spans them: CloudTrail
//! holds the trail and decides the delivery, Amazon Cognito Identity serves the identity data
//! plane whose calls are the data events, and the object store is where the log files land —
//! read back through its own API, so a delivered record counts only if the object store itself
//! answers with it.

use std::io::Read;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::emulator::{cloudtrail_bucket_policy, TARGET_PREFIX};

/// The Region every call below is served in.
const REGION: &str = "us-east-1";

/// Amazon Cognito Identity's `X-Amz-Target` prefix (its model declares the service shape
/// `AWSCognitoIdentityService`) and the `eventSource` CloudTrail stamps on its records.
const COGNITO_TARGET_PREFIX: &str = "AWSCognitoIdentityService.";
const COGNITO_EVENT_SOURCE: &str = "cognito-identity.amazonaws.com";

/// This service's own `eventSource`.
const CLOUDTRAIL_EVENT_SOURCE: &str = "cloudtrail.amazonaws.com";

/// The two event classes a record falls in.
const MANAGEMENT_CATEGORY: &str = "Management";
const DATA_CATEGORY: &str = "Data";

/// The resource type an identity pool is named by in a selector's `resources.type` field.
const IDENTITY_POOL_TYPE: &str = "AWS::Cognito::IdentityPool";

/// The member a record names where its call came from.
const SOURCE_ADDRESS_MEMBER: &str = "sourceIPAddress";

/// The address a call that reached this emulator's own endpoint came from: the endpoint is a
/// loopback listener, and the core hands a handler nothing about the peer of a connection it
/// accepted, so that is where such a call came from
/// (`service_common::management_events::LOOPBACK_SOURCE_ADDRESS`, spelled out here so a wrong
/// constant in the implementation cannot make this suite pass).
const LOOPBACK: &str = "127.0.0.1";

/// The public login provider the fixture pool declares, and the token the data calls present
/// under it.
const LOGIN_PROVIDER: &str = "graph.facebook.com";
const LOGIN_TOKEN: &str = "provider-token-the-records-withhold";

/// The member a log file's document holds its records in, and what such a file's name ends
/// with.
const RECORDS_MEMBER: &str = "Records";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The bucket and the trail of this suite, and the key prefix that trail delivers under.
const BUCKET: &str = "source-address-log-bucket";
const TRAIL: &str = "source-address-trail";
const KEY_PREFIX: &str = "audit";

/// One row: a call that has to be recorded, and what its record must say about it.
struct Row {
    /// What the case is called in a failure.
    case: &'static str,
    /// The `eventSource` the record carries, which is the service that served the call.
    event_source: &'static str,
    /// The operation's own name, which is the record's `eventName`.
    event_name: &'static str,
    /// The class the record falls in.
    event_category: &'static str,
    /// Whether event history holds the record too: a data event is never event history
    /// ("data events are not logged by default when you create a trail"; a lookup serves
    /// management and Insights events).
    in_event_history: bool,
}

/// CloudTrail, Amazon Cognito Identity and the object store over one shared engine, with the
/// in-process callback a delivery reaches the object store through.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; the credential
        // scope is still carried, because it is what names the Region a call is served in.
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

    /// One `X-Amz-Target` RPC call, signed for this suite's Region or carrying no credential
    /// at all — which is how the identity data plane is called.
    async fn rpc(&self, signed: bool, signing_name: &str, target: &str, body: &Value) -> Value {
        let mut request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("x-amz-target", target)
            .header("content-type", "application/x-amz-json-1.1")
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"));
        if signed {
            request = request.header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{REGION}/{signing_name}/\
                     aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
                ),
            );
        }
        let request = request
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        assert_eq!(
            status, 200,
            "{target} must answer HTTP 200, got {status} with {parsed}"
        );
        parsed
    }

    /// One CloudTrail call, which a client makes with AWS credentials.
    async fn cloudtrail(&self, operation: &str, body: &Value) -> Value {
        self.rpc(
            true,
            "cloudtrail",
            &format!("{TARGET_PREFIX}{operation}"),
            body,
        )
        .await
    }

    /// One Amazon Cognito Identity call: `signed` for the pool ADMINISTRATION a client makes
    /// with AWS credentials, unsigned for the identity flow an end user makes holding none.
    async fn cognito(&self, signed: bool, operation: &str, body: &Value) -> Value {
        self.rpc(
            signed,
            "cognito-identity",
            &format!("{COGNITO_TARGET_PREFIX}{operation}"),
            body,
        )
        .await
    }

    /// The Amazon S3 client, over the same in-process callback the delivery uses, so the
    /// test's transport is the delivery's by construction.
    fn s3(&self) -> aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, REGION)
    }

    /// The log bucket, with the policy that lets CloudTrail deliver into it.
    async fn log_bucket(&self) {
        self.s3()
            .create_bucket()
            .bucket(BUCKET)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "setup: creating {BUCKET} must succeed, got {}",
                    ::aws_smithy_types::error::display::DisplayErrorContext(&error)
                )
            });
        self.s3()
            .put_bucket_policy()
            .bucket(BUCKET)
            .policy(cloudtrail_bucket_policy(BUCKET))
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "setup: policying {BUCKET} must succeed, got {}",
                    ::aws_smithy_types::error::display::DisplayErrorContext(&error)
                )
            });
    }

    /// Every record the trail has delivered, paired with the key of the file it came in.
    async fn delivered(&self) -> Vec<(String, Value)> {
        let area = format!(
            "{KEY_PREFIX}/AWSLogs/{}/CloudTrail/{REGION}/",
            engine::emulator_account_id()
        );
        let listed = self
            .s3()
            .list_objects_v2()
            .bucket(BUCKET)
            .prefix(&area)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "listing {BUCKET}/{area} must succeed, got {}",
                    ::aws_smithy_types::error::display::DisplayErrorContext(&error)
                )
            });
        let mut keys: Vec<String> = listed
            .contents()
            .iter()
            .filter_map(|object| object.key().map(str::to_string))
            .collect();
        keys.sort();
        let mut delivered = Vec::new();
        for key in keys {
            assert!(
                key.ends_with(LOG_FILE_SUFFIX),
                "a delivered log file must be named {LOG_FILE_SUFFIX}, got {key:?}"
            );
            let object = self
                .s3()
                .get_object()
                .bucket(BUCKET)
                .key(&key)
                .send()
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "reading {key} must succeed, got {}",
                        ::aws_smithy_types::error::display::DisplayErrorContext(&error)
                    )
                });
            let bytes = object
                .body
                .collect()
                .await
                .unwrap_or_else(|error| panic!("reading {key}'s body must succeed, got {error}"))
                .into_bytes()
                .to_vec();
            let mut document = String::new();
            flate2::read::GzDecoder::new(bytes.as_slice())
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
                delivered.push((key.clone(), record));
            }
        }
        delivered
    }

    /// Every record event history holds, as `LookupEvents` serves them: the parsed
    /// `CloudTrailEvent` document of each.
    async fn event_history(&self) -> Vec<Value> {
        let served = self
            .cloudtrail("LookupEvents", &json!({"MaxResults": 50}))
            .await;
        served["Events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|event| {
                let document = event["CloudTrailEvent"].as_str().unwrap_or_default();
                serde_json::from_str(document).unwrap_or_else(|error| {
                    panic!("a served CloudTrailEvent must be JSON, got {error}: {document}")
                })
            })
            .collect()
    }
}

/// The text `record` holds at `member`, or `""` for a record that holds none.
fn text(record: &Value, member: &str) -> String {
    record
        .get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The records of `records` that are the call `event_name` of `event_source`.
fn records_of<'a>(
    records: &'a [Value],
    event_source: &str,
    event_name: &str,
) -> Vec<&'a Value> {
    records
        .iter()
        .filter(|record| {
            text(record, "eventSource") == event_source && text(record, "eventName") == event_name
        })
        .collect()
}

/// The selectors that keep the account's MANAGEMENT events and admit the DATA events of the
/// identity-pool resource type — the pair that puts both classes in one delivery area.
fn both_categories() -> Value {
    json!([
        {
            "Name": "identity-pool data events",
            "FieldSelectors": [
                {"Field": "eventCategory", "Equals": [DATA_CATEGORY]},
                {"Field": "resources.type", "Equals": [IDENTITY_POOL_TYPE]},
            ],
        },
        {
            "Name": "management events",
            "FieldSelectors": [{"Field": "eventCategory", "Equals": [MANAGEMENT_CATEGORY]}],
        },
    ])
}

/// RULE: every record of a served call names the address that call came from, in event history
/// and in the log file a logging trail delivers alike.
#[tokio::test]
async fn every_record_names_the_address_its_call_came_from() {
    let emulator = Emulator::new();
    emulator.log_bucket().await;

    // One trail, delivering both classes into one area, logging before any of the calls below
    // is served.
    emulator
        .cloudtrail(
            "CreateTrail",
            &json!({
                "Name": TRAIL,
                "S3BucketName": BUCKET,
                "S3KeyPrefix": KEY_PREFIX,
                "IsMultiRegionTrail": false,
                "IncludeGlobalServiceEvents": false,
            }),
        )
        .await;
    let selectors = both_categories();
    emulator
        .cloudtrail(
            "PutEventSelectors",
            &json!({"TrailName": TRAIL, "AdvancedEventSelectors": &selectors}),
        )
        .await;
    emulator
        .cloudtrail("StartLogging", &json!({"Name": TRAIL}))
        .await;

    // The pool the data calls act on, and the calls themselves — a write and a read of the
    // account's own configuration, then the identity flow an end user runs holding no
    // credential at all.
    let created = emulator
        .cognito(
            true,
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": "source-address-pool",
                "AllowUnauthenticatedIdentities": true,
                "SupportedLoginProviders": {LOGIN_PROVIDER: "declared-app-id"},
            }),
        )
        .await;
    let pool_id = created["IdentityPoolId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateIdentityPool must answer an id, got {created}"))
        .to_string();
    emulator
        .cognito(
            true,
            "DescribeIdentityPool",
            &json!({"IdentityPoolId": &pool_id}),
        )
        .await;
    let minted = emulator
        .cognito(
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
        .unwrap_or_else(|| panic!("GetId must answer an IdentityId, got {minted}"))
        .to_string();
    emulator
        .cognito(
            false,
            "GetOpenIdToken",
            &json!({
                "IdentityId": &identity_id,
                "Logins": {LOGIN_PROVIDER: LOGIN_TOKEN},
            }),
        )
        .await;

    let delivered = emulator.delivered().await;
    let delivered_records: Vec<Value> = delivered
        .iter()
        .map(|(_, record)| record.clone())
        .collect();
    let history = emulator.event_history().await;

    // The rows: the services that served the calls, both event classes, both read/write kinds,
    // and a signed call beside an unsigned one.
    let rows = [
        Row {
            case: "a signed control-plane write of another service",
            event_source: COGNITO_EVENT_SOURCE,
            event_name: "CreateIdentityPool",
            event_category: MANAGEMENT_CATEGORY,
            in_event_history: true,
        },
        Row {
            case: "a signed control-plane read of another service",
            event_source: COGNITO_EVENT_SOURCE,
            event_name: "DescribeIdentityPool",
            event_category: MANAGEMENT_CATEGORY,
            in_event_history: true,
        },
        Row {
            case: "a signed control-plane write of this service",
            event_source: CLOUDTRAIL_EVENT_SOURCE,
            event_name: "StartLogging",
            event_category: MANAGEMENT_CATEGORY,
            in_event_history: true,
        },
        Row {
            case: "an unsigned data call that mints an identity",
            event_source: COGNITO_EVENT_SOURCE,
            event_name: "GetId",
            event_category: DATA_CATEGORY,
            in_event_history: false,
        },
        Row {
            case: "an unsigned data call that mints a token",
            event_source: COGNITO_EVENT_SOURCE,
            event_name: "GetOpenIdToken",
            event_category: DATA_CATEGORY,
            in_event_history: false,
        },
    ];

    for row in &rows {
        let case = row.case;
        let found = records_of(&delivered_records, row.event_source, row.event_name);
        let Some(record) = found.first() else {
            let names: Vec<String> = delivered_records
                .iter()
                .map(|record| text(record, "eventName"))
                .collect();
            panic!(
                "case {case:?}: expected a delivered record of {} by {}, got records of \
                 {names:?}",
                row.event_name, row.event_source
            );
        };
        assert_eq!(
            text(record, "eventCategory"),
            row.event_category,
            "case {case:?}: expected the {} class, got {record}",
            row.event_category
        );
        let actual = record.get(SOURCE_ADDRESS_MEMBER).cloned();
        assert_eq!(
            actual,
            Some(json!(LOOPBACK)),
            "case {case:?}: expected the delivered record to name {LOOPBACK:?} as the \
             address the call came from, got {actual:?} in {record}"
        );

        let served = records_of(&history, row.event_source, row.event_name);
        assert_eq!(
            !served.is_empty(),
            row.in_event_history,
            "case {case:?}: expected event history to hold the record == {}, got {} record(s)",
            row.in_event_history,
            served.len()
        );
        if let Some(record) = served.first() {
            let actual = record.get(SOURCE_ADDRESS_MEMBER).cloned();
            assert_eq!(
                actual,
                Some(json!(LOOPBACK)),
                "case {case:?}: expected the record event history serves to name \
                 {LOOPBACK:?} as the address the call came from, got {actual:?} in {record}"
            );
        }
    }

    // Every record carries the member, whatever call it is of: a reader that keys on where a
    // call came from finds it on all of them, and never a principal in its place.
    for (key, record) in &delivered {
        let address = text(record, SOURCE_ADDRESS_MEMBER);
        assert!(
            address.parse::<std::net::IpAddr>().is_ok(),
            "case \"every delivered record\": expected an IP literal at \
             {SOURCE_ADDRESS_MEMBER}, got {address:?} in {key}: {record}"
        );
    }
    for record in &history {
        let address = text(record, SOURCE_ADDRESS_MEMBER);
        assert!(
            address.parse::<std::net::IpAddr>().is_ok(),
            "case \"every record of event history\": expected an IP literal at \
             {SOURCE_ADDRESS_MEMBER}, got {address:?} in {record}"
        );
    }
}
