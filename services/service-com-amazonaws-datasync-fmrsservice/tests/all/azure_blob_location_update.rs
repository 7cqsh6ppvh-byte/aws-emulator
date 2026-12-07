// SPDX-License-Identifier: CC0-1.0

//! Reconfiguring an Azure Blob Storage transfer location, and reading it back.
//!
//! RULE: an update of a location this service holds STORES what it carried — every member
//! the request declares replaces the value the location held, and a member it leaves out
//! keeps the value the create (or an earlier update) gave it — so the next
//! `DescribeLocation*` reports the configuration the update set, including the
//! `LocationUri` rebuilt from the virtual directory the location is limited to now. The
//! credential such a location holds follows the authentication method it ends up with, so
//! one moved to a method that needs no DataSync-held signature reports no secret at all. A
//! request that resolves to nothing, or that carries a combination the service refuses,
//! changes nothing.
//!
//! RULE: a DataSync-managed secret is a secret in Secrets Manager, so the ARN reported for
//! it has the form that service hands out — `secret:<name>-<six characters>` — whichever
//! kind of location holds it, and it belongs to the location whose credential it holds: one
//! location reports one managed-secret ARN for as long as it holds a DataSync-held
//! credential, so an update that replaces that credential changes what is inside the secret
//! and not which secret it is.
//!
//! Every case goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: FmrsService.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router. Nothing reaches into the state struct, so a response that is not
//! computed from persisted state cannot pass.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request in this suite signs for. It is deliberately NOT the
/// emulator's default, so an ARN that carries it proves the region came from the
/// request's SigV4 credential scope.
const SIGNED_REGION: &str = "us-west-2";

/// The canonical account id every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// A shared access signature token, shaped like the one the modelled `AzureBlobSasToken`
/// member documents. It is sensitive, so no response may carry it.
const SAS_TOKEN: &str =
    "sp=r&st=2026-01-01T00:00:00Z&se=2026-01-02T00:00:00Z&sv=2021-06-08&sr=c&sig=ZXhhbXBsZQ%3D%3D";

/// A second shared access signature token: rotating the credential is one of the updates
/// the rules above generalise over.
const ROTATED_SAS_TOKEN: &str =
    "sp=rw&st=2026-02-01T00:00:00Z&se=2026-02-02T00:00:00Z&sv=2021-06-08&sr=c&sig=cm90YXRlZA%3D%3D";

/// A customer-managed KMS key, as the modelled `KmsKeyArn` member spells one.
const KMS_KEY_ARN: &str =
    "arn:aws:kms:us-west-2:000000000000:key/1234abcd-12ab-34cd-56ef-1234567890ab";

/// A Secrets Manager secret the caller manages, as the modelled `SecretArn` spells one.
const CUSTOMER_SECRET_ARN: &str =
    "arn:aws:secretsmanager:us-west-2:000000000000:secret:azure-blob-token-AbCdEf";

/// The IAM role that grants DataSync access to [`CUSTOMER_SECRET_ARN`].
const SECRET_ACCESS_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/datasync-secret-reader";

/// An activation key in the modelled `ActivationKey` shape
/// (`^[A-Z0-9]{5}(-[A-Z0-9]{5}){4}$`), which every agent this suite activates is created
/// with.
const ACTIVATION_KEY: &str = "AAAAA-11111-BBBBB-22222-CCCCC";

/// The class discriminator both code members of the modelled client error carry when
/// DataSync refuses a request over the parameters it names.
const INVALID_PARAMETER: &str = "InvalidParameter";

/// The container every location in this suite addresses.
const CONTAINER_URL: &str = "https://updates.blob.core.windows.net/transfer-in";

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

/// `count` agents this account has really activated, by ARN.
async fn given_agents(router: &MultiServiceRouter, count: usize, case: &str) -> Vec<String> {
    let mut activated: Vec<String> = Vec::with_capacity(count);
    for _ in 0..count {
        let created = ok(router, "CreateAgent", json!({ "ActivationKey": ACTIVATION_KEY }), case)
            .await;
        activated.push(string(&created, "AgentArn", case));
    }
    activated
}

