// SPDX-License-Identifier: CC0-1.0

//! The Slurm keys a cluster reports, and the Amazon Web Services Secrets Manager secrets they
//! name.
//!
//! RULE under test, asserted over a TABLE of clusters rather than one recorded call: PCS
//! generates the keys a Slurm cluster's daemons share and keeps each in a Secrets Manager
//! secret of its own, so
//!
//! * EVERY cluster reports `slurmConfiguration.authKey` — the shared Slurm key, "also known as
//!   the cluster secret" — by the `secretArn` and `secretVersion` of a secret this emulator
//!   really holds, whatever the request's own Slurm configuration said (there is one
//!   `SchedulerType` member, `SLURM`, so every cluster is a Slurm cluster);
//! * a cluster whose Slurm REST API is ENABLED (`slurmRest.mode` `STANDARD`) also reports
//!   `slurmConfiguration.jwtAuth.jwtKey`, the key that daemon verifies its JSON web tokens
//!   with, in a second such secret; one whose REST API is off reports no `jwtAuth` at all;
//! * the secret is PCS's OWN: it is named under the prefix AWS reserves for the service that
//!   manages a secret (a form no caller's `CreateSecret` can mint), reports that service as its
//!   `OwningService`, and refuses a caller's own `DeleteSecret`;
//! * what the secret HOLDS is the key material, so `GetSecretValue` on the ARN a cluster
//!   reports answers with it, under the version that cluster reports, and two clusters never
//!   share a key; the WHOLE value is the standard-alphabet base64 encoding of the key's raw
//!   bytes and nothing else — no envelope, member name, quoting or surrounding whitespace — so
//!   the strict decode the documented way of retrieving a cluster's key pipes it through yields
//!   the key; the version the cluster reports is the secret's CURRENT one, and a `VersionId`
//!   the secret holds no version under names no value;
//! * the keys are the CLUSTER's: a read never changes or re-mints them, an update that turns
//!   the REST API on adds the JWT key without touching the shared key, and deleting the cluster
//!   releases both secrets, after which the read of either key is refused;
//! * a key is reported for a daemon the cluster RUNS, so an update that turns the REST API OFF
//!   takes `jwtAuth` back off the cluster — exactly as it stops publishing that daemon's
//!   endpoint — and releases the secret that key lived in, while the shared key stays.
//!
//! The rows differ along what the rule generalises over: whether the create carried a
//! `slurmConfiguration` at all, whether it named the REST API and with which `SlurmRestMode`
//! member, and which other Slurm members it carried beside it.
//!
//! Secrets Manager is mounted beside PCS over one engine, exactly as the assembled emulator
//! mounts them, because the secrets read back here are real secrets of this emulator. Every
//! request of this suite is signed for a Region that is NOT the emulator default, so an ARN
//! read back here is one the call was answered in rather than a constant.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_sdk_secretsmanager::error::ProvideErrorMetadata;
use aws_sdk_secretsmanager::operation::get_secret_value::GetSecretValueError;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request of this suite is signed for.
const REGION: &str = "us-west-2";

/// The account every ARN below carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The service id a secret this service manages reports as its `OwningService`, which is also
/// the prefix its name is reserved under.
const OWNING_SERVICE_ID: &str = "pcs";

/// A SigV4 `Authorization` header scoped to `pcs` in [`REGION`]. The router resolves a
/// request's service from the credential scope, and the handlers read the Region out of it; the
/// signature is never checked, because request authentication is off below.
const SIGNED_FOR_PCS: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-west-2/pcs/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=deadbeef";

/// How long a poll for a condition the clock owes waits before giving up: generous, so a loaded
/// host cannot fail a test that a fast one passes.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one poll pass waits before looking again.
const POLL_PAUSE: Duration = Duration::from_millis(20);

/// The staging label Secrets Manager puts on a secret's current version, which is the version a
/// cluster reports for a key it has just been given.
const CURRENT_VERSION_STAGE: &str = "AWSCURRENT";

/// One emulator carrying PCS AND Secrets Manager on the same shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_pcs_awsparallelcomputingservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router
}

