// SPDX-License-Identifier: CC0-1.0

//! The multi-Region user pool replica lifecycle on the emulator a client STARTS: the built
//! binary, on its own port, with request authentication on, reached over TLS with SigV4-signed
//! calls made for TWO Regions.
//!
//! RULE under test: **the replica record a Region holds is what every read of that pool reports,
//! in either of the pool's Regions. `CreateUserPoolReplica` stores a SECONDARY replica that
//! comes up `CREATING` and settles `INACTIVE` — "the replica has been created, but is not
//! accepting requests for end-users" (`smithy_query(query="doc",shape="UserPoolReplicaType",
//! member="Status")`) — `UpdateUserPoolReplica` writes the one status it was asked for
//! (`UpdateReplicaStatusType` is `ACTIVE | INACTIVE`) and every later read reports it, and
//! `DeleteUserPoolReplica` removes the record, after which `ListUserPoolReplicas` no longer
//! lists that Region and an operation addressing the removed replica is refused
//! `ResourceNotFoundException` with the fixed sentence `Replica not found in the requested
//! region`.** The pool's own Region is listed throughout as the `PRIMARY` replica, because
//! `ListUserPoolReplicas` "lists all replicas for a user pool, including both primary and
//! secondary replicas" (`smithy_query(query="doc",shape="ListUserPoolReplicas")`).
//!
//! The prerequisite is a REAL multi-Region customer-managed key, because "you must use a
//! multi-region key to enable multi-region replication for a user pool"
//! (`smithy_query(query="doc",shape="KeyConfigurationType",member="KeyType",
//! model_path="services/service-com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice/smithy-model/com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json")`):
//! KMS mints the key with a policy of the shape Amazon Cognito's own documentation gives such a
//! key, replicates it into the second Region, and the replica key is polled at that Region's own
//! endpoint until it reports the `KeyState` a usable key reports. Two crates have to agree for
//! the whole chain to hold, so the suite lives here.
//!
//! Why this suite exists beside the in-process ones.
//! [`crate::cognito_user_pool_replica_over_a_multi_region_key`] pins the same rule over a router
//! assembled INSIDE the test process, with request authentication off; the owning crate's
//! `user_pool_replicas`, `user_pool_replica_end_to_end` and `user_pool_replica_deletion` suites
//! pin the per-operation halves there. The emulator a client RUNS is a different configuration
//! of the same code: every call is verified as a signed request, the Region each call is served
//! in travels in its credential scope rather than in a value the test handed the router, and
//! every transition the clock owes is materialised on the binary's own multi-thread runtime.
//! This suite is the one that pins the chain THERE, so a replica lifecycle that works in-process
//! and not on the started emulator is a failure a test reports rather than one only a client
//! polling `ListUserPoolReplicas` sees.
//!
//! Nothing here sleeps for a span: every wait looks again for the CONDITION until a generous
//! deadline, so no leg's outcome depends on how fast the host runs.
//!
//! One note on the refusal's STATUS. The model annotates `ResourceNotFoundException` with
//! `httpError` 404 (`smithy_query(query="shape",shape="ResourceNotFoundException")`), and this
//! service's wire answers that class at 400 — the status its own refusal suites
//! (`error_wire`, `self_service_refusal_wire` in the owning crate) pin for every not-found of
//! this API. This suite asserts the status the wire carries.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::element;

/// The Region every pool and every primary key below is created in: the pool's own Region, which
/// holds its PRIMARY replica.
const PRIMARY_REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefixes of the two RPC services this scenario spans, and the one
/// content type both speak.
const KMS_TARGET_PREFIX: &str = "TrentService";
const IDP_TARGET_PREFIX: &str = "AWSCognitoIdentityProviderService";
const JSON_1_1: &str = "application/x-amz-json-1.1";

/// `sts:GetCallerIdentity`'s own API version, for the form-wire call that reads the account the
/// key policy below names.
const STS_API_VERSION: &str = "2011-06-15";

/// The `ReplicaStatusType` values a secondary replica moves through
/// (`smithy_query(query="shape",shape="ReplicaStatusType")`), and the `ReplicaRoleType` values a
/// listed entry carries (`smithy_query(query="shape",shape="ReplicaRoleType")`).
const CREATING: &str = "CREATING";
const ACTIVE: &str = "ACTIVE";
const INACTIVE: &str = "INACTIVE";
const DELETING: &str = "DELETING";
const PRIMARY: &str = "PRIMARY";
const SECONDARY: &str = "SECONDARY";

