// SPDX-License-Identifier: CC0-1.0

//! The identity of the DataSync-managed secret a transfer location holds, driven end to
//! end over HTTP.
//!
//! RULE: a secret DataSync manages for a location belongs to THAT location — one location
//! has one DataSync-managed secret — so the ARN a read reports for it is the location's own
//! handle: every read of the location reports the same ARN, an update that supplies a fresh
//! credential replaces what is INSIDE that secret rather than giving the location a
//! different one, an update that re-encrypts it under a customer-managed key moves no
//! secret either, and no two locations are ever reported holding one secret.
//!
//! That handle is what a client acts on — it grants access to it in a policy, audits it,
//! or passes it back in a secret-configuration member — so a read that answered a
//! different ARN each time would name a secret the location does not hold.
//!
//! The rows span both kinds of location whose create mints a DataSync-managed secret and
//! whose update can replace the credential in it (Azure Blob Storage, with a shared access
//! signature, and object storage, with a secret key), and for each the updates the rule
//! generalises over: one declaring nothing, one declaring an unrelated member, one
//! replacing the credential, and one re-encrypting it under the caller's own KMS key.
//!
//! Every case goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router. Nothing reaches into the state struct, so a response that is not
//! computed from persisted state cannot pass.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for. It is deliberately NOT the emulator's
/// default, so an ARN that carries it proves the region came from the request's SigV4
/// credential scope.
const SIGNED_REGION: &str = "us-west-2";

/// The canonical account id every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// What the name of a secret DataSync manages for a caller opens with: the namespace a
/// managing service reserves for its own secrets.
const MANAGED_SECRET_NAME_PREFIX: &str = "datasync!";

/// A shared access signature token, shaped like the one the modelled `AzureBlobSasToken`
/// member documents.
const SAS_TOKEN: &str =
    "sp=r&st=2026-01-01T00:00:00Z&se=2026-01-02T00:00:00Z&sv=2021-06-08&sr=c&sig=ZXhhbXBsZQ%3D%3D";

/// A second shared access signature token: rotating the credential is one of the updates
/// the rule generalises over.
const ROTATED_SAS_TOKEN: &str =
    "sp=rw&st=2026-02-01T00:00:00Z&se=2026-02-02T00:00:00Z&sv=2021-06-08&sr=c&sig=cm90YXRlZA%3D%3D";

/// A customer-managed KMS key, as the modelled `KmsKeyArn` member spells one.
const KMS_KEY_ARN: &str =
    "arn:aws:kms:us-west-2:000000000000:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// A router with just this service mounted on a fresh engine.
fn service() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router
        .register_service(service_com_amazonaws_datasync_fmrsservice::EmulatedService::new(engine));
    router
}

/// One `awsJson1_1` call, returning the HTTP status and the parsed response body.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("FmrsService.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDDATASYNCTEST/20260101/{SIGNED_REGION}\
                 /datasync/aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&payload)
            .unwrap_or_else(|_| json!({ "__unparsed": String::from_utf8_lossy(&payload) }))
    };
    (status, parsed)
}

/// A call that must succeed, returning its body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: Value, case: &str) -> Value {
    let (status, parsed) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
    );
    parsed
}

/// A required string member of a response body.
fn string(body: &Value, member: &str, case: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string {member}, got {body}"))
        .to_string()
}

/// Assert `arn` has the form Secrets Manager hands the ARN of a secret a service manages
/// for a caller out in: this emulator's own `secretsmanager` namespace for the signed
/// Region and account, a `secret:` resource, a name in the managing service's own
/// namespace, and the hyphen and six letters-or-digits that service "automatically adds …
/// after the secret name".
fn assert_managed_secret_arn(arn: &str, case: &str) {
    let prefix = format!("arn:aws:secretsmanager:{SIGNED_REGION}:{ACCOUNT}:secret:");
    let name = arn.strip_prefix(&prefix).unwrap_or_else(|| {
        panic!("case {case:?}: expected a secret ARN under {prefix:?}, got {arn:?}")
    });
    let (stem, suffix) = name.rsplit_once('-').unwrap_or_else(|| {
        panic!("case {case:?}: expected a hyphen before the ARN's six characters, got {arn:?}")
    });
    assert!(
        stem.starts_with(MANAGED_SECRET_NAME_PREFIX),
        "case {case:?}: expected a name under {MANAGED_SECRET_NAME_PREFIX:?}, got {arn:?}"
    );
    assert!(
        suffix.len() == 6 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "case {case:?}: expected six letters-or-digits after the name, got {suffix:?}"
    );
}

/// The ARN of the DataSync-managed secret `described` reports, under whichever of the two
/// managed members is in force — the Amazon Web Services-managed key, or the caller's own.
fn reported_managed_secret(described: &Value, member: &str, case: &str) -> String {
    for other in ["ManagedSecretConfig", "CmkSecretConfig", "CustomSecretConfig"] {
        assert!(
            other == member || described[other].is_null(),
            "case {case:?}: expected only {member}, got {described}"
        );
    }
    string(&described[member], "SecretArn", case)
}

