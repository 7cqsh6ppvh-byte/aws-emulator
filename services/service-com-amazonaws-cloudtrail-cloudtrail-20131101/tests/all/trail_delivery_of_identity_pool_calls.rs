// SPDX-License-Identifier: CC0-1.0

//! What ONE logging trail delivers for the calls of an identity pool: the account's
//! control-plane calls under the selectors a create gives it, and the calls on a pool's
//! CONTENTS once an advanced event selector names them.
//!
//! Three services are mounted on ONE engine, because the behaviour spans them: CloudTrail
//! holds the trail and decides the delivery, Amazon Cognito Identity serves the pool's
//! administration and its data plane, and the object store is where the log files land.
//! Every call goes over the wire the way a client makes it, and the bucket is created,
//! policied, listed and read through Amazon S3's OWN API over the same in-process callback a
//! handler uses — so a delivered log file counts only if the object store itself answers
//! with it.
//!
//! The rule under test: a trail that is logging delivers the record of EVERY management call
//! the account serves that its selectors admit — whichever service served it, and under the
//! selectors a create gives the trail, with no selector change at all — while a call on the
//! CONTENTS of a resource is delivered only while one of that trail's advanced event
//! selectors admits it. The neighbouring suites pin the two halves separately:
//! `trail_log_file_delivery_of_other_services` over the management calls of another service,
//! and `trail_log_file_delivery_of_data_events` over the identity data plane behind a
//! Data-only selector. What this one adds is the pair a consumer of a trail bucket actually
//! has: ONE trail, carrying no key prefix, whose own management records and whose selected
//! data records land in the same delivery area — so a reader of that area finds the
//! control-plane marker it uses as a positive control beside the data events it is looking
//! for.
//!
//! The rows span what the rule generalises over rather than the one call that motivated it:
//! which operation of the service served the call, that operation's read/write kind, and
//! whether the call is a management or a data event.

use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::emulator::TARGET_PREFIX;

/// The Region every call below is signed for — NOT the partition's leader Region, so the
/// single-Region trail covers these calls by being homed where they are served. It is the
/// Region the trail is homed in and so the Region its log files land under.
const REGION: &str = "us-west-2";

/// Amazon Cognito Identity's `X-Amz-Target` prefix (that service's model declares the
/// service shape `AWSCognitoIdentityService`) and its `sigv4Name`.
const COGNITO_TARGET_PREFIX: &str = "AWSCognitoIdentityService";
const COGNITO_SIGNING_NAME: &str = "cognito-identity";

/// Amazon Cognito user pools' `X-Amz-Target` prefix (that service's model declares the
/// service shape `AWSCognitoIdentityProviderService`) and its `sigv4Name`.
const USER_POOLS_TARGET_PREFIX: &str = "AWSCognitoIdentityProviderService";
const USER_POOLS_SIGNING_NAME: &str = "cognito-idp";

/// The user the fixture user pool signs in, and the password it signs in with.
const POOL_USER: &str = "delivery-user";
const POOL_PASSWORD: &str = "Delivery-Passw0rd!1";

/// The `eventSource` CloudTrail stamps on an Amazon Cognito Identity record
/// (`smithy_query(query="service_info")` on that service -> `endpointPrefix:
/// cognito-identity`).
const COGNITO_EVENT_SOURCE: &str = "cognito-identity.amazonaws.com";

/// The `eventCategory` of a control-plane call's record and of a call on a resource's
/// contents.
const MANAGEMENT_CATEGORY: &str = "Management";
const DATA_CATEGORY: &str = "Data";

/// The resource type an identity pool is named by in a record's `resources` and in an
/// advanced selector's `resources.type` field.
const IDENTITY_POOL_TYPE: &str = "AWS::Cognito::IdentityPool";

/// What CloudTrail writes in place of a value it withholds
/// (`service_common::management_events::HIDDEN_SENSITIVE_VALUE`).
const HIDDEN: &str = "HIDDEN_DUE_TO_SECURITY_REASONS";