/// A Secrets Manager client for [`REGION`] over this emulator's own in-process callback — the
/// same seam the handler creates the secrets through, so what this reads back is what the
/// account holds.
fn secrets_manager(router: &MultiServiceRouter) -> ::aws_sdk_secretsmanager::Client {
    let callback = smithy_server_runtime::EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_secretsmanager::Config::builder()
        .behavior_version(::aws_sdk_secretsmanager::config::BehaviorVersion::latest())
        .region(::aws_sdk_secretsmanager::config::Region::new(
            REGION.to_string(),
        ))
        .endpoint_url(format!("https://secretsmanager.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_secretsmanager::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_secretsmanager::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_secretsmanager::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_secretsmanager::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_secretsmanager::Client::from_conf(config)
}

/// Call one PCS operation over the awsJson1_0 wire, signed for [`REGION`], and answer its
/// status and body.
///
/// The suite's own helper rather than [`crate::cluster_lifecycle::call`], which signs for the
/// emulator's default Region: the point of this one is the Region every ARN here is read in.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.0")
        .header(
            "x-amz-target",
            format!("AWSParallelComputingService.{operation}"),
        )
        .header("authorization", SIGNED_FOR_PCS)
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the request must build");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.body().clone();
    let parsed = if bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{operation} answered {status} with a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// [`call`] for an operation that must succeed.
async fn ok(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> Value {
    let (status, parsed) = call(router, operation, body.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} {body} expected 200, got {status} with {parsed}"
    );
    parsed
}

/// `GetCluster`'s `cluster`, read once the transition the clock owes the cluster has fallen
/// due. Polled for rather than waited out, so nothing here depends on how fast the host runs.
async fn active_cluster(router: &MultiServiceRouter, case: &str, identifier: &str) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let read = ok(
            router,
            case,
            "GetCluster",
            json!({ "clusterIdentifier": identifier }),
        )
        .await;
        if read["cluster"]["status"] == json!("ACTIVE") {
            return read["cluster"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: GetCluster {identifier} never reported ACTIVE, last answer {read}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The `secretArn`/`secretVersion` pair a cluster reports for one key, as plain text.
fn reported_key(cluster: &Value, member: &str) -> (String, String) {
    let key = match member {
        "authKey" => cluster["slurmConfiguration"]["authKey"].clone(),
        "jwtAuth" => cluster["slurmConfiguration"]["jwtAuth"]["jwtKey"].clone(),
        other => panic!("no cluster member named {other:?} carries a key"),
    };
    (
        key["secretArn"].as_str().unwrap_or_default().to_string(),
        key["secretVersion"].as_str().unwrap_or_default().to_string(),
    )
}

/// Assert that `secret_arn` names a secret THIS emulator holds, that it is a secret PCS owns,
/// and that its value is the key material the cluster reports through `key_member`, staked at
/// the version the cluster reported — and answer that value.
async fn asserted_secret(
    secrets: &::aws_sdk_secretsmanager::Client,
    case: &str,
    cluster_id: &str,
    (secret_arn, secret_version): (&str, &str),
    key_member: &str,
) -> String {
    assert!(
        !secret_arn.is_empty() && !secret_version.is_empty(),
        "case {case:?}: expected a secretArn and a secretVersion for {key_member:?}, got \
         {secret_arn:?} and {secret_version:?}"
    );
    let described = secrets
        .describe_secret()
        .secret_id(secret_arn)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: Secrets Manager holds no secret at {secret_arn}: {error}")
        });
    let name = described.name().unwrap_or_default().to_string();
    let reserved_prefix = format!("{OWNING_SERVICE_ID}!");
    assert!(
        name.starts_with(&reserved_prefix),
        "case {case:?}: expected the secret's name to start with {reserved_prefix:?}, got {name:?}"
    );
    assert!(
        name.contains(cluster_id),
        "case {case:?}: expected the secret of {cluster_id} to be named for it, got {name:?}"
    );
    let prefix = format!("arn:aws:secretsmanager:{REGION}:{ACCOUNT}:secret:{name}-");
    assert!(
        secret_arn.starts_with(&prefix),
        "case {case:?}: expected the reported ARN to be the one Secrets Manager allocated for \
         {name:?} in {REGION} (starting {prefix:?}), got {secret_arn:?}"
    );
    assert_eq!(
        described.owning_service(),
        Some(OWNING_SERVICE_ID),
        "case {case:?}: expected OwningService {OWNING_SERVICE_ID:?}, got {:?}",
        described.owning_service()
    );
    assert!(
        described.deleted_date().is_none(),
        "case {case:?}: expected a live secret, got one deleted at {:?}",
        described.deleted_date()
    );

    // A secret this service owns is not a caller's to take out of service.
    let refused = secrets.delete_secret().secret_id(secret_arn).send().await;
    assert!(
        refused.is_err(),
        "case {case:?}: a caller's own DeleteSecret on {secret_arn} must be refused, got \
         {refused:?}"
    );

    let held = secrets
        .get_secret_value()
        .secret_id(secret_arn)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the secret at {secret_arn} holds no value: {error}")
        });
    assert_eq!(
        held.version_id(),
        Some(secret_version),
        "case {case:?}: expected the cluster to report the version Secrets Manager staked, got \
         {:?}",
        held.version_id()
    );
    let material = held.secret_string().unwrap_or_default().to_string();
    let decoded = decoded_key_material(case, key_member, &material);
    assert!(
        !decoded.is_empty(),
        "case {case:?}: expected {key_member:?} to carry key material, got {material:?}"
    );
    material
}