/// One update of a location, and which secret member the read taken after it reports the
/// location's managed secret under.
struct Change {
    case: &'static str,
    /// The members this update declares, beside the `LocationArn`.
    update: Value,
    /// `ManagedSecretConfig` while DataSync encrypts the secret with the Amazon Web
    /// Services-managed key, `CmkSecretConfig` once the caller's own key encrypts it.
    member: &'static str,
}

/// One kind of location that holds a DataSync-managed secret: the operations that create,
/// read and change it, the create that mints the secret, and the changes applied to it in
/// order.
struct Row {
    case: &'static str,
    create: &'static str,
    describe: &'static str,
    update: &'static str,
    /// The create's members. Two locations are created from it, so the two differ in
    /// nothing a request can carry.
    request: Value,
    changes: Vec<Change>,
}

/// RULE: the DataSync-managed secret a location holds is the location's own, so every read
/// of that location reports the same secret ARN — through a credential replacement, an
/// unrelated change and a re-encryption under the caller's key — and two locations never
/// report the same secret.
#[tokio::test]
async fn a_location_reports_one_managed_secret_for_its_lifetime() {
    let rows = vec![
        Row {
            case: "an Azure Blob Storage shared access signature",
            create: "CreateLocationAzureBlob",
            describe: "DescribeLocationAzureBlob",
            update: "UpdateLocationAzureBlob",
            request: json!({
                "ContainerUrl": "https://identity.blob.core.windows.net/transfer-in",
                "AuthenticationType": "SAS",
                "SasConfiguration": { "Token": SAS_TOKEN },
            }),
            changes: vec![
                Change {
                    case: "an update that declares nothing",
                    update: json!({}),
                    member: "ManagedSecretConfig",
                },
                Change {
                    case: "a virtual directory, which is no credential of its own",
                    update: json!({ "Subdirectory": "/images" }),
                    member: "ManagedSecretConfig",
                },
                Change {
                    case: "a rotated shared access signature",
                    update: json!({ "SasConfiguration": { "Token": ROTATED_SAS_TOKEN } }),
                    member: "ManagedSecretConfig",
                },
                Change {
                    case: "the credential re-encrypted under the caller's key",
                    update: json!({ "CmkSecretConfig": { "KmsKeyArn": KMS_KEY_ARN } }),
                    member: "CmkSecretConfig",
                },
                Change {
                    case: "a rotated signature under the caller's key",
                    update: json!({
                        "SasConfiguration": { "Token": SAS_TOKEN },
                        "CmkSecretConfig": { "KmsKeyArn": KMS_KEY_ARN },
                    }),
                    member: "CmkSecretConfig",
                },
            ],
        },
        Row {
            case: "an object storage system's secret key",
            create: "CreateLocationObjectStorage",
            describe: "DescribeLocationObjectStorage",
            update: "UpdateLocationObjectStorage",
            request: json!({
                "ServerHostname": "identity.example.com",
                "BucketName": "transfer-in",
                "AccessKey": "datasync-user",
                "SecretKey": "s3cr3t",
            }),
            changes: vec![
                Change {
                    case: "an update that declares nothing",
                    update: json!({}),
                    member: "ManagedSecretConfig",
                },
                Change {
                    case: "another port, which is no credential of its own",
                    update: json!({ "ServerPort": 8443 }),
                    member: "ManagedSecretConfig",
                },
                Change {
                    case: "a rotated secret key",
                    update: json!({ "AccessKey": "datasync-user", "SecretKey": "r0t4t3d" }),
                    member: "ManagedSecretConfig",
                },
                Change {
                    case: "the credential re-encrypted under the caller's key",
                    update: json!({ "CmkSecretConfig": { "KmsKeyArn": KMS_KEY_ARN } }),
                    member: "CmkSecretConfig",
                },
            ],
        },
    ];

    let router = service();
    // Every managed-secret ARN this suite has seen: no location may report one another
    // location is already reporting.
    let mut minted: Vec<String> = Vec::new();

    for row in &rows {
        // TWO locations from the identical create request, so what tells their secrets
        // apart can only be the locations themselves.
        let mut arns: Vec<String> = Vec::new();
        for twin in ["the first", "the second"] {
            let case = &format!("{} of {}, created", twin, row.case);
            let created = ok(&router, row.create, row.request.clone(), case).await;
            arns.push(string(&created, "LocationArn", case));
        }
        assert_ne!(
            arns[0], arns[1],
            "case {:?}: two creates mint two locations, got {:?} twice",
            row.case, arns[0]
        );

        for (index, location_arn) in arns.iter().enumerate() {
            let case = &format!("{} (location {index})", row.case);
            let described =
                ok(&router, row.describe, json!({ "LocationArn": location_arn }), case).await;
            let secret = reported_managed_secret(&described, "ManagedSecretConfig", case);
            assert_managed_secret_arn(&secret, case);
            assert!(
                !minted.contains(&secret),
                "case {case:?}: every location holds a secret of its own, got {secret:?} again"
            );
            minted.push(secret.clone());

            // A read reports the location's secret, so a second read reports the same one.
            let read_again =
                ok(&router, row.describe, json!({ "LocationArn": location_arn }), case).await;
            assert_eq!(
                reported_managed_secret(&read_again, "ManagedSecretConfig", case),
                secret,
                "case {case:?}: expected the same secret ARN on every read, got {read_again}"
            );

            for change in &row.changes {
                let case = &format!("{} (location {index}): {}", row.case, change.case);
                let mut update = change.update.clone();
                update["LocationArn"] = json!(location_arn);
                let answered = ok(&router, row.update, update, case).await;
                assert_eq!(
                    answered,
                    json!({}),
                    "case {case:?}: the update's output is modelled empty, got {answered}"
                );

                let described =
                    ok(&router, row.describe, json!({ "LocationArn": location_arn }), case).await;
                let reported = reported_managed_secret(&described, change.member, case);
                assert_eq!(
                    reported, secret,
                    "case {case:?}: expected the location's own secret {secret:?}, \
                     got {reported:?}"
                );
            }
        }
    }
}