/// The header a response names the request it answers in, lowercased as HTTP compares it.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The member a log file's document holds its records in.
const RECORDS_MEMBER: &str = "Records";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The login a user pool issued, as a client presents it to an identity pool: the provider
/// NAME the pool is known by (`GetId.Logins`: "Amazon Cognito user pool:
/// `cognito-idp.<region>.amazonaws.com/<YOUR_USER_POOL_ID>`"), the app client the sign-in was
/// made with, and the identity TOKEN itself — a secret by the model (`LoginsMap`'s value
/// targets the `@sensitive` `IdentityProviderToken`), so no delivered byte may carry it.
struct Login {
    provider: String,
    client_id: String,
    id_token: String,
}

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
            service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice
                ::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(
            service_com_amazonaws_s3_amazons3::EmulatedService::new(Arc::clone(&engine)),
        );
        let callback = EmbeddedEmulator::from_router(router.clone());
        Self { router, callback }
    }

    /// One `X-Amz-Target` RPC call signed for `signing_name`: its status, parsed body and
    /// the id it was answered under.
    async fn rpc(&self, signing_name: &str, target: &str, body: &Value) -> (u16, Answered) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 \
             Credential=AKIDEMULATOR/20260101/{REGION}/{signing_name}/aws4_request, \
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

    /// One Amazon Cognito Identity call that has to be served.
    async fn cognito(&self, case: &str, operation: &str, body: &Value) -> Answered {
        let (status, answered) = self
            .rpc(
                COGNITO_SIGNING_NAME,
                &format!("{COGNITO_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {operation}, got {status} with {}",
            answered.body
        );
        answered
    }

    /// One Amazon Cognito user pools call that has to be served.
    async fn user_pools(&self, case: &str, operation: &str, body: &Value) -> Answered {
        let (status, answered) = self
            .rpc(
                USER_POOLS_SIGNING_NAME,
                &format!("{USER_POOLS_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {operation}, got {status} with {}",
            answered.body
        );
        answered
    }

    /// A user pool with one password client and one confirmed user, signed in: the login a
    /// client of an identity pool fronted by that pool then presents.
    async fn user_pool_login(&self) -> Login {
        let created = self
            .user_pools("setup", "CreateUserPool", &json!({"PoolName": "delivery-pool"}))
            .await;
        let user_pool_id = created.body["UserPool"]["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateUserPool must answer an Id, got {}", created.body))
            .to_string();
        let client = self
            .user_pools(
                "setup",
                "CreateUserPoolClient",
                &json!({
                    "UserPoolId": &user_pool_id,
                    "ClientName": "delivery-client",
                    "GenerateSecret": false,
                    "ExplicitAuthFlows": ["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
                }),
            )
            .await;
        let client_id = client.body["UserPoolClient"]["ClientId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "CreateUserPoolClient must answer a ClientId, got {}",
                    client.body
                )
            })
            .to_string();
        self.user_pools(
            "setup",
            "AdminCreateUser",
            &json!({
                "UserPoolId": &user_pool_id,
                "Username": POOL_USER,
                "TemporaryPassword": "Temporary-Passw0rd!1",
                "MessageAction": "SUPPRESS",
            }),
        )
        .await;
        self.user_pools(
            "setup",
            "AdminSetUserPassword",
            &json!({
                "UserPoolId": &user_pool_id,
                "Username": POOL_USER,
                "Password": POOL_PASSWORD,
                "Permanent": true,
            }),
        )
        .await;
        let signed_in = self
            .user_pools(
                "setup",
                "InitiateAuth",
                &json!({
                    "ClientId": &client_id,
                    "AuthFlow": "USER_PASSWORD_AUTH",
                    "AuthParameters": {"USERNAME": POOL_USER, "PASSWORD": POOL_PASSWORD},
                }),
            )
            .await;
        let id_token = signed_in.body["AuthenticationResult"]["IdToken"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("InitiateAuth must answer an IdToken, got {}", signed_in.body)
            })
            .to_string();
        Login {
            provider: format!("cognito-idp.{REGION}.amazonaws.com/{user_pool_id}"),
            client_id,
            id_token,
        }
    }

    /// The Amazon S3 client, over the same in-process callback the delivery uses — built by
    /// the same shared constructor, so the test's transport is the delivery's by
    /// construction.
    fn s3(&self) -> aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, REGION)
    }

    /// Create `bucket` in this Region and attach the policy CloudTrail's own documentation
    /// states for a trail's destination: the ACL check on the bucket, and the object write
    /// scoped to the AREA the trail delivers into — `<bucket>/AWSLogs/<account-id>/*` — under
    /// the canned ACL the delivery carries.
    async fn log_bucket(&self, bucket: &str) {
        self.s3()
            .create_bucket()
            .bucket(bucket)
            .create_bucket_configuration(
                aws_sdk_s3::types::CreateBucketConfiguration::builder()
                    .location_constraint(aws_sdk_s3::types::BucketLocationConstraint::from(REGION))
                    .build(),
            )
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

    /// The records one delivered log file holds, read through `GetObject` and gunzipped.
    async fn records(&self, bucket: &str, key: &str) -> Vec<Value> {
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
            body.get(..2),
            Some([0x1f, 0x8b].as_slice()),
            "{key} must be a gzip stream, got the first bytes {:?}",
            body.get(..2)
        );
        let mut document = String::new();
        flate2::read::GzDecoder::new(body.as_ref())
            .read_to_string(&mut document)
            .unwrap_or_else(|error| panic!("{key} must gunzip, got {error}"));
        let parsed: Value = serde_json::from_str(&document)
            .unwrap_or_else(|error| panic!("{key} must gunzip to JSON, got {error}"));
        parsed
            .get(RECORDS_MEMBER)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| panic!("{key} must hold {RECORDS_MEMBER}, got {parsed}"))
    }

    /// Every record the trail delivered into its area, with the key each one arrived in.
    async fn delivered(&self, bucket: &str) -> Vec<(String, Value)> {
        let mut delivered = Vec::new();
        for key in self.keys_under(bucket, &delivery_area()).await {
            for record in self.records(bucket, &key).await {
                delivered.push((key.clone(), record));
            }
        }
        delivered
    }
}

