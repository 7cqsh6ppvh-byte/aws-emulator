// SPDX-License-Identifier: CC0-1.0

//! What ONE trail delivers into its bucket's own ROOT on the emulator a customer STARTS: the
//! binary, on its own port, with request authentication on, reached over TLS with SigV4-signed
//! calls — and, for the identity data plane, with no credential at all.
//!
//! RULE: while a trail is logging, a served call is delivered into that trail's delivery area
//! exactly when the trail's selectors in force admit its CLASS — every MANAGEMENT call under
//! the selectors a create gives the trail and with no selector change at all, and a call on the
//! CONTENTS of a resource only while one of the trail's selectors names DATA events of that
//! resource type — each as one object under
//! `AWSLogs/<account>/CloudTrail/<region>/YYYY/MM/DD/`.
//!
//! The rows are the four combinations the rule generalises over: the two CLASSES of call
//! (identity-pool administration, and the identity flow that acts on a pool's contents) under
//! each of the two SELECTOR states (a create's own, and an advanced pair naming the `Data`
//! category of the identity-pool resource type beside the `Management` one). Each row is read
//! as the NUMBER of objects the served calls added to the area, against the baseline the area
//! grows by on its own: listing a trail's delivery area is itself a bucket-level management
//! call that the trail logs, so every look adds the record of that look, and what a row
//! measures is the growth BEYOND it. That makes a row detect a withheld delivery and a
//! spurious one alike.
//!
//! A trail carrying NO key prefix is the instrument, so the whole bucket is that one trail's
//! and both classes land in one area — the position a consumer that pointed a trail at a bucket
//! is in. One look is enough per row: the delivery is made while the call is being served, so a
//! caller holding the response holds it after the object was written.
//!
//! What each delivered RECORD carries — the category, the `managementEvent` flag, the resource
//! it names, the account, and the redaction of every secret the call presented — is pinned where
//! a gunzip reader lives, in the CloudTrail crate's own
//! `tests/all/trail_delivery_of_identity_pool_calls.rs`. `core/router/Cargo.toml` is a pinned
//! path in this repository, so this test crate can take no decompressor: a delivered file is
//! asserted here by its key layout and by the gzip stream's own first bytes, and the record
//! itself is read through the one reader that serves it as text — this service's own
//! `LookupEvents`, which also has to carry the management marker and NONE of the data events.
//!
//! The started binary is driven through the harness this test crate publishes for exactly that
//! ([`crate::cfn_deployed_pipeline_on_a_started_emulator::Started`]), so how the emulator is
//! started, trusted and signed for is stated once for every suite that starts it.

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::elements;

/// The account every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`), which owns
/// the bucket, the pools and the trail, and names every delivered log file's prefix.
const ACCOUNT: &str = "000000000000";

/// The bucket the trail delivers into at the bucket's own root — the trail a client creates
/// when it states no `S3KeyPrefix` — and the trail's name.
const BUCKET: &str = "identity-pool-trail-delivery-at-the-root";
const TRAIL: &str = "identity-pool-trail-delivery-at-the-root";

/// The `X-Amz-Target` prefix of each service called below, and the `awsJson1_1` content type
/// all three speak.
const CLOUDTRAIL_TARGET_PREFIX: &str = "CloudTrail_20131101.";
const IDENTITY_TARGET_PREFIX: &str = "AWSCognitoIdentityService.";
const USER_POOLS_TARGET_PREFIX: &str = "AWSCognitoIdentityProviderService.";
const JSON_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// The `eventCategory` values an advanced event selector pins a trail's events by, and the
/// resource type an identity pool is named by in a record's `resources` and in a selector's
/// `resources.type` field.
const DATA_CATEGORY: &str = "Data";
const MANAGEMENT_CATEGORY: &str = "Management";
const IDENTITY_POOL_TYPE: &str = "AWS::Cognito::IdentityPool";

/// The `eventSource` CloudTrail stamps on an Amazon Cognito Identity record (that service's
/// model declares the endpoint prefix `cognito-identity`).
const COGNITO_EVENT_SOURCE: &str = "cognito-identity.amazonaws.com";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The first two bytes of a gzip stream, which is what a delivered log file is.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// The user the fixture user pool signs in, and the password it signs in with.
const POOL_USER: &str = "root-delivery-user";
const POOL_PASSWORD: &str = "Delivery-Passw0rd!1";

/// The login a user pool issued, as a client presents it to an identity pool: the provider
/// NAME the pool is known by, the app client the sign-in was made with, and the identity token
/// itself.
struct Login {
    provider: String,
    client_id: String,
    id_token: String,
}