/// RULE: an Azure Blob Storage location created without agents is agentless for its whole
/// life — "You cannot add or remove agents from a storage location after you initially
/// create it" (`AgentArns`' own documentation) — so an `UpdateLocationAzureBlob` naming
/// `AgentArns` for one is refused with HTTP 400 `InvalidRequestException`, both code
/// members `InvalidParameter`, and the fixed message AWS words that refusal with. Nothing
/// of the request varies the message, so the whole of it is asserted verbatim.
///
/// The rows span what a request can name beside the agents it may not change: the agents
/// alone, one agent, and agents together with members the update WOULD have accepted —
/// each refused, and none of them stored.
#[tokio::test]
async fn an_agentless_azure_blob_location_refuses_an_agent_list() {
    /// The message this refusal carries, in AWS's wording for the error class.
    const AGENTLESS_REFUSAL: &str =
        "Invalid parameter: Updating AgentArns is not permitted for agentless Azure Blob \
         locations.";

    let router = service();
    let case = "the agents this account has activated";
    let mut agents: Vec<String> = Vec::new();
    for _ in 0..2 {
        let created = ok(
            &router,
            "CreateAgent",
            json!({ "ActivationKey": "AAAAA-11111-BBBBB-22222-CCCCC" }),
            case,
        )
        .await;
        agents.push(string(&created, "AgentArn", case));
    }

    let case = "an agentless cross-cloud location";
    let created = ok(
        &router,
        "CreateLocationAzureBlob",
        json!({
            "ContainerUrl": "https://agentless.blob.core.windows.net/cross-cloud",
            "AuthenticationType": "SAS",
            "SasConfiguration": { "Token": SAS_TOKEN },
            "Subdirectory": "/kept",
        }),
        case,
    )
    .await;
    let location_arn = string(&created, "LocationArn", case);
    let before = ok(
        &router,
        "DescribeLocationAzureBlob",
        json!({ "LocationArn": &location_arn }),
        case,
    )
    .await;

    let rows = [
        ("both agents", json!({ "AgentArns": agents.clone() })),
        ("one agent", json!({ "AgentArns": [agents[0].clone()] })),
        (
            "agents beside members the update would have taken",
            json!({
                "AgentArns": agents.clone(),
                "Subdirectory": "/moved",
                "AccessTier": "COOL",
            }),
        ),
    ];

    for (case, update) in &rows {
        let mut update = update.clone();
        update["LocationArn"] = json!(&location_arn);
        let (status, refusal) = call(&router, "UpdateLocationAzureBlob", update).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the refusal to answer 400, got {status} with {refusal}"
        );
        assert!(
            refusal["__type"]
                .as_str()
                .unwrap_or_default()
                .contains("InvalidRequestException"),
            "case {case:?}: expected an InvalidRequestException, got {refusal}"
        );
        assert_eq!(
            string(&refusal, "message", case),
            AGENTLESS_REFUSAL,
            "case {case:?}: expected the refusal AWS words for this error class, got {refusal}"
        );
        for member in ["errorCode", "datasyncErrorCode"] {
            assert_eq!(
                string(&refusal, member, case),
                "InvalidParameter",
                "case {case:?}: expected {member} to classify the refusal, got {refusal}"
            );
        }

        // A refused update stores nothing: the location reports what it reported before.
        let after = ok(
            &router,
            "DescribeLocationAzureBlob",
            json!({ "LocationArn": &location_arn }),
            case,
        )
        .await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused update changes nothing, got {after}"
        );
    }
}