/// The describe of the Azure Blob Storage location `arn` names.
async fn describe(router: &MultiServiceRouter, arn: &str, case: &str) -> Value {
    ok(
        router,
        "DescribeLocationAzureBlob",
        json!({ "LocationArn": arn }),
        case,
    )
    .await
}

/// What the name of a secret DataSync manages for a caller opens with: the namespace a
/// managing service reserves for its own secrets, which is what keeps one distinguishable
/// from a secret the caller created itself.
const MANAGED_SECRET_NAME_PREFIX: &str = "datasync!";

/// Assert `arn` has the form Secrets Manager hands a secret's ARN out in: the emulator's
/// own `secretsmanager` namespace for the signed Region and account, a `secret:` resource,
/// a name in the managing service's own namespace, and a hyphen and six letters-or-digits
/// at the end.
///
/// The six characters are what Secrets Manager "automatically adds … after the secret
/// name", so they are part of every secret ARN a client parses or hands back.
fn assert_secrets_manager_arn(arn: &str, case: &str) {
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
    assert_eq!(
        suffix.chars().count(),
        6,
        "case {case:?}: expected six characters after the hyphen, got {suffix:?} in {arn:?}"
    );
    assert!(
        suffix.chars().all(|character| character.is_ascii_alphanumeric()),
        "case {case:?}: expected letters and digits after the hyphen, got {suffix:?} in {arn:?}"
    );
}

/// Which of the three mutually exclusive secret members the describe must report after a
/// row's update, and how its value relates to the one before.
#[derive(Clone, Copy, Debug)]
enum ExpectedSecret {
    /// The DataSync-managed secret of this location: the same member carrying the same ARN
    /// as every earlier read, whether this update put a fresh credential in that secret or
    /// named no credential at all.
    Managed,
    /// That same DataSync-managed secret, now encrypted with the caller's KMS key: the
    /// credential did not move, so the handle did not either.
    CustomerKey,
    /// The secret the caller manages, by the ARN the request named.
    Customer,
    /// No secret at all: there is no DataSync-held credential left to report.
    Absent,
}

impl ExpectedSecret {
    /// Assert `described` reports this secret, with the other two members absent, and
    /// answer the DataSync-managed secret ARN now in force (so the next row can check the
    /// location is still reporting its own secret).
    fn assert_reported(
        self,
        described: &Value,
        previous: Option<&String>,
        case: &str,
    ) -> Option<String> {
        let managed = &described["ManagedSecretConfig"];
        let cmk = &described["CmkSecretConfig"];
        let custom = &described["CustomSecretConfig"];
        match self {
            Self::Managed => {
                let secret = string(managed, "SecretArn", case);
                assert_secrets_manager_arn(&secret, case);
                assert!(
                    cmk.is_null() && custom.is_null(),
                    "case {case:?}: expected only ManagedSecretConfig, got {described}"
                );
                assert_managed_secret_unchanged(&secret, previous, case);
                Some(secret)
            }
            Self::CustomerKey => {
                let secret = string(cmk, "SecretArn", case);
                assert_secrets_manager_arn(&secret, case);
                assert_eq!(
                    string(cmk, "KmsKeyArn", case),
                    KMS_KEY_ARN,
                    "case {case:?}: expected the KMS key the request named, got {described}"
                );
                assert!(
                    managed.is_null() && custom.is_null(),
                    "case {case:?}: expected only CmkSecretConfig, got {described}"
                );
                assert_managed_secret_unchanged(&secret, previous, case);
                Some(secret)
            }
            Self::Customer => {
                assert_eq!(
                    string(custom, "SecretArn", case),
                    CUSTOMER_SECRET_ARN,
                    "case {case:?}: expected the secret the request named, got {described}"
                );
                assert_eq!(
                    string(custom, "SecretAccessRoleArn", case),
                    SECRET_ACCESS_ROLE_ARN,
                    "case {case:?}: expected the role the request named, got {described}"
                );
                assert!(
                    managed.is_null() && cmk.is_null(),
                    "case {case:?}: expected only CustomSecretConfig, got {described}"
                );
                None
            }
            Self::Absent => {
                assert!(
                    managed.is_null() && cmk.is_null() && custom.is_null(),
                    "case {case:?}: expected no secret configuration at all, got {described}"
                );
                None
            }
        }
    }
}