/// The emulator this suite starts, with the calls it makes on it.
struct Account<'a> {
    started: &'a Started,
}

impl Account<'_> {
    /// One SIGNED `awsJson1_1` call that has to be served.
    fn served(&self, signing_name: &str, target: &str, operation: &str, body: &Value) -> Value {
        let (status, text) = self.started.rpc(
            signing_name,
            &format!("{target}{operation}"),
            JSON_CONTENT_TYPE,
            body,
        );
        assert_eq!(
            status, 200,
            "{signing_name} {operation} must answer 200, got {status} with {text}; the log:\n{}",
            self.started.log()
        );
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// One CloudTrail call that has to be served.
    fn cloudtrail(&self, operation: &str, body: &Value) -> Value {
        self.served("cloudtrail", CLOUDTRAIL_TARGET_PREFIX, operation, body)
    }

    /// One SIGNED Cognito Identity call — the identity-pool administration, which a client
    /// makes with AWS developer credentials.
    fn identity(&self, operation: &str, body: &Value) -> Value {
        self.served("cognito-identity", IDENTITY_TARGET_PREFIX, operation, body)
    }

    /// One Amazon Cognito user pools call.
    fn user_pools(&self, operation: &str, body: &Value) -> Value {
        self.served("cognito-idp", USER_POOLS_TARGET_PREFIX, operation, body)
    }

    /// One UNSIGNED Cognito Identity call, carrying no credential at all — the way an end user
    /// holding no AWS credential makes a call of the identity flow, whose model marks it
    /// `@optionalAuth`.
    fn identity_anonymously(&self, operation: &str, body: &Value) -> Value {
        let (status, text) = self.started.unsigned(
            &self.started.authority(),
            "POST",
            "/",
            &[
                ("content-type", JSON_CONTENT_TYPE),
                (
                    "x-amz-target",
                    &format!("{IDENTITY_TARGET_PREFIX}{operation}"),
                ),
            ],
            body.to_string().into_bytes(),
        );
        assert_eq!(
            status, 200,
            "an unsigned Cognito Identity {operation} must answer 200, got {status} with \
             {text}; the log:\n{}",
            self.started.log()
        );
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// One Amazon S3 call that has to succeed, answered as its body text.
    fn s3(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> String {
        let (status, text) = self.started.call("s3", method, path, headers, body);
        assert!(
            (200..300).contains(&status),
            "s3 {method} {path} must succeed, got {status} with {text}; the log:\n{}",
            self.started.log()
        );
        text
    }

    /// The log bucket, tagged and carrying the policy CloudTrail's own documentation states for
    /// a trail's destination: the ACL check on the bucket, and the object write under the
    /// account's own log prefix with the bucket-owner-full-control condition.
    fn log_bucket(&self) {
        self.s3(
            "PUT",
            &format!("/{BUCKET}"),
            &[("content-type", "application/xml")],
            Vec::new(),
        );
        let tagging = "<Tagging><TagSet><Tag><Key>purpose</Key>\
                       <Value>trail-logs</Value></Tag></TagSet></Tagging>";
        self.s3(
            "PUT",
            &format!("/{BUCKET}?tagging"),
            &[("content-type", "application/xml")],
            tagging.as_bytes().to_vec(),
        );
        let policy = json!({
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Sid": "AWSCloudTrailAclCheck",
                    "Effect": "Allow",
                    "Principal": { "Service": "cloudtrail.amazonaws.com" },
                    "Action": "s3:GetBucketAcl",
                    "Resource": format!("arn:aws:s3:::{BUCKET}"),
                },
                {
                    "Sid": "AWSCloudTrailWrite",
                    "Effect": "Allow",
                    "Principal": { "Service": "cloudtrail.amazonaws.com" },
                    "Action": "s3:PutObject",
                    "Resource":
                        format!("arn:aws:s3:::{BUCKET}/{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/*"),
                    "Condition": {
                        "StringEquals": { "s3:x-amz-acl": "bucket-owner-full-control" },
                    },
                },
            ],
        })
        .to_string();
        self.s3(
            "PUT",
            &format!("/{BUCKET}?policy"),
            &[("content-type", "application/json")],
            policy.into_bytes(),
        );
    }

    /// Every object key the bucket holds under the trail's delivery area for this Region's
    /// calls, as Amazon S3's own list reports them.
    fn delivered_keys(&self) -> Vec<String> {
        let listed = self.s3(
            "GET",
            &format!("/{BUCKET}?list-type=2&prefix={}", delivery_area()),
            &[],
            Vec::new(),
        );
        let mut keys = elements(&listed, "Key");
        keys.sort();
        keys
    }

    /// How many objects that area holds.
    fn delivered_count(&self) -> usize {
        self.delivered_keys().len()
    }

    /// A user pool with one password client and one confirmed user, and the ID token that
    /// user's sign-in answers.
    fn user_pool_login(&self) -> Login {
        let created = self.user_pools("CreateUserPool", &json!({ "PoolName": "root-delivery" }));
        let pool_id = created["UserPool"]["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateUserPool must report an Id, got {created}"))
            .to_string();
        let client = self.user_pools(
            "CreateUserPoolClient",
            &json!({
                "UserPoolId": pool_id,
                "ClientName": "root-delivery-client",
                "GenerateSecret": false,
                "ExplicitAuthFlows": ["ALLOW_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"],
            }),
        );
        let client_id = client["UserPoolClient"]["ClientId"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateUserPoolClient must report a ClientId, got {client}"))
            .to_string();
        self.user_pools(
            "AdminCreateUser",
            &json!({
                "UserPoolId": pool_id,
                "Username": POOL_USER,
                "TemporaryPassword": "Temporary-Passw0rd!1",
                "MessageAction": "SUPPRESS",
            }),
        );
        self.user_pools(
            "AdminSetUserPassword",
            &json!({
                "UserPoolId": pool_id,
                "Username": POOL_USER,
                "Password": POOL_PASSWORD,
                "Permanent": true,
            }),
        );
        let signed_in = self.user_pools(
            "InitiateAuth",
            &json!({
                "ClientId": client_id,
                "AuthFlow": "USER_PASSWORD_AUTH",
                "AuthParameters": { "USERNAME": POOL_USER, "PASSWORD": POOL_PASSWORD },
            }),
        );
        let id_token = signed_in["AuthenticationResult"]["IdToken"]
            .as_str()
            .unwrap_or_else(|| panic!("InitiateAuth must report an IdToken, got {signed_in}"))
            .to_string();
        // "Amazon Cognito user pool: `cognito-idp.<region>.amazonaws.com/<YOUR_USER_POOL_ID>`"
        // — the provider name Cognito Identity's model publishes for a user pool.
        Login {
            provider: format!("cognito-idp.{REGION}.amazonaws.com/{pool_id}"),
            client_id,
            id_token,
        }
    }

    /// One identity pool that admits no unauthenticated identity and trusts the fixture user
    /// pool, answering the pool's id.
    fn identity_pool(&self, name: &str, login: &Login) -> String {
        let created = self.identity(
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": name,
                "AllowUnauthenticatedIdentities": false,
                "CognitoIdentityProviders": [
                    { "ProviderName": &login.provider, "ClientId": &login.client_id },
                ],
            }),
        );
        created["IdentityPoolId"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateIdentityPool must report an id, got {created}"))
            .to_string()
    }

    /// The two calls of the identity flow against one pool, made anonymously with the login
    /// the user pool issued: mint the identity, then mint its OpenID token.
    fn identity_flow(&self, identity_pool_id: &str, login: &Login) {
        let minted = self.identity_anonymously(
            "GetId",
            &json!({
                "IdentityPoolId": identity_pool_id,
                "Logins": { &login.provider: &login.id_token },
            }),
        );
        let identity_id = minted["IdentityId"]
            .as_str()
            .unwrap_or_else(|| panic!("GetId must report an IdentityId, got {minted}"))
            .to_string();
        self.identity_anonymously(
            "GetOpenIdToken",
            &json!({
                "IdentityId": identity_id,
                "Logins": { &login.provider: &login.id_token },
            }),
        );
    }

    /// Tag one identity pool — a MANAGEMENT call of this service.
    fn tag_pool(&self, identity_pool_id: &str, marker: &str) {
        self.identity(
            "TagResource",
            &json!({
                "ResourceArn": pool_arn(identity_pool_id),
                "Tags": { "delivery": marker },
            }),
        );
    }
}