/// The account every trail, bucket, pool and record below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The area a trail carrying NO key prefix delivers this Region's calls into, which is where
/// a consumer of that trail lists its files:
/// `AWSLogs/<account-id>/CloudTrail/<region>/`.
fn delivery_area() -> String {
    format!(
        "{LOG_FILE_ROOT_SEGMENT}/{}/{LOG_FILE_SERVICE_SEGMENT}/{REGION}/",
        account()
    )
}

/// The ARN of the identity pool `pool_id`, which is how a record names the resource a data
/// call acted on and how a client addresses the pool in a tagging call.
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

/// The two advanced event selectors a client installs to log identity-pool DATA events
/// beside the account's management events: the `Data` category with the pool resource type,
/// and the `Management` category on its own.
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

/// Create one identity pool trusting the fixture user pool, answering its id.
async fn identity_pool(emulator: &Emulator, name: &str, login: &Login) -> String {
    let created = emulator
        .cognito(
            "setup",
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": name,
                "AllowUnauthenticatedIdentities": false,
                "CognitoIdentityProviders": [{
                    "ProviderName": &login.provider,
                    "ClientId": &login.client_id,
                }],
            }),
        )
        .await;
    created.body["IdentityPoolId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateIdentityPool must answer an IdentityPoolId, got {}", created.body))
        .to_string()
}

/// The two calls of the identity flow against `pool_id`, answering the id each was answered
/// under: mint the identity, then mint its OpenID token, both presenting the user pool's
/// token under its provider name.
async fn identity_flow(
    emulator: &Emulator,
    case: &str,
    pool_id: &str,
    login: &Login,
) -> Vec<(String, String)> {
    let minted = emulator
        .cognito(
            case,
            "GetId",
            &json!({
                "IdentityPoolId": pool_id,
                "Logins": {&login.provider: &login.id_token},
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
                "Logins": {&login.provider: &login.id_token},
            }),
        )
        .await;
    vec![
        ("GetId".to_string(), minted.request_id),
        ("GetOpenIdToken".to_string(), exchanged.request_id),
    ]
}

