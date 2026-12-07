// SPDX-License-Identifier: CC0-1.0

//! What ONE logging trail delivers into its bucket, counted CALL BY CALL, on the emulator a
//! customer STARTS: the binary, on its own port, with request authentication on, reached over
//! TLS with SigV4-signed calls.
//!
//! RULE: while a trail is logging, every call the account serves that its selectors admit adds
//! ONE log file to that trail's delivery area, and a call its selectors do not admit adds none
//! — the management calls of any service under the selectors a create gives the trail, and the
//! calls on an identity pool's CONTENTS only while one of the trail's advanced event selectors
//! names that resource type. A record is observable only in a delivered file, so the rule is
//! about the FILE a call leaves there.
//!
//! The instrument is the count of files under the area, and it is exact: a delivery is made
//! while the call that caused it is being served, and this suite's own `ListObjectsV2` is
//! itself a management call the trail logs — so each look adds exactly one file of its own,
//! after it has listed. Subtracting the looks already made leaves the files the calls UNDER
//! TEST delivered ([`Area::delivered_by_calls`]), which is what each row asserts. No
//! decompressor is needed for that, and `core/router/Cargo.toml` is a pinned path in this
//! repository so this test crate can take none: what a delivered FILE carries (gzipped JSON
//! holding its records under `Records`, each with its category, its `managementEvent` flag, the
//! resource it names and the redaction of every secret the call presented) is pinned where a
//! gunzip reader lives, in the CloudTrail crate's own
//! `tests/all/trail_delivery_of_identity_pool_calls.rs`.
//!
//! The rows span what the rule generalises over rather than the one call that motivated it:
//! which CLASS the served call is (a control-plane call, a call on a pool's contents), which
//! operation served it, and which selectors the trail carries at the time (a create's own, an
//! advanced selector naming ANOTHER resource type, an advanced selector naming identity pools
//! beside the management category).
//!
//! ONE trail, carrying no key prefix, is what a client that pointed a trail at a bucket has, so
//! both classes land in the same delivery area and the count is what tells them apart.
//!
//! The started binary is driven through the harness this test crate publishes for exactly that
//! ([`crate::cfn_deployed_pipeline_on_a_started_emulator::Started`]), so how the emulator is
//! started, trusted and signed for is stated once for every suite that starts it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::{Started, REGION};
use crate::query_wire::elements;

/// The account every generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`), which owns
/// the bucket, the pools and the trail, and names the delivered log files' prefix.
const ACCOUNT: &str = "000000000000";

/// The log bucket, and the trail delivering into it at the bucket's own root — the trail a
/// client creates when it states no `S3KeyPrefix`.
const BUCKET: &str = "identity-pool-delivery-per-logged-call";
const TRAIL: &str = "identity-pool-delivery-per-logged-call";

/// The `X-Amz-Target` prefix of each service called below, and the `awsJson1_1` content type
/// all three speak.
const CLOUDTRAIL_TARGET_PREFIX: &str = "CloudTrail_20131101.";
const IDENTITY_TARGET_PREFIX: &str = "AWSCognitoIdentityService.";
const USER_POOLS_TARGET_PREFIX: &str = "AWSCognitoIdentityProviderService.";
const JSON_CONTENT_TYPE: &str = "application/x-amz-json-1.1";

/// The two `eventCategory` values an advanced event selector pins, and the resource type an
/// identity pool is named by in a record's `resources` and in a selector's `resources.type`
/// field.
const MANAGEMENT_CATEGORY: &str = "Management";
const DATA_CATEGORY: &str = "Data";
const IDENTITY_POOL_TYPE: &str = "AWS::Cognito::IdentityPool";

/// Another data-event resource type, naming a class this account never serves at all — no
/// function is created, let alone invoked, anywhere in this suite (`DataResource$Type` lists it
/// among the basic types).
const FUNCTION_TYPE: &str = "AWS::Lambda::Function";