/// The bytes one key secret's WHOLE value decodes to under the strict standard-alphabet base64
/// decode the documented way of retrieving a cluster's key pipes that value straight through
/// (`... --query SecretString --output text | base64 -d > slurm.key`).
///
/// The whole value has to satisfy it: an envelope around the key, a member name, quoting or
/// surrounding whitespace all fail here, exactly as they fail for a client that follows that
/// procedure. Re-encoding the bytes has to give the value back, which is what says the value is
/// the encoding of the key's bytes and nothing besides.
fn decoded_key_material(case: &str, key_member: &str, value: &str) -> Vec<u8> {
    assert!(
        !value.is_empty(),
        "case {case:?}: expected {key_member:?} to hold base64 key material, got an empty value"
    );
    let stray: Vec<char> = value
        .trim_end_matches('=')
        .chars()
        .filter(|character| {
            !(character.is_ascii_alphanumeric() || *character == '+' || *character == '/')
        })
        .collect();
    assert!(
        stray.is_empty(),
        "case {case:?}: expected {key_member:?}'s whole value to be standard-alphabet base64 and \
         nothing else, got {value:?} carrying {stray:?}"
    );
    let decoded = ::aws_smithy_types::base64::decode(value).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected {key_member:?}'s value to decode as base64, got {value:?} \
             ({error})"
        )
    });
    assert_eq!(
        ::aws_smithy_types::base64::encode(&decoded),
        value,
        "case {case:?}: expected {key_member:?}'s value to be exactly the base64 encoding of the \
         key's bytes, got {value:?}"
    );
    decoded
}

/// Poll until the secret at `secret_arn` has left Secrets Manager, asserting on every look that
/// it is at least on its way out.
async fn released_secret(secrets: &::aws_sdk_secretsmanager::Client, case: &str, secret_arn: &str) {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        match secrets.describe_secret().secret_id(secret_arn).send().await {
            Err(_) => return,
            Ok(described) => {
                assert!(
                    described.deleted_date().is_some(),
                    "case {case:?}: the secret at {secret_arn} must be released, got {described:?}"
                );
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: the secret at {secret_arn} never left Secrets Manager"
                );
                tokio::time::sleep(POLL_PAUSE).await;
            }
        }
    }
}

/// One row: the Slurm configuration the create carries, and whether the cluster must then
/// report a JWT key.
struct KeyCase {
    case: &'static str,
    cluster: &'static str,
    /// The `slurmConfiguration` the create carries, when it carries one.
    slurm: Option<Value>,
    /// Whether `slurmConfiguration.jwtAuth.jwtKey` must be reported, which the Slurm REST API
    /// being enabled decides.
    jwt_key: bool,
}

/// The rows, spanning the Slurm configurations a create can carry: none at all, one that names
/// no REST API, each `SlurmRestMode` member
/// (`smithy_query(query="shape",shape="SlurmRestMode")`: `STANDARD`, `NONE`), and one carrying
/// the other Slurm members beside an enabled REST API.
fn key_cases() -> Vec<KeyCase> {
    vec![
        KeyCase {
            case: "a create that names no Slurm configuration at all",
            cluster: "keys-no-slurm",
            slurm: None,
            jwt_key: false,
        },
        KeyCase {
            case: "a Slurm configuration that names no REST API",
            cluster: "keys-no-rest-member",
            slurm: Some(json!({ "scaleDownIdleTimeInSeconds": 600 })),
            jwt_key: false,
        },
        KeyCase {
            case: "the Slurm REST API left off",
            cluster: "keys-rest-none",
            slurm: Some(json!({ "slurmRest": { "mode": "NONE" } })),
            jwt_key: false,
        },
        KeyCase {
            case: "the Slurm REST API enabled",
            cluster: "keys-rest-standard",
            slurm: Some(json!({ "slurmRest": { "mode": "STANDARD" } })),
            jwt_key: true,
        },
        KeyCase {
            case: "an enabled REST API beside accounting and custom settings",
            cluster: "keys-rest-and-accounting",
            slurm: Some(json!({
                "scaleDownIdleTimeInSeconds": 900,
                "accounting": { "mode": "STANDARD", "defaultPurgeTimeInDays": 7 },
                "slurmCustomSettings": [{ "parameterName": "CpuBind", "parameterValue": "cores" }],
                "slurmRest": { "mode": "STANDARD" },
            })),
            jwt_key: true,
        },
    ]
}

/// The `CreateCluster` request for one row: the suite's required members, plus the row's own
/// Slurm configuration.
fn create_request(row: &KeyCase) -> Value {
    let mut body = crate::cluster_lifecycle::create_cluster(row.cluster, "SMALL");
    if let Some(slurm) = row.slurm.clone() {
        body["slurmConfiguration"] = slurm;
    }
    body
}

