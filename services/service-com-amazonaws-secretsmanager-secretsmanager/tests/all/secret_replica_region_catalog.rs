// SPDX-License-Identifier: CC0-1.0

//! Which Region codes a caller may name a replica of a secret in: the ones that name an
//! AWS Region.
//!
//! `RegionType` is modelled `@length` 1..128 with `@pattern "^([a-z]+-)+\d+$"` (this
//! service's Smithy model), and endless values satisfy that pattern while naming no
//! Region at all. A replica is a secret in an AWS Region, so a Region code the member
//! carries has to name one: a value inside the traits that names no Region is
//! `InvalidParameterException` at HTTP 400 with the service's one sentence for it, and the
//! request changes nothing — neither the replica it would have added nor the one it would
//! have removed.
//!
//! The rule holds of every member that names a replica Region: `AddReplicaRegions` in
//! `ReplicateSecretToRegions` and in `CreateSecret`, and `RemoveReplicaRegions` in
//! `RemoveRegionsFromReplication`.
//!
//! Every test is a TABLE over the class the rule generalises: which operation carries the
//! Region, which member, where in the list the bad code sits, and what shape the code has
//! — a Region-like value whose suffix no Region publishes, a plausible misspelling, a
//! Region of no partition, and a value that is only pattern-legal. The accepted rows are
//! Region codes of the published catalog (`emulator_telemetry::policy::KNOWN_REGIONS`,
//! "every AWS region the wire may carry"), including Regions this issue did not cite.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and so the Region every secret it
/// creates is homed in.
const REGION: &str = "us-west-2";

/// The one sentence this service refuses a Region code that names no Region with:
/// asserted as a literal rather than read from the crate, so the suite pins the text.
const INVALID_REPLICA_REGION: &str = "Invalid replica region.";

/// The modelled error class it is refused in.
const PARAMETER: &str = "InvalidParameterException";

/// Region codes that satisfy `RegionType`'s pattern and name no AWS Region: a published
/// Region's prefix with a number no Region carries, a misspelling, a Region-like code of
/// no partition, and a value that is only pattern-legal.
const NOT_REGIONS: &[(&str, &str)] = &[
    ("a published prefix with a number no Region carries", "us-west-9"),
    ("a misspelled Region", "eu-wset-1"),
    ("a Region-like code of no partition", "zz-central-1"),
    ("a pattern-legal value naming nothing", "emu-region-1"),
    ("a plausible but unpublished Region", "ap-northeast-9"),
];

/// A SigV4 header naming `secretsmanager` in [`REGION`]; the router routes on the
/// credential scope and the emulator verifies signatures only when an authenticator is
/// registered, which this harness does not do.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-west-2/secretsmanager/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=deadbeef";

/// A fresh emulator holding only this service, over its own engine.
fn emulator() -> MultiServiceRouter {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(EmulatedService::new(engine));
    router
}

/// Send one `awsJson1_1` request and return its status and JSON body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("secretsmanager.{operation}"))
        .header("authorization", AUTHORIZATION)
        .body(bytes::Bytes::from(
            serde_json::to_vec(&crate::secret_client_request_token::with_staked_version(
                operation, body,
            ))
            .expect("the request body is serializable"),
        ))
        .expect("a valid request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Send one request that must succeed, and return its body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = call(router, operation, &body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {operation}, got {status} with body {parsed}"
    );
    parsed
}