/// The segments of a CloudTrail log-file key, and what such a file's name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The first two bytes of a gzip stream, which is what a delivered log file is.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// The user the fixture user pool signs in, and the password it signs in with.
const POOL_USER: &str = "delivery-user";
const POOL_PASSWORD: &str = "Delivery-Passw0rd!1";

/// How long a delivery is waited for, and how often it is looked for. The wait is on a
/// CONDITION and the span is generous, so a loaded host spends none of it; what it bounds is a
/// delivery that never comes.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(200);

/// How many times an ABSENCE is looked for before it is believed. A delivery is made while the
/// call that caused it is being served — the positive rows below find theirs on the first
/// look — so an area that has gained nothing after this many looks gained nothing because the
/// selectors in force admitted no record and not because a write had not landed yet.
const ABSENCE_LOOKS: usize = 10;

/// The login a user pool issued, as a client presents it to an identity pool: the provider NAME
/// the pool is known by, the app client the sign-in was made with, and the identity TOKEN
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
    /// One signed `awsJson1_1` call that has to be served.
    fn served(&self, signing_name: &str, prefix: &str, operation: &str, body: &Value) -> Value {
        let (status, text) = self.started.rpc(
            signing_name,
            &format!("{prefix}{operation}"),
            JSON_CONTENT_TYPE,
            body,
        );
        assert_eq!(
            status,
            200,
            "{signing_name} {operation} must answer 200, got {status} with {text}; the log:\n{}",
            self.started.log()
        );
        if text.is_empty() {
            return Value::Null;
        }
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// One CloudTrail call that has to be served.
    fn cloudtrail(&self, operation: &str, body: &Value) -> Value {
        self.served("cloudtrail", CLOUDTRAIL_TARGET_PREFIX, operation, body)
    }

    /// One Cognito Identity call, signed the way a client making it with AWS credentials makes
    /// it — the identity flow included, whose model marks it `@optionalAuth` and which an SDK
    /// holding a credential signs anyway.
    fn identity(&self, operation: &str, body: &Value) -> Value {
        self.served("cognito-identity", IDENTITY_TARGET_PREFIX, operation, body)
    }

    /// One Amazon Cognito user pools call.
    fn user_pools(&self, operation: &str, body: &Value) -> Value {
        self.served("cognito-idp", USER_POOLS_TARGET_PREFIX, operation, body)
    }

    /// One Amazon S3 call that has to succeed, as its body text.
    fn s3(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Vec<u8>) -> String {
        let (status, text) = self.started.call("s3", method, path, headers, body);
        assert!(
            (200..300).contains(&status),
            "s3 {method} {path} must succeed, got {status} with {text}; the log:\n{}",
            self.started.log()
        );
        text
    }

    /// The log bucket: created, tagged, and carrying the policy CloudTrail's own documentation
    /// states for a trail's destination — the ACL check on the bucket, and the object write
    /// under the account's own log prefix with the bucket-owner-full-control condition.
    fn log_bucket(&self) {
        self.s3(
            "PUT",
            &format!("/{BUCKET}"),
            &[("content-type", "application/xml")],
            Vec::new(),
        );
        self.s3(
            "PUT",
            &format!("/{BUCKET}?tagging"),
            &[("content-type", "application/xml")],
            concat!(
                "<Tagging><TagSet><Tag><Key>purpose</Key>",
                "<Value>cloudtrail-logs</Value></Tag></TagSet></Tagging>"
            )
            .as_bytes()
            .to_vec(),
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

    /// A user pool with one password client and one confirmed user, and the ID token that user's
    /// sign-in answers.
    fn user_pool_login(&self) -> Login {
        let created = self.user_pools("CreateUserPool", &json!({ "PoolName": "delivery-pool" }));
        let pool_id = created["UserPool"]["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateUserPool must report an Id, got {created}"))
            .to_string();
        let client = self.user_pools(
            "CreateUserPoolClient",
            &json!({
                "UserPoolId": pool_id,
                "ClientName": "delivery-client",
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

    /// One identity pool that admits no unauthenticated identity and trusts `login`'s provider,
    /// answering the pool's id.
    fn identity_pool(&self, name: &str, login: &Login) -> String {
        let created = self.identity(
            "CreateIdentityPool",
            &json!({
                "IdentityPoolName": name,
                "AllowUnauthenticatedIdentities": false,
                "CognitoIdentityProviders": [
                    { "ProviderName": login.provider, "ClientId": login.client_id },
                ],
            }),
        );
        created["IdentityPoolId"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateIdentityPool must report an id, got {created}"))
            .to_string()
    }

    /// The two calls of the identity flow against one pool, made with the login the user pool
    /// issued: mint the identity, then mint its OpenID token. Two calls on the pool's CONTENTS,
    /// so two data events.
    fn identity_flow(&self, identity_pool_id: &str, login: &Login) {
        let minted = self.identity(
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
        self.identity(
            "GetOpenIdToken",
            &json!({
                "IdentityId": identity_id,
                "Logins": { &login.provider: &login.id_token },
            }),
        );
    }

    /// Tag one identity pool: a control-plane call of the same service, which is a management
    /// event whatever selectors the trail carries for data events.
    fn tag_pool(&self, identity_pool_id: &str, marker: &str) {
        self.identity(
            "TagResource",
            &json!({
                "ResourceArn":
                    format!("arn:aws:cognito-identity:{REGION}:{ACCOUNT}:identitypool/{identity_pool_id}"),
                "Tags": { "delivery": marker },
            }),
        );
    }
}

/// The delivery area of the one trail, and how many times this suite has listed it.
///
/// The count of looks is what makes the instrument exact: each look is itself a management call
/// the trail logs, so it leaves a file of its own — after it has listed, which is why a look
/// never sees its own.
struct Area<'a> {
    account: &'a Account<'a>,
    looks: usize,
}

impl Area<'_> {
    /// The whole delivery area of the trail: where a consumer of the bucket looks for the files
    /// of this Region's calls.
    fn prefix() -> String {
        format!("{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/{LOG_FILE_SERVICE_SEGMENT}/{REGION}/")
    }

    /// Every object key under that area, as Amazon S3's own listing reports them.
    fn keys(&mut self) -> Vec<String> {
        let listed = self.account.s3(
            "GET",
            &format!("/{BUCKET}?list-type=2&prefix={}", Self::prefix()),
            &[],
            Vec::new(),
        );
        self.looks += 1;
        let mut keys = elements(&listed, "Key");
        keys.sort();
        keys
    }

    /// How many files the calls UNDER TEST have delivered: every file under the area but the one
    /// each earlier look of this suite left there.
    fn delivered_by_calls(&mut self) -> usize {
        let looks_before = self.looks;
        let keys = self.keys();
        for key in &keys {
            assert_log_file_key(key);
        }
        keys.len().saturating_sub(looks_before)
    }

    /// Look until the calls under test have delivered at least `wanted` files, or
    /// [`SETTLE_DEADLINE`] has passed — the CONDITION is what is waited for, and the deadline
    /// only bounds a wait that will never be satisfied.
    fn settled(&mut self, wanted: usize) -> usize {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let delivered = self.delivered_by_calls();
            if delivered >= wanted || Instant::now() >= deadline {
                return delivered;
            }
            std::thread::sleep(LOOK_INTERVAL);
        }
    }

    /// Require the calls under test to have delivered exactly `expected` files, looking
    /// [`ABSENCE_LOOKS`] times over, so an absence is read after the delivery latency the
    /// positive rows demonstrate rather than before it.
    fn stays_at(&mut self, case: &str, expected: usize) {
        for look in 1..=ABSENCE_LOOKS {
            let delivered = self.delivered_by_calls();
            assert_eq!(
                delivered, expected,
                "case {case:?}: expected the calls to have delivered {expected} file(s) \
                 (look {look} of {ABSENCE_LOOKS}), got {delivered}; the log:\n{}",
                self.account.started.log()
            );
            std::thread::sleep(LOOK_INTERVAL);
        }
    }
}

/// One advanced event selector admitting the data events of one resource type, beside one that
/// admits the account's management events — the pair a client that wants both classes on ONE
/// trail writes, as `AdvancedEventSelector` carries them.
fn selectors_naming(resource_type: &str) -> Value {
    json!([
        {
            "Name": format!("data-events-of-{resource_type}"),
            "FieldSelectors": [
                { "Field": "eventCategory", "Equals": [DATA_CATEGORY] },
                { "Field": "resources.type", "Equals": [resource_type] },
            ],
        },
        {
            "Name": "management-events",
            "FieldSelectors": [{ "Field": "eventCategory", "Equals": [MANAGEMENT_CATEGORY] }],
        },
    ])
}

/// Assert `key` is a log-file key of the trail: the documented layout down to the DAY, and a
/// file name carrying the account, the service, the Region and the minute.
fn assert_log_file_key(key: &str) {
    let area = Area::prefix();
    let Some(rest) = key.strip_prefix(&area) else {
        panic!("case \"a delivered key\": expected a key under {area:?}, got {key:?}");
    };
    let (day, name) = rest
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("case \"a delivered key\": expected a day folder in {rest:?}"));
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
        "case \"a delivered key\": expected the YYYY/MM/DD of the records, got {day:?} in {key:?}"
    );
    let expected_name = format!("{ACCOUNT}_{LOG_FILE_SERVICE_SEGMENT}_{REGION}_");
    assert!(
        name.starts_with(&expected_name) && name.ends_with(LOG_FILE_SUFFIX),
        "case \"a delivered key\": expected a file named {expected_name}<minute>_<unique>\
         {LOG_FILE_SUFFIX}, got {name:?}"
    );
}

#[test]
fn a_logging_trail_delivers_one_log_file_for_every_call_its_selectors_admit() {
    let started = Started::start();
    let account = Account { started: &started };
    account.log_bucket();

    // The pools of the account, each trusting the user pool that signs its users in: one
    // addressed while no selector names identity-pool data events, one addressed after.
    let login = account.user_pool_login();
    let withheld_pool = account.identity_pool("delivery-withheld", &login);
    let selected_pool = account.identity_pool("delivery-selected", &login);

    // The trail: no key prefix at all, and the selectors a create gives it — "trails created
    // without specific event selectors will be configured to log all read and write management
    // events, and no data events", which is what a client reads back before asking for anything
    // else.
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
        "the trail must report it is logging, got {status}; the log:\n{}",
        started.log()
    );

    // What the calls BEFORE this instant delivered is the baseline every row below is a delta
    // of: the trail started logging during this sequence, so which of these calls it already
    // logged is not this suite's rule.
    let mut area = Area {
        account: &account,
        looks: 0,
    };
    let mut delivered = area.settled(0);

    // ROW: a control-plane call of another service, under the selectors a create gave the
    // trail — one file, with no selector change at all.
    account.tag_pool(&selected_pool, "management-marker");
    delivered += 1;
    let actual = area.settled(delivered);
    assert_eq!(
        actual, delivered,
        "case \"a management call under a create's own selectors\": expected {delivered} \
         delivered file(s), got {actual}; the log:\n{}",
        started.log()
    );

    // ROW: the calls on a pool's CONTENTS while no selector of the account names data events of
    // any type — two served calls, no file.
    account.identity_flow(&withheld_pool, &login);
    area.stays_at(
        "the identity flow of a pool no selector names",
        delivered,
    );

    // ROW: the same two calls while an advanced selector names ANOTHER resource type — which
    // data events a trail logs is stated per resource type, so this is the contrast between two
    // SELECTORS and not between a trail that logs and one that does not. Installing them and
    // reading them back are two management calls, each of which delivers its own file.
    let elsewhere = selectors_naming(FUNCTION_TYPE);
    let put = account.cloudtrail(
        "PutEventSelectors",
        &json!({ "TrailName": &trail_arn, "AdvancedEventSelectors": elsewhere }),
    );
    assert_eq!(
        put["AdvancedEventSelectors"], elsewhere,
        "case \"a selector naming another resource type\": PutEventSelectors must echo it, got \
         {put}"
    );
    delivered += 1;
    account.identity_flow(&withheld_pool, &login);
    area.stays_at(
        "the identity flow of a pool whose type no selector names",
        delivered,
    );

    // The selector that names identity-pool data events, read back verbatim — and reported in
    // place of the basic selectors, not beside them.
    let naming = selectors_naming(IDENTITY_POOL_TYPE);
    let put = account.cloudtrail(
        "PutEventSelectors",
        &json!({ "TrailName": &trail_arn, "AdvancedEventSelectors": naming }),
    );
    assert_eq!(
        put["AdvancedEventSelectors"], naming,
        "case \"the identity-pool data selector\": PutEventSelectors must echo it, got {put}"
    );
    delivered += 1;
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
    delivered += 1;
    let actual = area.settled(delivered);
    assert_eq!(
        actual, delivered,
        "case \"the management calls that install and read a selector\": expected {delivered} \
         delivered file(s), got {actual}; the log:\n{}",
        started.log()
    );

    // ROW: the identical two calls of the identity flow, against the pool the selector now
    // names — one file each, which is the only place such a record is observable at all.
    account.identity_flow(&selected_pool, &login);
    delivered += 2;
    let actual = area.settled(delivered);
    assert_eq!(
        actual, delivered,
        "case \"the identity flow of a pool a selector names\": expected {delivered} delivered \
         file(s), got {actual}; the log:\n{}",
        started.log()
    );

    // What the trail reports it last delivered, before one more logged call: a delivery
    // ADVANCES this instant, which is how a client learns the pipeline is alive.
    let before = account.cloudtrail("GetTrailStatus", &json!({ "Name": &trail_arn }));
    let delivered_at = before["LatestDeliveryTime"].as_f64().unwrap_or_else(|| {
        panic!("case \"a trail that has delivered\": expected a LatestDeliveryTime, got {before}")
    });
    delivered += 1;

    // ROW: a control-plane call once the trail carries advanced selectors — the management
    // category one of them names is still delivered, beside the data events of the other.
    account.tag_pool(&withheld_pool, "second-marker");
    delivered += 1;
    let actual = area.settled(delivered);
    assert_eq!(
        actual, delivered,
        "case \"a management call under an advanced selector naming the Management category\": \
         expected {delivered} delivered file(s), got {actual}; the log:\n{}",
        started.log()
    );

    // Every delivered file reads back as the gzip stream it is, which is what a consumer of the
    // bucket fetches and decompresses. A read of an object is itself a call on that object's
    // contents — a data event of a resource type no selector of this trail names — so these
    // fetches deliver nothing and the count above stands.
    let keys = area.keys();
    assert!(
        !keys.is_empty(),
        "case \"reading the delivered files\": expected files to read, got none"
    );
    for key in &keys {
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
            "case \"reading the delivered files\": {key} must be readable, got {status}"
        );
        assert_eq!(
            body.iter()
                .take(GZIP_MAGIC.len())
                .copied()
                .collect::<Vec<u8>>(),
            GZIP_MAGIC.to_vec(),
            "case \"reading the delivered files\": {key} must be a gzip stream, got {} byte(s) \
             starting {:?}",
            body.len(),
            body.iter().take(GZIP_MAGIC.len()).collect::<Vec<_>>()
        );
    }

    // A trail that has delivered reports when it last did — no earlier than the delivery it
    // reported before the calls above, since each of them left a file there — and reports no
    // delivery error.
    let status = account.cloudtrail("GetTrailStatus", &json!({ "Name": &trail_arn }));
    let latest = status["LatestDeliveryTime"].as_f64().unwrap_or_else(|| {
        panic!("case \"a trail that has delivered\": expected a LatestDeliveryTime, got {status}")
    });
    assert!(
        latest >= delivered_at,
        "case \"a trail that keeps delivering\": expected a LatestDeliveryTime at or after the \
         {delivered_at} it reported before the later calls, got {latest}"
    );
    assert_eq!(
        status.get("LatestDeliveryError"),
        None,
        "case \"a trail that has delivered\": expected no delivery error, got {status}"
    );
}