/// The `KeyState` a usable KMS key reports
/// (`smithy_query(query="shape",shape="KeyState",model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`).
const KEY_STATE_ENABLED: &str = "Enabled";

/// The feature plan multi-Region replication needs, as `UserPoolTier`'s own values name it.
const PLUS_TIER: &str = "PLUS";

/// The sentence an operation addressing a replica the pool does not hold is refused with. Spelled
/// out here rather than imported from the implementation, so a wrong wording there cannot make
/// this suite pass.
const REPLICA_NOT_FOUND: &str = "Replica not found in the requested region";
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// How long a wait keeps looking before it calls a state the emulator owes unreached, and how
/// long it leaves between looks. Generous on purpose: the wait ends on the CONDITION, and the
/// deadline is only there so a state that is never reached fails this suite instead of hanging
/// it.
const DEADLINE: Duration = Duration::from_secs(90);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// One row of the table: a whole lifecycle, differing from the others along what the rule
/// generalises over — which Region holds the replica, which of the pool's two Regions the
/// updates are made in, and whether the create submits the replica's own tags.
struct Case {
    /// What this row is called in every assertion it makes.
    case: &'static str,
    /// The Region the replica is created in, which is this resource's key.
    replica_region: &'static str,
    /// Whether the two `UpdateUserPoolReplica` calls are made at the REPLICA's endpoint:
    /// "this request can be made in both primary and secondary regions of the user pool"
    /// (`smithy_query(query="doc",shape="UpdateUserPoolReplica")`), so the Region a status is
    /// set from may not decide what is stored.
    update_in_replica_region: bool,
    /// The tags the create submits, which the replica keeps independently of the pool's own:
    /// "you can maintain tags independently on replica user pools"
    /// (`CreateUserPoolReplica$UserPoolTags`).
    tags: Option<(&'static str, &'static str)>,
}

/// The rows, one per lifecycle. The Regions differ in geography and in how they sort against the
/// pool's own Region, so neither the listing's order nor a Region's name can be what carries a
/// leg.
const CASES: &[Case] = &[
    Case {
        case: "a replica in another Region of the same continent, driven from the primary Region",
        replica_region: "us-west-2",
        update_in_replica_region: false,
        tags: None,
    },
    Case {
        case: "a replica on another continent, driven from the replica's own Region, with tags",
        replica_region: "eu-central-1",
        update_in_replica_region: true,
        tags: Some(("purpose", "multi-region user pool")),
    },
];