/// The status, the error class and the message one request is answered with.
async fn answer(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
) -> (u16, String, String) {
    let (status, parsed) = call(router, operation, &body).await;
    let raw = parsed
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    (
        status,
        raw.split('#').next_back().unwrap_or(raw).to_string(),
        parsed
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// The Regions a secret's `ReplicationStatus` reports, in the order it reports them.
fn replica_regions(parsed: &Value) -> Vec<String> {
    parsed
        .get("ReplicationStatus")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("Region").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: every operation that takes a replica Region refuses a Region code that names no
/// AWS Region, with the one sentence for it, and changes nothing.
///
/// The rows differ along the operation and the member carrying the code, the shape of the
/// code ([`NOT_REGIONS`]) and where in the list it sits — alone, first beside a published
/// Region, and last.
#[tokio::test]
async fn a_region_code_that_names_no_aws_region_is_refused() {
    let router = emulator();
    let name = "replicated";
    let held = "eu-west-1";
    ok(
        &router,
        "CreateSecret",
        json!({"Name": name, "SecretString": "s3cret"}),
        "setup",
    )
    .await;
    // One replica in a published Region, which every refusal below has to leave in place.
    ok(
        &router,
        "ReplicateSecretToRegions",
        json!({"SecretId": name, "AddReplicaRegions": [{"Region": held}]}),
        "setup",
    )
    .await;

    for (shape, not_a_region) in NOT_REGIONS {
        // (case, the operation, the body naming the code)
        let rows: Vec<(String, &str, Value)> = vec![
            (
                format!("{shape}, alone in AddReplicaRegions"),
                "ReplicateSecretToRegions",
                json!({"SecretId": name, "AddReplicaRegions": [{"Region": not_a_region}]}),
            ),
            (
                format!("{shape}, beside a published Region in AddReplicaRegions"),
                "ReplicateSecretToRegions",
                json!({
                    "SecretId": name,
                    "AddReplicaRegions": [
                        {"Region": "us-east-1"},
                        {"Region": not_a_region},
                    ],
                }),
            ),
            (
                format!("{shape}, alone in RemoveReplicaRegions"),
                "RemoveRegionsFromReplication",
                json!({"SecretId": name, "RemoveReplicaRegions": [not_a_region]}),
            ),
            (
                format!("{shape}, before a Region holding a replica"),
                "RemoveRegionsFromReplication",
                json!({"SecretId": name, "RemoveReplicaRegions": [not_a_region, held]}),
            ),
            (
                format!("{shape}, in a create's AddReplicaRegions"),
                "CreateSecret",
                json!({
                    "Name": format!("created-in-{not_a_region}"),
                    "SecretString": "s3cret",
                    "AddReplicaRegions": [{"Region": not_a_region}],
                }),
            ),
        ];

        for (case, operation, body) in rows {
            let (status, code, message) = answer(&router, operation, body).await;
            assert_eq!(
                (status, code.as_str(), message.as_str()),
                (400, PARAMETER, INVALID_REPLICA_REGION),
                "case {case:?}: expected 400 {PARAMETER} {INVALID_REPLICA_REGION:?} from \
                 {operation}, got {status} {code} {message:?}"
            );
        }

        // Nothing moved: the replica the setup created is still the only one, and the
        // secret the refused create named was never stored.
        let described = ok(
            &router,
            "DescribeSecret",
            json!({"SecretId": name}),
            shape,
        )
        .await;
        assert_eq!(
            replica_regions(&described),
            vec![held.to_string()],
            "case {shape:?}: expected the refusals to change no replica, got {described}"
        );
        let (status, code, _) = answer(
            &router,
            "DescribeSecret",
            json!({"SecretId": format!("created-in-{not_a_region}")}),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "ResourceNotFoundException"),
            "case {shape:?}: expected the refused create to have stored no secret, got {status} \
             {code}"
        );
    }
}

/// RULE: a Region code the published catalog holds is accepted wherever a replica Region
/// is named, whichever Region it is — including Regions no recording of this service
/// cites — and removing one that holds no replica is still accepted, because a Region
/// that holds no replica has nothing to delete.
///
/// The rows are Region codes of the catalog spanning its partitions and its newer
/// additions, each replicated to and then removed again.
#[tokio::test]
async fn every_published_region_may_hold_a_replica() {
    // Published Regions (`emulator_telemetry::policy::KNOWN_REGIONS`), spanning the
    // commercial, GovCloud, China and ISO partitions and the Regions added most recently.
    let rows = [
        "il-central-1",
        "ap-southeast-4",
        "ca-west-1",
        "mx-central-1",
        "us-gov-east-1",
        "cn-northwest-1",
        "us-isof-south-1",
        "eu-central-2",
    ];

    let router = emulator();
    for (index, region) in rows.iter().enumerate() {
        assert!(
            ::emulator_telemetry::policy::KNOWN_REGIONS.contains(region),
            "case {region:?}: the row has to be a published Region"
        );
        let name = format!("published-region-{index}");
        let case = *region;
        ok(
            &router,
            "CreateSecret",
            json!({"Name": &name, "SecretString": "s3cret"}),
            case,
        )
        .await;
        let replicated = ok(
            &router,
            "ReplicateSecretToRegions",
            json!({"SecretId": &name, "AddReplicaRegions": [{"Region": region}]}),
            case,
        )
        .await;
        assert_eq!(
            replica_regions(&replicated),
            vec![(*region).to_string()],
            "case {case:?}: expected the replica to be recorded, got {replicated}"
        );

        // Removing a published Region that holds no replica of this secret is accepted
        // and removes nothing, which is what makes the removal idempotent.
        let removed = ok(
            &router,
            "RemoveRegionsFromReplication",
            json!({"SecretId": &name, "RemoveReplicaRegions": ["ap-east-2"]}),
            case,
        )
        .await;
        assert_eq!(
            replica_regions(&removed),
            vec![(*region).to_string()],
            "case {case:?}: expected a Region holding no replica to remove nothing, got {removed}"
        );

        let removed = ok(
            &router,
            "RemoveRegionsFromReplication",
            json!({"SecretId": &name, "RemoveReplicaRegions": [region]}),
            case,
        )
        .await;
        assert!(
            replica_regions(&removed).is_empty(),
            "case {case:?}: expected the replica to be gone, got {removed}"
        );
    }

    // A create may name a published Region too, and the secret is stored with it.
    let case = "a create naming a published Region";
    let created = ok(
        &router,
        "CreateSecret",
        json!({
            "Name": "created-replicated",
            "SecretString": "s3cret",
            "AddReplicaRegions": [{"Region": "sa-east-1"}],
        }),
        case,
    )
    .await;
    assert_eq!(
        replica_regions(&created),
        vec!["sa-east-1".to_string()],
        "case {case:?}: expected the replica the create named, got {created}"
    );
    assert_ne!(
        REGION, "sa-east-1",
        "the replica Region has to differ from the secret's own"
    );
}