/// The ARN of one identity pool of this account, as the template the service publishes lays it
/// out.
fn pool_arn(identity_pool_id: &str) -> String {
    format!("arn:aws:cognito-identity:{REGION}:{ACCOUNT}:identitypool/{identity_pool_id}")
}

/// The delivery area of a trail carrying NO key prefix: where a consumer of the bucket looks
/// for the files of this Region's calls.
fn delivery_area() -> String {
    format!("{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/{LOG_FILE_SERVICE_SEGMENT}/{REGION}/")
}

/// The advanced event selectors a client installs to log identity-pool DATA events beside the
/// account's management events, as `AdvancedEventSelector` carries them.
fn identity_pool_and_management_selectors() -> Value {
    json!([
        {
            "Name": "identity-pool-data",
            "FieldSelectors": [
                { "Field": "eventCategory", "Equals": [DATA_CATEGORY] },
                { "Field": "resources.type", "Equals": [IDENTITY_POOL_TYPE] },
            ],
        },
        {
            "Name": "management",
            "FieldSelectors": [
                { "Field": "eventCategory", "Equals": [MANAGEMENT_CATEGORY] },
            ],
        },
    ])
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
fn a_trail_at_the_bucket_root_delivers_each_class_of_call_its_selectors_admit() {
    let started = Started::start();
    let account = Account { started: &started };

    // The pools of the account, each trusting the user pool that signs its users in: one
    // addressed while no selector names identity-pool data events, one addressed after.
    let login = account.user_pool_login();
    let withheld_pool = account.identity_pool("root-delivery-withheld", &login);
    let selected_pool = account.identity_pool("root-delivery-selected", &login);

    account.log_bucket();

    // The trail: no key prefix at all, so its delivery area is the bucket's own root, and the
    // selectors a create gives it — "trails created without specific event selectors will be
    // configured to log all read and write management events, and no data events".
    let created = account.cloudtrail(
        "CreateTrail",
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
    let default_selectors =
        account.cloudtrail("GetEventSelectors", &json!({ "TrailName": &trail_arn }));
    assert_eq!(
        default_selectors["EventSelectors"][0]["DataResources"],
        json!([]),
        "case \"a trail created with default selectors\": expected no data resource, got \
         {default_selectors}"
    );
    assert_eq!(
        default_selectors.get("AdvancedEventSelectors"),
        None,
        "case \"a trail created with default selectors\": expected no AdvancedEventSelectors \
         member, got {default_selectors}"
    );
    account.cloudtrail("StartLogging", &json!({ "Name": &trail_arn }));
    let status = account.cloudtrail("GetTrailStatus", &json!({ "Name": &trail_arn }));
    assert_eq!(
        status["IsLogging"],
        json!(true),
        "case \"a started trail\": it must report it is logging, got {status}; the log:\n{}",
        started.log()
    );

    // The BASELINE the area grows by on its own: listing a trail's delivery area is a
    // bucket-level management call that the trail logs, so the record of one look is found by
    // the next one. Two consecutive looks with nothing served between them measure it, and every
    // row below is read against it.
    let first = account.delivered_count();
    let second = account.delivered_count();
    let baseline = second.saturating_sub(first);
    assert_eq!(
        baseline, 1,
        "case \"two looks with nothing served between them\": listing the area is one \
         bucket-level management call that the trail logs, so the area must grow by exactly \
         one file between two looks, got {first} then {second}; the log:\n{}",
        started.log()
    );

    // The rows: each CLASS of call under each SELECTOR state, read as the number of objects the
    // served calls added beyond the baseline.
    //
    // (the case, the calls served, how many files they must deliver)
    enum Served {
        /// One management call of the identity-pool administration.
        Management(&'static str),
        /// The two calls of the identity flow against one pool.
        IdentityFlow(&'static str),
    }
    let rows: Vec<(&str, Served, usize)> = vec![
        (
            "a management call under the selectors a create gives a trail",
            Served::Management("management-marker"),
            1,
        ),
        (
            "the identity flow while the trail's selectors name no data event",
            Served::IdentityFlow("withheld"),
            0,
        ),
    ];
    let later_rows: Vec<(&str, Served, usize)> = vec![
        (
            "the identity flow once a selector names identity-pool data events",
            Served::IdentityFlow("selected"),
            2,
        ),
        (
            "a management call once the advanced Management selector is in force",
            Served::Management("second-management-marker"),
            1,
        ),
    ];

    let serve_row = |case: &str, served: &Served, expected: usize| {
        let before = account.delivered_count();
        match served {
            Served::Management(marker) => account.tag_pool(&selected_pool, marker),
            Served::IdentityFlow("withheld") => account.identity_flow(&withheld_pool, &login),
            Served::IdentityFlow(_) => account.identity_flow(&selected_pool, &login),
        }
        // ONE look: the delivery is made while the call is being served, so the response the
        // caller already holds was answered after the object was written.
        let after = account.delivered_count();
        let delivered = after.saturating_sub(before + baseline);
        assert_eq!(
            (after, delivered),
            (before + baseline + expected, expected),
            "case {case:?}: expected {expected} delivered file(s) beyond the baseline \
             {baseline}, got the area at {after} from {before}; the log:\n{}",
            started.log()
        );
    };

    for (case, served, expected) in &rows {
        serve_row(case, served, *expected);
    }

    // A trail that has delivered reports when it last did, and reports no delivery error.
    let status = account.cloudtrail("GetTrailStatus", &json!({ "Name": &trail_arn }));
    assert!(
        status["LatestDeliveryTime"].is_number(),
        "case \"a trail that has delivered\": expected a LatestDeliveryTime, got {status}"
    );
    assert_eq!(
        status.get("LatestDeliveryError"),
        None,
        "case \"a trail that has delivered\": expected no LatestDeliveryError member, got \
         {status}"
    );

    // The selectors that name identity-pool data events beside the management ones, read back
    // verbatim and in place of the basic selectors rather than beside them.
    let naming = identity_pool_and_management_selectors();
    let put = account.cloudtrail(
        "PutEventSelectors",
        &json!({ "TrailName": &trail_arn, "AdvancedEventSelectors": naming }),
    );
    assert_eq!(
        put["AdvancedEventSelectors"], naming,
        "case \"the identity-pool data selector\": PutEventSelectors must echo it, got {put}"
    );
    let read = account.cloudtrail("GetEventSelectors", &json!({ "TrailName": &trail_arn }));
    assert_eq!(
        read["AdvancedEventSelectors"], naming,
        "case \"the identity-pool data selector\": GetEventSelectors must report it verbatim, \
         got {read}"
    );
    assert_eq!(
        read.get("EventSelectors"),
        None,
        "case \"the identity-pool data selector\": GetEventSelectors must no longer report \
         EventSelectors, got {read}"
    );

    for (case, served, expected) in &later_rows {
        serve_row(case, served, *expected);
    }

    // The two classes reach two different readers: event history carries the MANAGEMENT calls
    // and no data event at all, and the record it holds is the document the trail delivered —
    // with the secret the identity flow presented in neither.
    let looked_up = account.cloudtrail(
        "LookupEvents",
        &json!({
            "LookupAttributes": [{
                "AttributeKey": "EventSource",
                "AttributeValue": COGNITO_EVENT_SOURCE,
            }],
        }),
    );
    let events = looked_up["Events"].as_array().cloned().unwrap_or_default();
    let names: Vec<String> = events
        .iter()
        .map(|event| event["EventName"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        names.iter().any(|name| name == "TagResource"),
        "case \"event history of this service\": a management call IS event history, got \
         {names:?}"
    );
    for absent in ["GetId", "GetOpenIdToken"] {
        assert!(
            !names.iter().any(|name| name == absent),
            "case \"event history of this service\": a data event reaches no event history, \
             got {names:?}"
        );
    }
    let records: Vec<Value> = events
        .iter()
        .filter(|event| event["EventName"] == json!("TagResource"))
        .filter_map(|event| event["CloudTrailEvent"].as_str())
        .map(|document| serde_json::from_str(document).unwrap_or(Value::Null))
        .collect();
    assert!(
        !records.is_empty(),
        "case \"the record of a management call\": expected the marker's own record, got \
         {events:?}"
    );
    for record in &records {
        assert_eq!(
            (
                record.get("eventCategory"),
                record.get("managementEvent"),
                record.get("eventSource"),
            ),
            (
                Some(&json!(MANAGEMENT_CATEGORY)),
                Some(&json!(true)),
                Some(&json!(COGNITO_EVENT_SOURCE)),
            ),
            "case \"the record of a management call\": expected a management event of \
             {COGNITO_EVENT_SOURCE}, got {record}"
        );
    }
    let written = events
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<String>>()
        .join("\n");
    assert!(
        !written.contains(&login.id_token),
        "case \"a recorded call\": no record may carry the token the flow presented, got \
         {written}"
    );

    // Every file the trail delivered carries the documented key layout and reads back as the
    // gzip stream it is, which is what a consumer of the bucket fetches and decompresses.
    let delivered = account.delivered_keys();
    assert!(
        delivered.len() > baseline,
        "case \"what the trail delivered\": expected the area to hold the rows' files, got \
         {delivered:?}"
    );
    for key in &delivered {
        assert_log_file_key("every file the trail delivered", key);
        let (status, body) = started.call_bytes_in_region(
            REGION,
            "s3",
            "GET",
            &format!("/{BUCKET}/{key}"),
            &[],
            Vec::new(),
        );
        assert_eq!(
            status, 200,
            "case \"reading a delivered file\": {key} must be readable, got {status}"
        );
        let first: Vec<u8> = body.iter().take(GZIP_MAGIC.len()).copied().collect();
        assert_eq!(
            first,
            GZIP_MAGIC.to_vec(),
            "case \"reading a delivered file\": {key} must be a gzip stream, got {} byte(s) \
             starting {first:?}",
            body.len()
        );
    }
}