/// One KMS call in `region`, answered with its HTTP status and parsed body.
fn kms_call(emulator: &Started, region: &str, operation: &str, body: &Value) -> (u16, Value) {
    let (status, text) = emulator.rpc_in_region(
        region,
        "kms",
        &format!("{KMS_TARGET_PREFIX}.{operation}"),
        JSON_1_1,
        body,
    );
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// One Amazon Cognito user pools call in `region`, answered with its HTTP status and parsed body.
fn idp_call(emulator: &Started, region: &str, operation: &str, body: &Value) -> (u16, Value) {
    let (status, text) = emulator.rpc_in_region(
        region,
        "cognito-idp",
        &format!("{IDP_TARGET_PREFIX}.{operation}"),
        JSON_1_1,
        body,
    );
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// One KMS call that must be served.
fn kms(emulator: &Started, case: &str, region: &str, operation: &str, body: &Value) -> Value {
    let (status, payload) = kms_call(emulator, region, operation, body);
    assert_eq!(
        status, 200,
        "case {case:?}: kms {operation} in {region} must answer 200, got {status} with {payload}"
    );
    payload
}

/// One Amazon Cognito call that must be served.
fn idp(emulator: &Started, case: &str, region: &str, operation: &str, body: &Value) -> Value {
    let (status, payload) = idp_call(emulator, region, operation, body);
    assert_eq!(
        status, 200,
        "case {case:?}: cognito-idp {operation} in {region} must answer 200, got {status} with \
         {payload}"
    );
    payload
}

/// The `__type` of an error body, which is the wire error code, and its `message`.
fn refusal(payload: &Value) -> (&str, &str) {
    (
        payload
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or("<no __type>"),
        payload
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("<no message>"),
    )
}

/// The account the key policy below names, as `sts:GetCallerIdentity` reports it for the key pair
/// this start published — so the document is written for the identity that really signs these
/// calls rather than for a value this suite invented.
fn account_of(emulator: &Started) -> String {
    let (status, body) = emulator.form_call("sts", STS_API_VERSION, "GetCallerIdentity", &[]);
    assert_eq!(
        status, 200,
        "setup: GetCallerIdentity must answer 200, got {status} with {body}"
    );
    element(&body, "Account")
}

/// A key policy of the shape Amazon Cognito's documentation gives a customer-managed key a user
/// pool is encrypted under: the account keeps full control of the key, and the two service
/// principals Amazon Cognito replicates a pool with are allowed the operations that replication
/// needs.
fn key_policy(account: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "EnableIAMUserPermissions",
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{account}:root") },
                "Action": "kms:*",
                "Resource": "*"
            },
            {
                "Sid": "AllowCognitoUserPoolReplication",
                "Effect": "Allow",
                "Principal": {
                    "Service": ["cognito-idp.amazonaws.com", "identitystore.amazonaws.com"]
                },
                "Action": [
                    "kms:CreateGrant",
                    "kms:DescribeKey",
                    "kms:Decrypt",
                    "kms:Encrypt",
                    "kms:GenerateDataKey",
                    "kms:ReplicateKey"
                ],
                "Resource": "*"
            }
        ]
    })
}

/// The entry `ListUserPoolReplicas`, asked in `asked_in`, reports for `region`, or `None` when
/// that listing holds no entry for the Region at all.
fn listed_entry(
    emulator: &Started,
    case: &str,
    asked_in: &str,
    user_pool_id: &str,
    region: &str,
) -> Option<Value> {
    let listed = idp(
        emulator,
        case,
        asked_in,
        "ListUserPoolReplicas",
        &json!({ "UserPoolId": user_pool_id }),
    );
    let entries = listed["UserPoolReplicas"].as_array().unwrap_or_else(|| {
        panic!("case {case:?}: ListUserPoolReplicas answers a list, got {listed}")
    });
    entries
        .iter()
        .find(|entry| entry["RegionName"] == json!(region))
        .cloned()
}

/// The `Status` that listing reports for `region`, `None` when the Region is not listed.
fn listed_status(
    emulator: &Started,
    case: &str,
    asked_in: &str,
    user_pool_id: &str,
    region: &str,
) -> Option<String> {
    let entry = listed_entry(emulator, case, asked_in, user_pool_id, region)?;
    Some(
        entry["Status"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a listed replica carries a status: {entry}"))
            .to_string(),
    )
}

/// Look again until the listing in EVERY Region of the pool reports `want` for the replica in
/// `region` — `None` meaning the Region is no longer listed at all.
fn wait_for_status(
    emulator: &Started,
    row: &Case,
    user_pool_id: &str,
    want: Option<&str>,
) {
    for asked_in in [PRIMARY_REGION, row.replica_region] {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let seen = listed_status(
                emulator,
                row.case,
                asked_in,
                user_pool_id,
                row.replica_region,
            );
            if seen.as_deref() == want {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {:?}: the listing in {asked_in} never reported {want:?} for the replica in \
                 {}, last saw {seen:?}",
                row.case,
                row.replica_region
            );
            std::thread::sleep(LOOK_AGAIN_AFTER);
        }
    }
}