/// The record delivered for the call answered as `request_id`, or `None` when the trail
/// delivered none.
fn record_of<'a>(
    delivered: &'a [(String, Value)],
    request_id: &str,
) -> Option<&'a (String, Value)> {
    delivered
        .iter()
        .find(|(_, record)| text(record, "requestID") == request_id)
}

/// RULE: one logging trail delivers the record of every management call of the account its
/// selectors admit — under the selectors a create gives it, with no selector change — and
/// delivers a call on a pool's CONTENTS only once one of its advanced event selectors names
/// that class, each record carrying its category, the resource it acted on and the
/// redaction of every secret the call presented.
#[tokio::test]
async fn one_trail_delivers_identity_pool_management_calls_and_selected_data_calls() {
    let emulator = Emulator::new();
    let bucket = "identity-pool-trail-delivery";
    let trail = "identity-pool-trail";
    emulator.log_bucket(bucket).await;

    // The trail: no key prefix at all, and the selectors a create gives it — "trails created
    // without specific event selectors will be configured to log all read and write
    // management events, and no data events", which is what a client reads back first.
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
    let default_selectors = emulator
        .cloudtrail("setup", "GetEventSelectors", &json!({"TrailName": trail}))
        .await;
    assert_eq!(
        default_selectors.body["EventSelectors"][0]["DataResources"],
        json!([]),
        "case \"a trail created with default selectors\": expected no data resource, got {}",
        default_selectors.body
    );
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

    let login = emulator.user_pool_login().await;
    let withheld_pool = identity_pool(&emulator, "delivery-withheld", &login).await;
    let selected_pool = identity_pool(&emulator, "delivery-selected", &login).await;

    // The MANAGEMENT leg, under the selectors the create gave the trail: a table of this
    // service's control-plane calls, differing along the operation and along its read/write
    // kind, each of which has to be delivered into the trail's area.
    // (case, operation, request, the operation's own read/write kind)
    let management: Vec<(&str, &str, Value, bool)> = vec![
        (
            "a tagging write on a pool",
            "TagResource",
            json!({
                "ResourceArn": pool_arn(&selected_pool),
                "Tags": {"delivery": "management-marker"},
            }),
            false,
        ),
        (
            "a read of a pool's configuration",
            "DescribeIdentityPool",
            json!({"IdentityPoolId": &selected_pool}),
            true,
        ),
        (
            "a read of the pool's tags",
            "ListTagsForResource",
            json!({"ResourceArn": pool_arn(&selected_pool)}),
            true,
        ),
        (
            "a write that takes a tag off again",
            "UntagResource",
            json!({
                "ResourceArn": pool_arn(&selected_pool),
                "TagKeys": ["delivery"],
            }),
            false,
        ),
    ];
    let marked_at = SystemTime::now();
    let mut management_ids: Vec<(&str, &str, bool, String)> = Vec::new();
    for (case, operation, request, read_only) in &management {
        let answered = emulator.cognito(case, operation, request).await;
        assert!(
            !answered.request_id.is_empty(),
            "case {case:?}: the answer must name the request it answers, got {}",
            answered.body
        );
        management_ids.push((case, operation, *read_only, answered.request_id));
    }

    let delivered = emulator.delivered(bucket).await;
    for (case, operation, read_only, request_id) in &management_ids {
        let Some((key, record)) = record_of(&delivered, request_id) else {
            let names: Vec<String> = delivered
                .iter()
                .map(|(_, record)| text(record, "eventName"))
                .collect();
            panic!(
                "case {case:?}: expected a delivered record of the {operation} answered as \
                 {request_id:?}, got records of {names:?}"
            );
        };
        assert_eq!(
            (
                text(record, "eventName").as_str(),
                text(record, "eventSource").as_str(),
                text(record, "eventCategory").as_str(),
            ),
            (*operation, COGNITO_EVENT_SOURCE, MANAGEMENT_CATEGORY),
            "case {case:?}: expected the management record of {operation} by \
             {COGNITO_EVENT_SOURCE}, got {record}"
        );
        assert_eq!(
            (record.get("managementEvent"), record.get("readOnly")),
            (Some(&json!(true)), Some(&json!(read_only))),
            "case {case:?}: expected a management event of readOnly {read_only}, got {record}"
        );
        assert_eq!(
            (
                text(record, "awsRegion").as_str(),
                text(record, "recipientAccountId").as_str(),
            ),
            (REGION, account().as_str()),
            "case {case:?}: expected the account's own record of this Region, got {record}"
        );
        assert!(
            key.starts_with(&delivery_area()) && key.ends_with(LOG_FILE_SUFFIX),
            "case {case:?}: expected the record in a {LOG_FILE_SUFFIX} file of the trail's \
             area {:?}, got {key:?}",
            delivery_area()
        );
    }

    // A trail that has delivered reports the delivery, at or after the instant of the calls
    // it delivered, and reports no delivery error.
    let status = emulator
        .cloudtrail("the delivery report", "GetTrailStatus", &json!({"Name": trail}))
        .await;
    let delivered_at = status
        .body
        .get("LatestDeliveryTime")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| {
            panic!(
                "case \"a trail that has delivered\": expected a LatestDeliveryTime, got {}",
                status.body
            )
        });
    let marked_at_epoch = marked_at
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs_f64();
    assert!(
        delivered_at >= marked_at_epoch.floor(),
        "case \"a trail that has delivered\": expected LatestDeliveryTime at or after the \
         marker's instant {marked_at_epoch}, got {delivered_at}"
    );
    assert_eq!(
        status.body.get("LatestDeliveryError"),
        None,
        "case \"a trail that has delivered\": expected no delivery error, got {}",
        status.body
    );

    // The WITHHELD leg: the identity flow of the first pool, while the trail still carries
    // the selectors its create gave it — which log no data event at all.
    let withheld =
        identity_flow(&emulator, "a data call no selector names", &withheld_pool, &login).await;
    let delivered = emulator.delivered(bucket).await;
    for (operation, request_id) in &withheld {
        assert!(
            record_of(&delivered, request_id).is_none(),
            "case \"a data call no selector names\": expected the {operation} answered as \
             {request_id:?} delivered nowhere, got {:?}",
            record_of(&delivered, request_id).map(|(key, _)| key.clone())
        );
    }

    // The selector that names identity-pool data events, beside the one that keeps the
    // account's management events — accepted, echoed and read back verbatim.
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
        read.body.get("AdvancedEventSelectors"),
        Some(&selectors),
        "case \"the identity-pool data selector\": expected GetEventSelectors to report it \
         verbatim, got {}",
        read.body
    );
    assert_eq!(
        read.body.get("EventSelectors"),
        None,
        "case \"the identity-pool data selector\": expected no basic EventSelectors beside \
         it, got {}",
        read.body
    );

    // The DELIVERED leg: the identical two calls against the pool the selector now names.
    let selected = identity_flow(
        &emulator,
        "a data call the selector names",
        &selected_pool,
        &login,
    )
    .await;
    // ...and one more management call after the selector change, which the Management
    // selector keeps delivering.
    let marker = emulator
        .cognito(
            "a management marker after the selector change",
            "TagResource",
            &json!({
                "ResourceArn": pool_arn(&withheld_pool),
                "Tags": {"delivery": "second-marker"},
            }),
        )
        .await;

    let delivered = emulator.delivered(bucket).await;
    for (operation, request_id) in &selected {
        let Some((key, record)) = record_of(&delivered, request_id) else {
            let names: Vec<String> = delivered
                .iter()
                .map(|(_, record)| text(record, "eventName"))
                .collect();
            panic!(
                "case \"a data call the selector names\": expected a delivered record of the \
                 {operation} answered as {request_id:?}, got records of {names:?}"
            );
        };
        assert_eq!(
            (
                text(record, "eventName").as_str(),
                text(record, "eventSource").as_str(),
                text(record, "eventCategory").as_str(),
            ),
            (operation.as_str(), COGNITO_EVENT_SOURCE, DATA_CATEGORY),
            "case \"a data call the selector names\": expected the data record of {operation} \
             by {COGNITO_EVENT_SOURCE}, got {record}"
        );
        assert_eq!(
            record.get("managementEvent"),
            Some(&json!(false)),
            "case \"a data call the selector names\": a data event is no management event, \
             got {record}"
        );
        assert_eq!(
            (
                record.pointer("/resources/0/type"),
                record.pointer("/resources/0/ARN"),
                record.pointer("/resources/0/accountId"),
            ),
            (
                Some(&json!(IDENTITY_POOL_TYPE)),
                Some(&json!(pool_arn(&selected_pool))),
                Some(&json!(account())),
            ),
            "case \"a data call the selector names\": expected the pool the call addressed as \
             the record's resource, got {record}"
        );
        // `logins` stays a MAP: the provider-name key is kept and only the token it carried
        // is withheld.
        assert_eq!(
            record
                .pointer("/requestParameters/logins")
                .and_then(Value::as_object)
                .and_then(|logins| logins.get(&login.provider)),
            Some(&json!(HIDDEN)),
            "case \"a data call the selector names\": expected the token presented under {:?} \
             withheld under its own key, got {record}",
            login.provider
        );
        assert!(
            key.starts_with(&delivery_area()) && key.ends_with(LOG_FILE_SUFFIX),
            "case \"a data call the selector names\": expected the record in a \
             {LOG_FILE_SUFFIX} file of the trail's area, got {key:?}"
        );
    }
    assert!(
        record_of(&delivered, &marker.request_id).is_some(),
        "case \"a management marker after the selector change\": expected the TagResource \
         answered as {:?} delivered, got records of {:?}",
        marker.request_id,
        delivered
            .iter()
            .map(|(_, record)| text(record, "eventName"))
            .collect::<Vec<String>>()
    );
    // The calls made BEFORE the selector was installed are still delivered nowhere: a
    // selector change does not deliver a record retroactively.
    for (operation, request_id) in &withheld {
        assert!(
            record_of(&delivered, request_id).is_none(),
            "case \"a data call no selector named, once the selector changed\": expected the \
             {operation} answered as {request_id:?} delivered nowhere, got it delivered"
        );
    }
    // No secret the flow presented reaches a delivered file.
    let written = delivered
        .iter()
        .map(|(_, record)| record.to_string())
        .collect::<Vec<String>>()
        .join("\n");
    assert!(
        !written.contains(&login.id_token),
        "case \"a delivered record\": no file may carry the token {:?}, got {written}",
        login.id_token
    );

    // ...and a data event is not event history: a lookup over this service's events reports
    // the management calls and none of the data ones.
    let looked_up = emulator
        .cloudtrail(
            "the lookup",
            "LookupEvents",
            &json!({
                "LookupAttributes": [{
                    "AttributeKey": "EventSource",
                    "AttributeValue": COGNITO_EVENT_SOURCE,
                }],
            }),
        )
        .await;
    let names: Vec<String> = looked_up
        .body
        .get("Events")
        .and_then(Value::as_array)
        .map(|events| events.iter().map(|event| text(event, "EventName")).collect())
        .unwrap_or_default();
    assert!(
        names.iter().any(|name| name == "TagResource"),
        "case \"the lookup\": a management call IS event history, got {names:?}"
    );
    for absent in ["GetId", "GetOpenIdToken"] {
        assert!(
            !names.iter().any(|name| name == absent),
            "case \"the lookup\": a data event reaches no event history, got {names:?}"
        );
    }
}