/// Assert `secret` is the DataSync-managed secret the location was already reporting, if
/// any read of it has reported one yet.
///
/// RULE: a DataSync-managed secret belongs to the location whose credential it holds, so
/// the handle a location reports is its own for as long as it holds a DataSync-held
/// credential — an update that replaces that credential, or that re-encrypts it under a
/// customer-managed key, changes what is INSIDE the secret and not which secret it is.
fn assert_managed_secret_unchanged(secret: &str, previous: Option<&String>, case: &str) {
    if let Some(previous) = previous {
        assert_eq!(
            secret, previous,
            "case {case:?}: expected the location's own managed secret {previous:?}, \
             got {secret:?}"
        );
    }
}

/// One `UpdateLocationAzureBlob` request and the whole configuration the location must
/// report afterwards.
struct Row {
    case: &'static str,
    /// The members this update declares, beside the `LocationArn`.
    update: Value,
    expected_uri: &'static str,
    expected_authentication_type: &'static str,
    expected_blob_type: &'static str,
    expected_access_tier: &'static str,
    expected_secret: ExpectedSecret,
}

/// RULE: every member an `UpdateLocationAzureBlob` declares replaces what the location
/// held and every member it leaves out keeps its value, so the next describe reports the
/// configuration this update left behind — and the credential the location holds follows
/// the authentication method it ends up with.
///
/// The rows are applied in order to ONE location, so each of them also proves the previous
/// update was persisted rather than answered. They span what the rule generalises over: an
/// update declaring nothing at all, each member of the request on its own and in
/// combination, the `Subdirectory` spellings that denote one virtual directory and the
/// empty one that denotes the container root, every modelled `AzureAccessTier`
/// (`HOT | COOL | ARCHIVE`), both authentication methods a location can be moved between,
/// and each of the three ways the model gives a location to hold its credential.
#[tokio::test]
async fn azure_blob_location_updates_are_reported_from_state() {
    let rows = [
        Row {
            case: "an update that declares nothing changes nothing",
            update: json!({}),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/backups/nightly/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "HOT",
            expected_secret: ExpectedSecret::Managed,
        },
        Row {
            case: "another virtual directory and a colder tier",
            update: json!({ "Subdirectory": "/backups/weekly", "AccessTier": "COOL" }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/backups/weekly/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "COOL",
            expected_secret: ExpectedSecret::Managed,
        },
        Row {
            case: "the same virtual directory spelled with trailing slashes",
            update: json!({ "Subdirectory": "backups/weekly/" }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/backups/weekly/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "COOL",
            expected_secret: ExpectedSecret::Managed,
        },
        Row {
            case: "the archive tier, leaving the virtual directory where it is",
            update: json!({ "AccessTier": "ARCHIVE" }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/backups/weekly/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "ARCHIVE",
            expected_secret: ExpectedSecret::Managed,
        },
        Row {
            case: "the blob type and the hot tier together",
            update: json!({ "BlobType": "BLOCK", "AccessTier": "HOT" }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/backups/weekly/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "HOT",
            expected_secret: ExpectedSecret::Managed,
        },
        Row {
            case: "a rotated token, which replaces the credential inside the location's \
                   own secret",
            update: json!({ "SasConfiguration": { "Token": ROTATED_SAS_TOKEN } }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/backups/weekly/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "HOT",
            expected_secret: ExpectedSecret::Managed,
        },
        Row {
            case: "the token moved under a customer-managed key",
            update: json!({
                "SasConfiguration": { "Token": ROTATED_SAS_TOKEN },
                "CmkSecretConfig": { "KmsKeyArn": KMS_KEY_ARN },
            }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/backups/weekly/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "HOT",
            expected_secret: ExpectedSecret::CustomerKey,
        },
        Row {
            case: "a secret the caller manages, replacing the one DataSync managed",
            update: json!({
                "CustomSecretConfig": {
                    "SecretArn": CUSTOMER_SECRET_ARN,
                    "SecretAccessRoleArn": SECRET_ACCESS_ROLE_ARN,
                },
            }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/backups/weekly/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "HOT",
            expected_secret: ExpectedSecret::Customer,
        },
        Row {
            case: "back to the container root",
            update: json!({ "Subdirectory": "" }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "HOT",
            expected_secret: ExpectedSecret::Customer,
        },
        Row {
            case: "authentication switched off, which leaves no credential to report",
            update: json!({ "AuthenticationType": "NONE" }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/",
            expected_authentication_type: "NONE",
            expected_blob_type: "BLOCK",
            expected_access_tier: "HOT",
            expected_secret: ExpectedSecret::Absent,
        },
        Row {
            case: "authentication switched back on with a token of its own",
            update: json!({
                "AuthenticationType": "SAS",
                "SasConfiguration": { "Token": SAS_TOKEN },
                "Subdirectory": "/restored",
                "AccessTier": "COOL",
            }),
            expected_uri: "azure-blob://updates.blob.core.windows.net/transfer-in/restored/",
            expected_authentication_type: "SAS",
            expected_blob_type: "BLOCK",
            expected_access_tier: "COOL",
            // A location that holds a DataSync-held credential again is handed the secret
            // that belongs to IT, not a stranger's: the handle is the location's own.
            expected_secret: ExpectedSecret::Managed,
        },
    ];

    let router = service();
    let agents = given_agents(&router, 2, "activating the suite's agents").await;
    let created = ok(
        &router,
        "CreateLocationAzureBlob",
        json!({
            "ContainerUrl": CONTAINER_URL,
            "AuthenticationType": "SAS",
            "SasConfiguration": { "Token": SAS_TOKEN },
            "Subdirectory": "/backups/nightly",
            "AgentArns": [agents[0].clone()],
        }),
        "the location every row updates",
    )
    .await;
    let arn = string(&created, "LocationArn", "the location every row updates");

    let before = describe(&router, &arn, "the created location").await;
    let creation_time = before["CreationTime"].clone();
    assert!(
        creation_time.is_number(),
        "expected the created location to report a CreationTime, got {before}"
    );
    let mut managed_secret =
        ExpectedSecret::Managed.assert_reported(&before, None, "the created location");

    for row in &rows {
        let case = row.case;
        let mut update = row.update.clone();
        update["LocationArn"] = json!(arn);
        let answered = ok(&router, "UpdateLocationAzureBlob", update, case).await;
        assert_eq!(
            answered,
            json!({}),
            "case {case:?}: the update's output is modelled empty, got {answered}"
        );

        let described = describe(&router, &arn, case).await;
        assert_eq!(
            string(&described, "LocationArn", case),
            arn,
            "case {case:?}: the describe must report the ARN it was asked about, got {described}"
        );
        assert_eq!(
            string(&described, "LocationUri", case),
            row.expected_uri,
            "case {case:?}: expected the container and virtual directory now in force, \
             got {described}"
        );
        assert_eq!(
            string(&described, "AuthenticationType", case),
            row.expected_authentication_type,
            "case {case:?}: expected authentication method {:?}, got {described}",
            row.expected_authentication_type
        );
        assert_eq!(
            string(&described, "BlobType", case),
            row.expected_blob_type,
            "case {case:?}: expected blob type {:?}, got {described}",
            row.expected_blob_type
        );
        assert_eq!(
            string(&described, "AccessTier", case),
            row.expected_access_tier,
            "case {case:?}: expected access tier {:?}, got {described}",
            row.expected_access_tier
        );
        // An update reconfigures the location it names; it does not re-create it, so the
        // instant the location was created with is the one it keeps reporting.
        assert_eq!(
            described["CreationTime"], creation_time,
            "case {case:?}: expected the creation instant to stand, got {described}"
        );
        // A member no row declares keeps what the create gave it.
        assert_eq!(
            described["AgentArns"],
            json!([agents[0].clone()]),
            "case {case:?}: expected the agents the create named, got {described}"
        );
        // Neither token is ever reported: DataSync keeps a shared access signature in a
        // secret and the location reports only where that secret is.
        let body = described.to_string();
        for token in [SAS_TOKEN, ROTATED_SAS_TOKEN] {
            assert!(
                !body.contains(token),
                "case {case:?}: the SAS token must not be reported at all, got {described}"
            );
        }

        let reported =
            row.expected_secret
                .assert_reported(&described, managed_secret.as_ref(), case);
        if reported.is_some() {
            managed_secret = reported;
        }
    }

    // The agents an update names replace the ones the location reached its container
    // through, resolved against the agents this account has really activated.
    let case = "another set of agents";
    ok(
        &router,
        "UpdateLocationAzureBlob",
        json!({ "LocationArn": arn, "AgentArns": [agents[1].clone(), agents[0].clone()] }),
        case,
    )
    .await;
    let described = describe(&router, &arn, case).await;
    assert_eq!(
        described["AgentArns"],
        json!([agents[1].clone(), agents[0].clone()]),
        "case {case:?}: expected the agents the update named, got {described}"
    );
}

/// One refused `UpdateLocationAzureBlob` and the message DataSync refuses it with.
struct Refusal {
    case: &'static str,
    /// The members this update declares. `LocationArn` is filled in with the suite's own
    /// location unless the row declares one of its own.
    update: Value,
    message: String,
    /// The discriminator both code members carry, when this refusal class has one.
    error_code: Option<&'static str>,
}

/// RULE: a refused update changes nothing — the location keeps the configuration it had,
/// whether the request named a resource this service does not hold or a combination of
/// members it refuses.
///
/// The rows span the refusal classes the operation has: an ARN this service never minted,
/// an ARN naming a location of another kind, an `AgentArn` this account holds no agent
/// under, agents named for a location that has none, and each contradictory pair of
/// credential members.
#[tokio::test]
async fn refused_azure_blob_location_updates_change_nothing() {
    let router = service();
    let case = "the location every row leaves alone";
    let agents = given_agents(&router, 1, case).await;
    let created = ok(
        &router,
        "CreateLocationAzureBlob",
        json!({
            "ContainerUrl": CONTAINER_URL,
            "AuthenticationType": "SAS",
            "SasConfiguration": { "Token": SAS_TOKEN },
            "Subdirectory": "/unchanged",
            "AgentArns": agents,
        }),
        case,
    )
    .await;
    let arn = string(&created, "LocationArn", case);
    let untouched = describe(&router, &arn, case).await;

    // An agentless location of this kind, for the row that names agents for one.
    let agentless = ok(
        &router,
        "CreateLocationAzureBlob",
        json!({
            "ContainerUrl": "https://agentless.blob.core.windows.net/cross-cloud",
            "AuthenticationType": "NONE",
        }),
        "an agentless location",
    )
    .await;
    let agentless_arn = string(&agentless, "LocationArn", "an agentless location");

    // A location of ANOTHER kind, for the row that addresses it by the wrong operation.
    let s3 = ok(
        &router,
        "CreateLocationS3",
        json!({
            "S3BucketArn": "arn:aws:s3:::azure-update-wrong-kind",
            "S3Config": {
                "BucketAccessRoleArn":
                    format!("arn:aws:iam::{ACCOUNT}:role/datasync-bucket-access"),
            },
        }),
        "a location of another kind",
    )
    .await;
    let s3_arn = string(&s3, "LocationArn", "a location of another kind");

    // Well formed for the modelled `LocationArn` pattern
    // (`…:location/loc-[0-9a-z]{17}`) and minted by nothing.
    let unknown_arn = format!("arn:aws:datasync:{SIGNED_REGION}:{ACCOUNT}:location/loc-0a1b2c3d4e5f60718");
    let unknown_agent = format!("arn:aws:datasync:{SIGNED_REGION}:{ACCOUNT}:agent/agent-0a1b2c3d4e5f60718");
    let credential_rule = "You can use either CmkSecretConfig (with SasConfiguration) or \
         CustomSecretConfig (without SasConfiguration) to provide credentials for an \
         UpdateLocationAzureBlob request.";

    let rows = [
        Refusal {
            case: "an ARN this service never minted",
            update: json!({ "LocationArn": unknown_arn, "AccessTier": "COOL" }),
            message: format!("Location {unknown_arn} is not found."),
            error_code: Some("LocationNotFound"),
        },
        Refusal {
            case: "an ARN naming a location of another kind",
            update: json!({ "LocationArn": s3_arn, "AccessTier": "COOL" }),
            message: format!("Location {s3_arn} is not an Azure Blob Storage location."),
            error_code: None,
        },
        Refusal {
            case: "an agent this account has not activated",
            update: json!({ "AgentArns": [unknown_agent.clone()] }),
            message: "agent-0a1b2c3d4e5f60718 does not exist or has been deleted.".to_string(),
            error_code: Some("AgentNotFound"),
        },
        Refusal {
            case: "agents named for an agentless location",
            update: json!({ "LocationArn": agentless_arn, "AgentArns": agents.clone() }),
            message: "Invalid parameter: Updating AgentArns is not permitted for agentless \
                      Azure Blob locations."
                .to_string(),
            error_code: Some(INVALID_PARAMETER),
        },
        Refusal {
            case: "both secret configurations at once",
            update: json!({
                "CmkSecretConfig": { "KmsKeyArn": KMS_KEY_ARN },
                "CustomSecretConfig": { "SecretArn": CUSTOMER_SECRET_ARN },
            }),
            message: format!("{credential_rule} Do not provide both parameters for the same request."),
            error_code: Some(INVALID_PARAMETER),
        },
        Refusal {
            case: "a caller-managed secret together with an inline token",
            update: json!({
                "CustomSecretConfig": { "SecretArn": CUSTOMER_SECRET_ARN },
                "SasConfiguration": { "Token": SAS_TOKEN },
            }),
            message: format!(
                "{credential_rule} Do not provide CustomSecretConfig with SasConfiguration."
            ),
            error_code: Some(INVALID_PARAMETER),
        },
        Refusal {
            case: "a federated identity together with an inline token",
            update: json!({
                "FederatedIdentity": {
                    "AwsIamRole": format!("arn:aws:iam::{ACCOUNT}:role/datasync-oidc"),
                },
                "SasConfiguration": { "Token": SAS_TOKEN },
            }),
            message: "Provide either FederatedIdentity or SasConfiguration, but not both."
                .to_string(),
            error_code: Some(INVALID_PARAMETER),
        },
    ];

    for row in &rows {
        let case = row.case;
        let mut update = row.update.clone();
        if update["LocationArn"].is_null() {
            update["LocationArn"] = json!(arn);
        }
        let (status, body) = call(&router, "UpdateLocationAzureBlob", update).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the update to answer 400, got {status} with {body}"
        );
        let wire_type = body["__type"].as_str().unwrap_or_default();
        assert!(
            wire_type.contains("InvalidRequestException"),
            "case {case:?}: expected an InvalidRequestException, got {body}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(row.message.as_str()),
            "case {case:?}: expected DataSync's own refusal wording, got {body}"
        );
        for member in ["errorCode", "datasyncErrorCode"] {
            assert_eq!(
                body[member].as_str(),
                row.error_code,
                "case {case:?}: expected {member} to classify the refusal, got {body}"
            );
        }

        let described = describe(&router, &arn, case).await;
        assert_eq!(
            described, untouched,
            "case {case:?}: a refused update leaves the location as it was, got {described}"
        );
    }
}

/// One kind of location that holds a DataSync-managed secret, and the create that mints
/// one for it.
struct ManagedSecretRow {
    case: &'static str,
    create: &'static str,
    describe: &'static str,
    /// The request, beside the `AgentArns` every agent-backed kind needs.
    request: Value,
    /// Whether this kind of location is reached through an agent.
    agent_backed: bool,
}

/// RULE: the ARN of a DataSync-managed secret addresses a secret in Secrets Manager, so it
/// carries the form that service hands out — a `secret:` resource whose name ends in a
/// hyphen and six characters — whichever kind of location holds the credential, and the
/// ARN a location reports is stable across reads and its own.
///
/// The rows span every kind of location whose create mints a managed secret, each with the
/// credential member DataSync keeps in one: an Azure Blob Storage shared access signature,
/// an object storage system's secret key, an SMB file server's password and an HDFS
/// cluster's Kerberos key table.
#[tokio::test]
async fn managed_secret_arns_are_shaped_like_secrets_manager_secrets() {
    let rows = [
        ManagedSecretRow {
            case: "an Azure Blob Storage shared access signature",
            create: "CreateLocationAzureBlob",
            describe: "DescribeLocationAzureBlob",
            request: json!({
                "ContainerUrl": "https://secretshape.blob.core.windows.net/transfer-in",
                "AuthenticationType": "SAS",
                "SasConfiguration": { "Token": SAS_TOKEN },
            }),
            agent_backed: false,
        },
        ManagedSecretRow {
            case: "an object storage system's secret key",
            create: "CreateLocationObjectStorage",
            describe: "DescribeLocationObjectStorage",
            request: json!({
                "ServerHostname": "storage.example.com",
                "BucketName": "secret-shape",
                "AccessKey": "datasync-user",
                "SecretKey": "s3cr3t",
            }),
            agent_backed: true,
        },
        ManagedSecretRow {
            case: "an SMB file server's password",
            create: "CreateLocationSmb",
            describe: "DescribeLocationSmb",
            request: json!({
                "Subdirectory": "/share",
                "ServerHostname": "fileserver.example.com",
                "User": "transfer",
                "Password": "sh4re",
            }),
            agent_backed: true,
        },
        ManagedSecretRow {
            case: "an HDFS cluster's Kerberos key table",
            create: "CreateLocationHdfs",
            describe: "DescribeLocationHdfs",
            request: json!({
                "NameNodes": [{ "Hostname": "namenode.example.com", "Port": 8020 }],
                "AuthenticationType": "KERBEROS",
                "KerberosPrincipal": "hdfs/transfer@EXAMPLE.ORG",
                "KerberosKeytab": "a2V5dGFiCg==",
                "KerberosKrb5Conf": "W2xpYmRlZmF1bHRzXQo=",
            }),
            agent_backed: true,
        },
    ];

    let router = service();
    let agents = given_agents(&router, 1, "activating the suite's agent").await;
    let mut minted: Vec<String> = Vec::new();

    for row in &rows {
        let case = row.case;
        let mut request = row.request.clone();
        if row.agent_backed {
            request["AgentArns"] = json!(agents);
        }
        let created = ok(&router, row.create, request, case).await;
        let arn = string(&created, "LocationArn", case);

        let described = ok(&router, row.describe, json!({ "LocationArn": &arn }), case).await;
        let secret = string(&described["ManagedSecretConfig"], "SecretArn", case);
        assert_secrets_manager_arn(&secret, case);
        assert!(
            !minted.contains(&secret),
            "case {case:?}: every location gets a secret of its own, got {secret:?} again"
        );
        minted.push(secret.clone());

        // The ARN is stored, not computed per call: a second read reports the same one.
        let read_again = ok(&router, row.describe, json!({ "LocationArn": &arn }), case).await;
        assert_eq!(
            string(&read_again["ManagedSecretConfig"], "SecretArn", case),
            secret,
            "case {case:?}: expected the same secret ARN on every read, got {read_again}"
        );
    }
}