/// A multi-Region customer-managed key whose primary lives in [`PRIMARY_REGION`] and whose
/// replica lives in `replica_region`, answered as the ARN a user pool names it by. The replica
/// key is polled at its OWN Region's endpoint until it reports the state a usable key reports,
/// which is the prerequisite leg a client serves before it can replicate a pool.
fn replicated_key(emulator: &Started, case: &str, replica_region: &str, account: &str) -> String {
    let created = kms(
        emulator,
        case,
        PRIMARY_REGION,
        "CreateKey",
        &json!({
            "MultiRegion": true,
            "Description": "the key a replicated user pool is encrypted under",
            "Policy": key_policy(account).to_string(),
        }),
    );
    let key_id = created["KeyMetadata"]["KeyId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateKey mints a key id, got {created}"))
        .to_string();
    let key_arn = created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateKey reports the key ARN, got {created}"))
        .to_string();
    assert_eq!(
        created["KeyMetadata"]["MultiRegion"].as_bool(),
        Some(true),
        "case {case:?}: the key a pool is replicated under is a multi-Region key, got {created}"
    );

    let replicated = kms(
        emulator,
        case,
        PRIMARY_REGION,
        "ReplicateKey",
        &json!({ "KeyId": key_id, "ReplicaRegion": replica_region }),
    );
    assert_eq!(
        replicated["ReplicaKeyMetadata"]["MultiRegionConfiguration"]["MultiRegionKeyType"].as_str(),
        Some("REPLICA"),
        "case {case:?}: ReplicateKey answers a replica of the set, got {replicated}"
    );
    let replica_key_arn = replicated["ReplicaKeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: ReplicateKey reports the replica's ARN, got {replicated}")
        })
        .to_string();

    // The replica key settles into the state a usable key reports, which its OWN Region's
    // endpoint is what serves — the wait a client makes before it replicates the pool. It is
    // addressed by the ARN the replicate answered with, which is the only handle such a client
    // holds for the new key.
    let deadline = Instant::now() + DEADLINE;
    let settled = loop {
        let described = kms(
            emulator,
            case,
            replica_region,
            "DescribeKey",
            &json!({ "KeyId": replica_key_arn }),
        );
        let state = described["KeyMetadata"]["KeyState"]
            .as_str()
            .map(str::to_string);
        if state.as_deref() == Some(KEY_STATE_ENABLED) {
            break described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the replica key in {replica_region} never reported \
             {KEY_STATE_ENABLED}, last saw {state:?}"
        );
        std::thread::sleep(LOOK_AGAIN_AFTER);
    };

    // The keys of one set share their id, so each Region's endpoint serves the member it holds
    // under the id as well as under that member's own ARN, and both report the same topology:
    // the set's primary key by Region, and every Region holding a replica.
    let by_id = kms(
        emulator,
        case,
        replica_region,
        "DescribeKey",
        &json!({ "KeyId": key_id }),
    );
    assert_eq!(
        by_id["KeyMetadata"], settled["KeyMetadata"],
        "case {case:?}: the replica key's own Region serves it under the set's id and under its \
         own ARN alike, got {by_id} and {settled}"
    );
    let topology = &settled["KeyMetadata"]["MultiRegionConfiguration"];
    assert_eq!(
        (
            topology["MultiRegionKeyType"].as_str(),
            topology["PrimaryKey"]["Region"].as_str()
        ),
        (Some("REPLICA"), Some(PRIMARY_REGION)),
        "case {case:?}: the replica reports the set's primary Region, got {settled}"
    );
    for endpoint in [replica_region, PRIMARY_REGION] {
        // Read again at each endpoint: the membership grew when the replica was created, so an
        // answer that predates the replicate cannot stand in for it.
        let described = kms(
            emulator,
            case,
            endpoint,
            "DescribeKey",
            &json!({ "KeyId": key_id }),
        );
        let regions: Vec<String> = described["KeyMetadata"]["MultiRegionConfiguration"]
            ["ReplicaKeys"]
            .as_array()
            .map(|keys| {
                keys.iter()
                    .filter_map(|key| key["Region"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            regions.iter().any(|region| region == replica_region),
            "case {case:?}: the key's {endpoint} endpoint must report {replica_region} among the \
             set's replica Regions, got {described}"
        );
    }
    key_arn
}

/// One row's whole lifecycle, from the key the pool is encrypted under to the refusal the removed
/// replica's Region answers.
fn lifecycle(emulator: &Started, row: &Case, account: &str) {
    let case = row.case;
    let key_arn = replicated_key(emulator, case, row.replica_region, account);

    let pool = idp(
        emulator,
        case,
        PRIMARY_REGION,
        "CreateUserPool",
        &json!({
            "PoolName": format!("replicated-{}", row.replica_region),
            "UserPoolTier": PLUS_TIER,
            "KeyConfiguration": {
                "KeyType": "CUSTOMER_MANAGED_KEY",
                "KmsKeyArn": key_arn,
            },
        }),
    );
    let user_pool_id = pool["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateUserPool mints a pool id, got {pool}"))
        .to_string();
    let pool_arn = pool["UserPool"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateUserPool reports the pool ARN, got {pool}"))
        .to_string();

    // The pool's own Region holds the PRIMARY replica from the moment the pool exists, and it is
    // listed whether or not the pool has a secondary replica.
    let primary = listed_entry(emulator, case, PRIMARY_REGION, &user_pool_id, PRIMARY_REGION)
        .unwrap_or_else(|| panic!("case {case:?}: the pool's own Region is listed"));
    assert_eq!(
        (
            primary["Status"].as_str(),
            primary["Role"].as_str(),
            primary["UserPoolArn"].as_str()
        ),
        (Some(ACTIVE), Some(PRIMARY), Some(pool_arn.as_str())),
        "case {case:?}: the pool's own Region is its ACTIVE PRIMARY replica, got {primary}"
    );

    // The create answers with the replica it stored, which the clock still owes its activation.
    let mut request = json!({ "UserPoolId": user_pool_id, "RegionName": row.replica_region });
    if let Some((key, value)) = row.tags {
        request["UserPoolTags"] = json!({ key: value });
    }
    let created = idp(
        emulator,
        case,
        PRIMARY_REGION,
        "CreateUserPoolReplica",
        &request,
    );
    let replica = &created["UserPoolReplica"];
    assert_eq!(
        (
            replica["RegionName"].as_str(),
            replica["Status"].as_str(),
            replica["Role"].as_str()
        ),
        (Some(row.replica_region), Some(CREATING), Some(SECONDARY)),
        "case {case:?}: the create answers the SECONDARY replica it stored, got {created}"
    );
    let replica_arn = replica["UserPoolArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the created replica carries an ARN: {created}"))
        .to_string();
    assert!(
        replica_arn.contains(&format!(":{}:", row.replica_region))
            && replica_arn.ends_with(&format!("userpool/{user_pool_id}")),
        "case {case:?}: the replica's ARN is the pool's id under {}, got {replica_arn:?}",
        row.replica_region
    );

    // A freshly created replica settles in the status a created-but-not-serving replica reports,
    // readable in BOTH of the pool's Regions.
    wait_for_status(emulator, row, &user_pool_id, Some(INACTIVE));
    let settled = listed_entry(
        emulator,
        case,
        PRIMARY_REGION,
        &user_pool_id,
        row.replica_region,
    )
    .unwrap_or_else(|| panic!("case {case:?}: the settled replica is listed"));
    assert_eq!(
        (settled["Role"].as_str(), settled["UserPoolArn"].as_str()),
        (Some(SECONDARY), Some(replica_arn.as_str())),
        "case {case:?}: a settled replica keeps the role and ARN the create stored, got {settled}"
    );

    // A read of the POOL reports the key it is encrypted under, and the account's pool LISTING
    // reports the Regions the pool is replicated to ("a list of Amazon Web Services Regions where
    // replicas of this user pool exist", `UserPoolDescriptionType$ReplicaRegions`), so neither
    // reader of this pool can disagree with the replica listing.
    let described = idp(
        emulator,
        case,
        PRIMARY_REGION,
        "DescribeUserPool",
        &json!({ "UserPoolId": user_pool_id }),
    );
    assert_eq!(
        (
            described["UserPool"]["UserPoolTier"].as_str(),
            described["UserPool"]["KeyConfiguration"]["KeyType"].as_str(),
            described["UserPool"]["KeyConfiguration"]["KmsKeyArn"].as_str()
        ),
        (
            Some(PLUS_TIER),
            Some("CUSTOMER_MANAGED_KEY"),
            Some(key_arn.as_str())
        ),
        "case {case:?}: the pool reports the plan and the key it was created with, got {described}"
    );
    let replicated_to = listed_replica_regions(emulator, case, &user_pool_id);
    assert!(
        replicated_to
            .iter()
            .any(|region| region == row.replica_region),
        "case {case:?}: the pool listing must report {} among the pool's Regions, got \
         {replicated_to:?}",
        row.replica_region
    );

    // Each status the update may ask for is stored and read back, from whichever of the pool's
    // Regions this row makes its updates in.
    let update_in = if row.update_in_replica_region {
        row.replica_region
    } else {
        PRIMARY_REGION
    };
    for asked in [ACTIVE, INACTIVE] {
        let updated = idp(
            emulator,
            case,
            update_in,
            "UpdateUserPoolReplica",
            &json!({
                "UserPoolId": user_pool_id,
                "RegionName": row.replica_region,
                "Status": asked,
            }),
        );
        assert_eq!(
            updated["UserPoolReplica"]["Status"].as_str(),
            Some(asked),
            "case {case:?}: the update answers the status it stored, got {updated}"
        );
        wait_for_status(emulator, row, &user_pool_id, Some(asked));
    }

    // The delete answers the replica it is removing, and the Region leaves the listing.
    let deleted = idp(
        emulator,
        case,
        PRIMARY_REGION,
        "DeleteUserPoolReplica",
        &json!({ "UserPoolId": user_pool_id, "RegionName": row.replica_region }),
    );
    assert_eq!(
        deleted["UserPoolReplica"]["Status"].as_str(),
        Some(DELETING),
        "case {case:?}: the delete answers the replica it is removing, got {deleted}"
    );
    wait_for_status(emulator, row, &user_pool_id, None);

    // The Region holds no replica any more, so every operation addressing one is refused rather
    // than reviving it — and the pool's own PRIMARY entry is untouched by the removal.
    for operation in ["UpdateUserPoolReplica", "DeleteUserPoolReplica"] {
        let mut body = json!({ "UserPoolId": user_pool_id, "RegionName": row.replica_region });
        if operation == "UpdateUserPoolReplica" {
            body["Status"] = json!(ACTIVE);
        }
        let (status, payload) = idp_call(emulator, PRIMARY_REGION, operation, &body);
        assert_eq!(
            (status, refusal(&payload)),
            (400, (RESOURCE_NOT_FOUND, REPLICA_NOT_FOUND)),
            "case {case:?}: {operation} on the removed replica must be refused as not found, got \
             {status} with {payload}"
        );
    }
    let kept = listed_entry(emulator, case, PRIMARY_REGION, &user_pool_id, PRIMARY_REGION)
        .unwrap_or_else(|| panic!("case {case:?}: the pool's own Region is still listed"));
    assert_eq!(
        (kept["Status"].as_str(), kept["Role"].as_str()),
        (Some(ACTIVE), Some(PRIMARY)),
        "case {case:?}: removing a secondary replica leaves the primary as it was, got {kept}"
    );
    let after = listed_replica_regions(emulator, case, &user_pool_id);
    assert!(
        !after.iter().any(|region| region == row.replica_region),
        "case {case:?}: the pool listing must no longer report {} once the replica is removed, \
         got {after:?}",
        row.replica_region
    );
}

/// The Regions the account's pool LISTING reports for `user_pool_id`
/// (`UserPoolDescriptionType$ReplicaRegions`).
fn listed_replica_regions(emulator: &Started, case: &str, user_pool_id: &str) -> Vec<String> {
    let listed = idp(
        emulator,
        case,
        PRIMARY_REGION,
        "ListUserPools",
        // `MaxResults` is required on this listing and bounded at 60, which is more pools than
        // this suite creates.
        &json!({ "MaxResults": 60 }),
    );
    let pools = listed["UserPools"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: ListUserPools answers a list, got {listed}"));
    let pool = pools
        .iter()
        .find(|pool| pool["Id"] == json!(user_pool_id))
        .unwrap_or_else(|| panic!("case {case:?}: the pool is listed, got {listed}"));
    pool["ReplicaRegions"]
        .as_array()
        .map(|regions| {
            regions
                .iter()
                .filter_map(|region| region.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// RULE, over the whole lifecycle a client drives against a STARTED emulator: a created replica
/// settles `INACTIVE`, each `UpdateUserPoolReplica` status is stored and read back in either of
/// the pool's Regions, a deleted replica leaves `ListUserPoolReplicas`, and the removed replica's
/// Region is refused `ResourceNotFoundException` with one fixed sentence.
#[test]
fn a_started_emulator_serves_the_whole_user_pool_replica_lifecycle() {
    let emulator = Started::start();
    let account = account_of(&emulator);
    for row in CASES {
        lifecycle(&emulator, row, &account);
    }
}