#[tokio::test]
async fn every_cluster_reports_slurm_keys_naming_secrets_this_emulator_holds() {
    let router = emulator();
    let secrets = secrets_manager(&router);
    let mut every_key: Vec<(String, String)> = Vec::new();

    for row in key_cases() {
        let case = row.case;
        let created = ok(&router, case, "CreateCluster", create_request(&row)).await;
        let cluster_id = created["cluster"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let created_auth = reported_key(&created["cluster"], "authKey");
        assert!(
            !created_auth.0.is_empty(),
            "case {case:?}: expected the create to report slurmConfiguration.authKey, got {created}"
        );

        // The read answers the same keys the create did, and reading twice neither moves nor
        // re-mints them: the key belongs to the cluster, not to the call.
        let settled = active_cluster(&router, case, &cluster_id).await;
        let read_auth = reported_key(&settled, "authKey");
        assert_eq!(
            read_auth, created_auth,
            "case {case:?}: expected GetCluster to report the key the create did, got {settled}"
        );
        let read_again = active_cluster(&router, case, row.cluster).await;
        assert_eq!(
            reported_key(&read_again, "authKey"),
            created_auth,
            "case {case:?}: expected a second read to report the same key, got {read_again}"
        );

        let auth_material = asserted_secret(
            &secrets,
            case,
            &cluster_id,
            (&read_auth.0, &read_auth.1),
            "authKey",
        )
        .await;
        every_key.push((format!("{case} authKey"), auth_material));

        if !row.jwt_key {
            assert!(
                settled["slurmConfiguration"]["jwtAuth"].is_null(),
                "case {case:?}: expected no jwtAuth for a cluster whose Slurm REST API is off, \
                 got {settled}"
            );
            continue;
        }
        let read_jwt = reported_key(&settled, "jwtAuth");
        assert_eq!(
            read_jwt,
            reported_key(&created["cluster"], "jwtAuth"),
            "case {case:?}: expected GetCluster to report the JWT key the create did, got {settled}"
        );
        assert_ne!(
            read_jwt.0, read_auth.0,
            "case {case:?}: expected the JWT key to live in a secret of its own, got {settled}"
        );
        let jwt_material = asserted_secret(
            &secrets,
            case,
            &cluster_id,
            (&read_jwt.0, &read_jwt.1),
            "jwtAuth.jwtKey",
        )
        .await;
        every_key.push((format!("{case} jwtKey"), jwt_material));
    }

    // No two keys of this account are the same key: each is generated for the one secret it
    // lives in.
    for (left, right) in (0..every_key.len()).flat_map(|left| {
        ((left + 1)..every_key.len()).map(move |right| (left, right))
    }) {
        assert_ne!(
            every_key[left].1, every_key[right].1,
            "case {:?} and {:?}: expected different key material, got the same",
            every_key[left].0, every_key[right].0
        );
    }
}

/// One row of the key-value table: how a cluster comes to hold its keys, and which of its
/// members then report one.
struct KeyValueCase {
    case: &'static str,
    cluster: &'static str,
    /// The `slurmConfiguration` the create carries, when it carries one.
    slurm: Option<Value>,
    /// Whether an `UpdateCluster` turns the Slurm REST API on after the create, so the row
    /// covers a key minted by an UPDATE beside the ones a create mints.
    enabled_by_update: bool,
    /// Whether the cluster then reports `slurmConfiguration.jwtAuth.jwtKey`.
    jwt_key: bool,
}

/// The rows, spanning what the rule generalises over: which KEY the secret holds (the shared
/// Slurm key, the JWT key), and which call MINTED it (a create that asked for nothing, a create
/// that enabled the Slurm REST API, an update that enabled it afterwards).
fn key_value_cases() -> Vec<KeyValueCase> {
    vec![
        KeyValueCase {
            case: "the shared key of a create that names no Slurm configuration",
            cluster: "value-no-slurm",
            slurm: None,
            enabled_by_update: false,
            jwt_key: false,
        },
        KeyValueCase {
            case: "both keys of a create that enables the Slurm REST API",
            cluster: "value-rest-standard",
            slurm: Some(json!({ "slurmRest": { "mode": "STANDARD" } })),
            enabled_by_update: false,
            jwt_key: true,
        },
        KeyValueCase {
            case: "a JWT key an update minted",
            cluster: "value-rest-turned-on",
            slurm: Some(json!({ "slurmRest": { "mode": "NONE" } })),
            enabled_by_update: true,
            jwt_key: true,
        },
    ]
}

#[tokio::test]
async fn a_reported_key_secret_holds_the_bare_base64_key_and_nothing_else() {
    let router = emulator();
    let secrets = secrets_manager(&router);

    for row in key_value_cases() {
        let case = row.case;
        ok(
            &router,
            case,
            "CreateCluster",
            create_request(&KeyCase {
                case,
                cluster: row.cluster,
                slurm: row.slurm.clone(),
                jwt_key: row.jwt_key,
            }),
        )
        .await;
        let mut cluster = active_cluster(&router, case, row.cluster).await;
        if row.enabled_by_update {
            ok(
                &router,
                case,
                "UpdateCluster",
                json!({
                    "clusterIdentifier": row.cluster,
                    "slurmConfiguration": { "slurmRest": { "mode": "STANDARD" } },
                }),
            )
            .await;
            cluster = active_cluster(&router, case, row.cluster).await;
        }

        let members: Vec<&str> = if row.jwt_key {
            vec!["authKey", "jwtAuth"]
        } else {
            vec!["authKey"]
        };
        for member in members {
            let (secret_arn, secret_version) = reported_key(&cluster, member);
            assert!(
                !secret_arn.is_empty() && !secret_version.is_empty(),
                "case {case:?}: expected {member:?} to report a secret, got {cluster}"
            );

            // Every way the documented retrieval can name the version resolves to the one value
            // the cluster's key lives in, and that value is the key's bytes base64-encoded and
            // nothing besides.
            let mut answers: Vec<(&str, String)> = Vec::new();
            for (how, answer) in [
                (
                    "the secret id alone",
                    secrets
                        .get_secret_value()
                        .secret_id(&secret_arn)
                        .send()
                        .await,
                ),
                (
                    "the version the cluster reports",
                    secrets
                        .get_secret_value()
                        .secret_id(&secret_arn)
                        .version_id(&secret_version)
                        .send()
                        .await,
                ),
                (
                    "the current staging label",
                    secrets
                        .get_secret_value()
                        .secret_id(&secret_arn)
                        .version_stage(CURRENT_VERSION_STAGE)
                        .send()
                        .await,
                ),
            ] {
                let answer = answer.unwrap_or_else(|error| {
                    panic!(
                        "case {case:?}: GetSecretValue on {member:?}'s secret {secret_arn} by \
                         {how} failed: {error}"
                    )
                });
                assert_eq!(
                    answer.version_id(),
                    Some(secret_version.as_str()),
                    "case {case:?}: expected GetSecretValue by {how} to answer the version \
                     {member:?} reports, got {:?}",
                    answer.version_id()
                );
                let value = answer.secret_string().unwrap_or_default().to_string();
                let decoded = decoded_key_material(case, member, &value);
                assert!(
                    !decoded.is_empty(),
                    "case {case:?}: expected {member:?}'s value read by {how} to decode to key \
                     material, got {value:?}"
                );
                answers.push((how, value));
            }
            let (first_how, first_value) = answers[0].clone();
            for (how, value) in &answers[1..] {
                assert_eq!(
                    value, &first_value,
                    "case {case:?}: expected {member:?}'s value read by {how} to be the one read \
                     by {first_how}, got {value:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn an_update_that_enables_the_slurm_rest_api_adds_the_jwt_key() {
    let router = emulator();
    let secrets = secrets_manager(&router);
    let case = "an update that turns the Slurm REST API on";
    let cluster = "keys-rest-turned-on";

    let created = ok(
        &router,
        case,
        "CreateCluster",
        create_request(&KeyCase {
            case,
            cluster,
            slurm: Some(json!({ "slurmRest": { "mode": "NONE" } })),
            jwt_key: false,
        }),
    )
    .await;
    let cluster_id = created["cluster"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let before = active_cluster(&router, case, cluster).await;
    let auth_before = reported_key(&before, "authKey");
    assert!(
        before["slurmConfiguration"]["jwtAuth"].is_null(),
        "case {case:?}: expected no jwtAuth before the REST API is enabled, got {before}"
    );

    let updated = ok(
        &router,
        case,
        "UpdateCluster",
        json!({
            "clusterIdentifier": cluster,
            "slurmConfiguration": { "slurmRest": { "mode": "STANDARD" } },
        }),
    )
    .await;
    let jwt = reported_key(&updated["cluster"], "jwtAuth");
    assert!(
        !jwt.0.is_empty(),
        "case {case:?}: expected the update to report slurmConfiguration.jwtAuth.jwtKey, got \
         {updated}"
    );
    assert_eq!(
        reported_key(&updated["cluster"], "authKey"),
        auth_before,
        "case {case:?}: expected the shared Slurm key to be left exactly as it was, got {updated}"
    );
    asserted_secret(
        &secrets,
        case,
        &cluster_id,
        (&jwt.0, &jwt.1),
        "jwtAuth.jwtKey",
    )
    .await;

    // A later update neither re-mints a key the cluster already holds nor drops one.
    let settled = active_cluster(&router, case, cluster).await;
    assert_eq!(
        (
            reported_key(&settled, "authKey"),
            reported_key(&settled, "jwtAuth")
        ),
        (auth_before.clone(), jwt.clone()),
        "case {case:?}: expected the read after the update to report both keys unchanged, got \
         {settled}"
    );
    let again = ok(
        &router,
        case,
        "UpdateCluster",
        json!({
            "clusterIdentifier": cluster,
            "slurmConfiguration": { "scaleDownIdleTimeInSeconds": 1200 },
        }),
    )
    .await;
    assert_eq!(
        (
            reported_key(&again["cluster"], "authKey"),
            reported_key(&again["cluster"], "jwtAuth")
        ),
        (auth_before, jwt),
        "case {case:?}: expected a further update to leave both keys where they were, got {again}"
    );
}

/// One row of the Slurm REST API switch table: how the cluster came to hold its JWT key, the
/// `slurmConfiguration` the update under test carries, and whether the cluster's REST API is
/// still on once that update has been applied.
struct RestSwitchCase {
    case: &'static str,
    cluster: &'static str,
    /// Whether the CREATE enabled the REST API. Where it did not, an update turns it on before
    /// the update under test, so the key that update takes off was minted by an update rather
    /// than by the create.
    enabled_by_create: bool,
    /// The `slurmConfiguration` the update under test carries.
    update: Value,
    /// Whether the Slurm REST API is still on afterwards, which decides both whether the
    /// cluster reports `jwtAuth` and whether it publishes that daemon's endpoint.
    rest_after: bool,
}

/// The rows, spanning what the rule generalises over: how the cluster came to hold the key,
/// which `SlurmRestMode` member the update names for the REST API
/// (`smithy_query(query="shape",shape="SlurmRestMode")`: `STANDARD`, `NONE`) or whether it names
/// the member at all, and which other Slurm members the update carries beside it.
fn rest_switch_cases() -> Vec<RestSwitchCase> {
    vec![
        RestSwitchCase {
            case: "an update that turns the REST API off",
            cluster: "keys-rest-turned-off",
            enabled_by_create: true,
            update: json!({ "slurmRest": { "mode": "NONE" } }),
            rest_after: false,
        },
        RestSwitchCase {
            case: "an update that turns the REST API off beside other Slurm members",
            cluster: "keys-rest-off-with-members",
            enabled_by_create: true,
            update: json!({
                "slurmRest": { "mode": "NONE" },
                "scaleDownIdleTimeInSeconds": 1200,
                "accounting": { "mode": "STANDARD", "defaultPurgeTimeInDays": 7 },
            }),
            rest_after: false,
        },
        RestSwitchCase {
            case: "an update that turns off a REST API an earlier update turned on",
            cluster: "keys-rest-on-then-off",
            enabled_by_create: false,
            update: json!({ "slurmRest": { "mode": "NONE" } }),
            rest_after: false,
        },
        RestSwitchCase {
            case: "an update that names the REST API as STANDARD again",
            cluster: "keys-rest-named-again",
            enabled_by_create: true,
            update: json!({ "slurmRest": { "mode": "STANDARD" } }),
            rest_after: true,
        },
        RestSwitchCase {
            case: "an update that leaves the REST API alone",
            cluster: "keys-rest-untouched",
            enabled_by_create: true,
            update: json!({ "scaleDownIdleTimeInSeconds": 900 }),
            rest_after: true,
        },
    ]
}

/// The endpoint type the Slurm REST daemon is published on — a modelled `EndpointType` member
/// (`smithy_query(query="shape",shape="EndpointType")`: `SLURMCTLD`, `SLURMDBD`, `SLURMRESTD`).
const REST_ENDPOINT_TYPE: &str = "SLURMRESTD";

/// The `type` of every endpoint a cluster publishes.
fn endpoint_types(cluster: &Value) -> Vec<String> {
    cluster["endpoints"]
        .as_array()
        .map(|endpoints| {
            endpoints
                .iter()
                .map(|endpoint| endpoint["type"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn an_update_that_disables_the_slurm_rest_api_takes_the_jwt_key_off() {
    let router = emulator();
    let secrets = secrets_manager(&router);

    for row in rest_switch_cases() {
        let case = row.case;
        let created_mode = if row.enabled_by_create {
            "STANDARD"
        } else {
            "NONE"
        };
        let created = ok(
            &router,
            case,
            "CreateCluster",
            create_request(&KeyCase {
                case,
                cluster: row.cluster,
                slurm: Some(json!({ "slurmRest": { "mode": created_mode } })),
                jwt_key: row.enabled_by_create,
            }),
        )
        .await;
        let cluster_id = created["cluster"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !row.enabled_by_create {
            ok(
                &router,
                case,
                "UpdateCluster",
                json!({
                    "clusterIdentifier": row.cluster,
                    "slurmConfiguration": { "slurmRest": { "mode": "STANDARD" } },
                }),
            )
            .await;
        }

        // The cluster under test runs the REST daemon: it reports the JWT key that daemon
        // verifies its tokens with, in a secret this emulator holds, and publishes the daemon's
        // endpoint.
        let before = active_cluster(&router, case, row.cluster).await;
        let auth_before = reported_key(&before, "authKey");
        let jwt_before = reported_key(&before, "jwtAuth");
        assert!(
            !jwt_before.0.is_empty(),
            "case {case:?}: expected a jwtAuth.jwtKey while the Slurm REST API is on, got {before}"
        );
        asserted_secret(
            &secrets,
            case,
            &cluster_id,
            (&jwt_before.0, &jwt_before.1),
            "jwtAuth.jwtKey",
        )
        .await;
        assert!(
            endpoint_types(&before).iter().any(|r#type| r#type == REST_ENDPOINT_TYPE),
            "case {case:?}: expected a {REST_ENDPOINT_TYPE} endpoint while the Slurm REST API is \
             on, got {:?}",
            endpoint_types(&before)
        );

        let updated = ok(
            &router,
            case,
            "UpdateCluster",
            json!({
                "clusterIdentifier": row.cluster,
                "slurmConfiguration": row.update.clone(),
            }),
        )
        .await;
        let settled = active_cluster(&router, case, row.cluster).await;

        // The shared Slurm key belongs to the cluster whichever way the REST API went: every
        // cluster is a Slurm cluster, so nothing here touches it.
        assert_eq!(
            reported_key(&settled, "authKey"),
            auth_before,
            "case {case:?}: expected the shared Slurm key to be left exactly as it was, got \
             {settled}"
        );
        asserted_secret(
            &secrets,
            case,
            &cluster_id,
            (&auth_before.0, &auth_before.1),
            "authKey",
        )
        .await;

        if row.rest_after {
            // An update that leaves the daemon running leaves its key where it was, in the
            // secret it already lived in.
            for (when, answer) in [
                ("the update's own answer", &updated["cluster"]),
                ("the read after it", &settled),
            ] {
                assert_eq!(
                    reported_key(answer, "jwtAuth"),
                    jwt_before,
                    "case {case:?}: expected {when} to report the JWT key unchanged, got {answer}"
                );
            }
            assert!(
                endpoint_types(&settled).iter().any(|r#type| r#type == REST_ENDPOINT_TYPE),
                "case {case:?}: expected the {REST_ENDPOINT_TYPE} endpoint to stay published, \
                 got {:?}",
                endpoint_types(&settled)
            );
            asserted_secret(
                &secrets,
                case,
                &cluster_id,
                (&jwt_before.0, &jwt_before.1),
                "jwtAuth.jwtKey",
            )
            .await;
            continue;
        }

        // The daemon is off, so the member reporting its key is gone — from the update's own
        // answer and from every later read — and so is the endpoint it was published on.
        for (when, answer) in [
            ("the update's own answer", &updated["cluster"]),
            ("the read after it", &settled),
        ] {
            assert!(
                answer["slurmConfiguration"]["jwtAuth"].is_null(),
                "case {case:?}: expected no jwtAuth in {when} once the Slurm REST API is off, \
                 got {answer}"
            );
        }
        assert!(
            !endpoint_types(&settled).iter().any(|r#type| r#type == REST_ENDPOINT_TYPE),
            "case {case:?}: expected no {REST_ENDPOINT_TYPE} endpoint once the Slurm REST API is \
             off, got {:?}",
            endpoint_types(&settled)
        );

        // The secret that key lived in is released rather than left behind.
        released_secret(&secrets, case, &jwt_before.0).await;

        // And nothing brings the member back: a later update neither re-mints the key nor
        // reports the secret that is gone.
        let again = ok(
            &router,
            case,
            "UpdateCluster",
            json!({
                "clusterIdentifier": row.cluster,
                "slurmConfiguration": { "scaleDownIdleTimeInSeconds": 700 },
            }),
        )
        .await;
        assert!(
            again["cluster"]["slurmConfiguration"]["jwtAuth"].is_null(),
            "case {case:?}: expected a further update to report no jwtAuth, got {again}"
        );
    }
}

#[tokio::test]
async fn deleting_a_cluster_releases_the_secrets_its_keys_lived_in() {
    let router = emulator();
    let secrets = secrets_manager(&router);
    let case = "a deleted cluster";
    let cluster = "keys-released-on-delete";

    ok(
        &router,
        case,
        "CreateCluster",
        create_request(&KeyCase {
            case,
            cluster,
            slurm: Some(json!({ "slurmRest": { "mode": "STANDARD" } })),
            jwt_key: true,
        }),
    )
    .await;
    let settled = active_cluster(&router, case, cluster).await;
    let auth_arn = reported_key(&settled, "authKey").0;
    let jwt_arn = reported_key(&settled, "jwtAuth").0;
    assert!(
        !auth_arn.is_empty() && !jwt_arn.is_empty(),
        "case {case:?}: expected both keys before the delete, got {settled}"
    );

    ok(
        &router,
        case,
        "DeleteCluster",
        json!({ "clusterIdentifier": cluster }),
    )
    .await;
    released_secret(&secrets, case, &auth_arn).await;
    released_secret(&secrets, case, &jwt_arn).await;
}

/// `VersionId` values no version of a cluster's key secret carries, each within the width the
/// member declares (`SecretVersionIdType`, length 32..64, "This value is typically a UUID-type
/// value with 32 hexadecimal digits" —
/// `smithy_query(query="shape",shape="SecretVersionIdType",model_path="services/service-com-amazonaws-secretsmanager-secretsmanager/smithy-model/com-amazonaws-secretsmanager-secretsmanager.json")`).
///
/// The rows differ along the FORM an unknown id can take and along the member's published
/// bounds: the 32 hexadecimal digits the member documents (its lower bound), the 36-character
/// rendering a version id is actually written as, and the 64 characters its upper bound allows.
/// None can collide with a version this emulator staked, which is 16 bytes of entropy rendered
/// as a UUID.
fn unknown_version_ids() -> Vec<(&'static str, String)> {
    vec![
        (
            "the 32 hexadecimal digits the member documents",
            "0".repeat(32),
        ),
        (
            "the 36-character rendering a version id is written as",
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        (
            "the 64 characters the member's upper bound allows",
            "f".repeat(64),
        ),
    ]
}

/// The error one refused `GetSecretValue` answered, asserted to be the not-found refusal
/// carrying `message`.
fn asserted_not_found(case: &str, how: &str, refused: GetSecretValueError, message: &str) {
    assert_eq!(
        ProvideErrorMetadata::code(&refused),
        Some("ResourceNotFoundException"),
        "case {case:?}: expected the read by {how} to be refused as not found, got {refused:?}"
    );
    assert_eq!(
        ProvideErrorMetadata::message(&refused),
        Some(message),
        "case {case:?}: expected the read by {how} to answer {message:?}, got {refused:?}"
    );
}

/// The whole documented procedure for retrieving a cluster's key, over a TABLE of the members a
/// cluster reports a key by: the version the cluster reports is the secret's current one, the
/// value read at that version is the bare base64 key the procedure pipes through a decoder, a
/// `VersionId` the secret holds no version under is refused, and once the cluster is gone the
/// read of its key is refused too.
#[tokio::test]
async fn the_documented_cluster_key_retrieval_resolves_decodes_and_is_refused_after_delete() {
    let router = emulator();
    let secrets = secrets_manager(&router);
    let case = "the documented retrieval of a cluster's keys";
    let cluster = "keys-documented-retrieval";

    let created = ok(
        &router,
        case,
        "CreateCluster",
        create_request(&KeyCase {
            case,
            cluster,
            // A cluster whose Slurm REST API is on reports BOTH keys, so the table below spans
            // the shared Slurm key and the JWT key.
            slurm: Some(json!({ "slurmRest": { "mode": "STANDARD" } })),
            jwt_key: true,
        }),
    )
    .await;
    let cluster_id = created["cluster"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let settled = active_cluster(&router, case, cluster).await;

    let mut reported: Vec<(&str, String)> = Vec::new();
    for key_member in ["authKey", "jwtAuth"] {
        let (secret_arn, secret_version) = reported_key(&settled, key_member);

        // The secret is PCS's own, holds the key the cluster reports, and holds it as the bare
        // base64 value the documented procedure decodes.
        asserted_secret(
            &secrets,
            case,
            &cluster_id,
            (&secret_arn, &secret_version),
            key_member,
        )
        .await;

        // The version the cluster reports is the secret's CURRENT version, which is why the
        // documented read resolves that value whether it names the version or the label.
        let described = secrets
            .describe_secret()
            .secret_id(&secret_arn)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: Secrets Manager holds no secret at {secret_arn}: {error}")
            });
        let stages: Vec<String> = described
            .version_ids_to_stages()
            .and_then(|staged| staged.get(&secret_version))
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            stages,
            vec![CURRENT_VERSION_STAGE.to_string()],
            "case {case:?}: expected {key_member:?}'s version {secret_version} to carry only \
             {CURRENT_VERSION_STAGE:?}, got {stages:?}"
        );

        // A `VersionId` the secret holds no version under names no value, in every form such an
        // id can take.
        for (how, version_id) in unknown_version_ids() {
            let refused = secrets
                .get_secret_value()
                .secret_id(&secret_arn)
                .version_id(&version_id)
                .send()
                .await
                .err()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected the read of {key_member:?} at {how} \
                         ({version_id}) to be refused"
                    )
                });
            asserted_not_found(
                case,
                how,
                refused.into_service_error(),
                &service_com_amazonaws_secretsmanager_secretsmanager::state::value_version_not_found_message(
                    &version_id,
                ),
            );
        }
        reported.push((key_member, secret_arn));
    }

    // The keys go with the cluster: once it is gone, its secrets are gone and the read the
    // documented procedure makes is refused rather than answering stale key material.
    ok(
        &router,
        case,
        "DeleteCluster",
        json!({ "clusterIdentifier": cluster }),
    )
    .await;
    for (key_member, secret_arn) in &reported {
        released_secret(&secrets, case, secret_arn).await;
        let refused = secrets
            .get_secret_value()
            .secret_id(secret_arn)
            .send()
            .await
            .err()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the read of {key_member:?}'s released secret \
                     {secret_arn} to be refused"
                )
            });
        asserted_not_found(
            case,
            "the released secret's own ARN",
            refused.into_service_error(),
            service_com_amazonaws_secretsmanager_secretsmanager::state::SECRET_NOT_FOUND_MESSAGE,
        );
    }
}
