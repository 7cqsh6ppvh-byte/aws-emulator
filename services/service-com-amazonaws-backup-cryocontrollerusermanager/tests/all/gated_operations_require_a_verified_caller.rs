// SPDX-License-Identifier: CC0-1.0

//! WHO may reach the operations this crate serves behind a pre-boundary gate.
//!
//! The rule under test: **this service declares a SigV4 auth scheme and no anonymous
//! operation, so with request authentication on EVERY modelled operation is refused before
//! any handler runs unless the caller's signature verifies — including the ones
//! `crate::service` fronts with a `PreHandlerGate`.** A gate is handed to the framework
//! through `override_operation`, so it stands where the generated operation would; a gate
//! that reported schemes of its own, or that was read as serving an unsigned surface, would
//! hand `StartBackupJob`, `StartScanJob`, `StartReportJob` and the two tiering writes to
//! anybody who can reach the port. The framework's own reading is that an author-written
//! operation reporting no scheme list DEFERS to the modelled operation the request's routing
//! key names (`smithy_server_runtime::ErasedOperation::auth_schemes`), and the gate is keyed
//! by exactly that name (`Operation::NAME`) — this suite pins the consequence from the
//! outside, through the front door, as a client meets it.
//!
//! The rows differ along what the rule generalises over: WHICH operation is addressed (all
//! five gated ones, plus a non-gated write and a non-gated read as the control that the
//! answer is the surface's and not the gate's), and WHERE the caller's unverifiable
//! credential travels (an `Authorization` header, and the query fields a presigned URL
//! carries it in). Each refusal is then shown to have left the store untouched, read back
//! through this service's own API on a second router over the same engine, which is what says
//! no handler ran.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The host a client reaches this service's regional endpoint at.
const ENDPOINT_HOST: &str = "backup.us-west-2.amazonaws.com";

/// The region every row addresses.
const REGION: &str = "us-west-2";

/// The one account id a generated emulator presents (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The vault the rows name, created through the reading router so the refusals are about the
/// caller and not about a missing resource.
const VAULT: &str = "verified-caller-vault";

/// The tiering configuration the update row addresses, stored before the refusals.
const CONFIGURATION: &str = "verified_caller_configuration";

/// The status the emulator's front door answers a caller it cannot verify.
const UNVERIFIED_STATUS: u16 = 403;

/// The credential SCOPE naming this service, which is what routes these requests to it.
fn scope() -> String {
    format!("AKIDTESTONLY/20260101/{REGION}/backup/aws4_request")
}

/// A credential scope naming this service with a signature that is not one: the presentation
/// a caller makes when it holds no key this emulator minted.
fn unverifiable_authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={}, SignedHeaders=host;x-amz-date, Signature=deadbeef",
        scope()
    )
}

/// The same scope and signature where a PRESIGNED URL carries them: the query fields, with
/// `/` percent-encoded as a URL carries it.
fn unverifiable_query() -> String {
    format!(
        "?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential={scope}&X-Amz-Date=20260101T000000Z\
         &X-Amz-Expires=300&X-Amz-SignedHeaders=host&X-Amz-Signature=deadbeef",
        scope = scope().replace('/', "%2F"),
    )
}

/// One emulator with this service mounted and request authentication ON — the `--auth on`
/// front door — and a second, reading router on the SAME engine, so what the refused calls
/// left behind is read through this service's own API rather than out of its store.
fn routers() -> (MultiServiceRouter, MultiServiceRouter) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut authenticating = MultiServiceRouter::new();
    authenticating.set_request_authentication(true);
    authenticating.register_service(
        service_com_amazonaws_backup_cryocontrollerusermanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    let mut reading = MultiServiceRouter::new();
    reading.set_request_authentication(false);
    reading.register_service(
        service_com_amazonaws_backup_cryocontrollerusermanager::EmulatedService::new(engine),
    );
    (authenticating, reading)
}

/// How one row's caller presents its unverifiable credential.
struct Presented {
    /// What this row varies, named in every assertion it makes.
    what: &'static str,
    /// The `Authorization` header it carries, if any.
    authorization: Option<String>,
    /// The query string appended to the route, empty for a header-signed row.
    query: String,
}

/// One row of the operation table: the route the model binds, and whether `crate::service`
/// fronts it with a gate.
struct Addressed {
    operation: &'static str,
    gated: bool,
    method: &'static str,
    path: String,
    body: Option<Value>,
}

/// Call one route through `router`, with the credential `presented` where that presentation
/// puts it.
async fn call_as(
    router: &MultiServiceRouter,
    addressed: &Addressed,
    presented: &Presented,
) -> (u16, Value) {
    let mut builder = ::http::Request::builder()
        .method(addressed.method)
        .uri(format!("{}{}", addressed.path, presented.query))
        .header("host", ENDPOINT_HOST);
    if let Some(authorization) = &presented.authorization {
        builder = builder.header("authorization", authorization);
    }
    if addressed.body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let payload = addressed.body.as_ref().map_or_else(
        ::bytes::Bytes::new,
        |body| ::bytes::Bytes::from(body.to_string()),
    );
    let request = builder.body(payload).expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// A selection a tiering body carries, at the floor of the member's modelled span.
fn selection() -> Value {
    json!({
        "Resources": ["*"],
        "ResourceType": "S3",
        "TieringDownSettingsInDays": 60,
    })
}

/// The routes the rows address: every gated operation, plus one non-gated write and one
/// non-gated read as the control.
fn addressed() -> Vec<Addressed> {
    let role = format!("arn:aws:iam::{ACCOUNT}:role/service-role/AWSBackupDefaultServiceRole");
    let resource = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/demo");
    let point = format!("arn:aws:backup:{REGION}:{ACCOUNT}:recovery-point:abcd");
    vec![
        Addressed {
            operation: "StartBackupJob",
            gated: true,
            method: "PUT",
            path: "/backup-jobs".to_string(),
            body: Some(json!({
                "BackupVaultName": VAULT,
                "ResourceArn": resource,
                "IamRoleArn": role,
            })),
        },
        Addressed {
            operation: "StartScanJob",
            gated: true,
            method: "PUT",
            path: "/scan/job".to_string(),
            body: Some(json!({
                "BackupVaultName": VAULT,
                "RecoveryPointArn": point,
                "IamRoleArn": role,
                "ScannerRoleArn": role,
                "MalwareScanner": "GUARD_DUTY",
                "ScanMode": "FULL_SCAN",
            })),
        },
        Addressed {
            operation: "StartReportJob",
            gated: true,
            method: "POST",
            path: "/audit/report-jobs/ReportPlan".to_string(),
            body: Some(json!({})),
        },
        Addressed {
            operation: "CreateTieringConfiguration",
            gated: true,
            method: "PUT",
            path: "/tiering-configurations".to_string(),
            body: Some(json!({
                "TieringConfiguration": {
                    "TieringConfigurationName": "unverified_configuration",
                    "BackupVaultName": VAULT,
                    "ResourceSelection": [selection()],
                },
            })),
        },
        Addressed {
            operation: "UpdateTieringConfiguration",
            gated: true,
            method: "PUT",
            path: format!("/tiering-configurations/{CONFIGURATION}"),
            body: Some(json!({
                "TieringConfiguration": {
                    "BackupVaultName": "*",
                    "ResourceSelection": [selection()],
                },
            })),
        },
        // The control: a write and a read the generated routing table serves directly.
        Addressed {
            operation: "CreateBackupVault",
            gated: false,
            method: "PUT",
            path: "/backup-vaults/unverified-vault".to_string(),
            body: Some(json!({})),
        },
        Addressed {
            operation: "DescribeBackupVault",
            gated: false,
            method: "GET",
            path: format!("/backup-vaults/{VAULT}"),
            body: None,
        },
    ]
}

/// Every operation this service serves — gated or table-routed — is refused to a caller the
/// emulator cannot verify, and nothing it asked for is performed.
#[tokio::test]
async fn a_gated_operation_is_refused_to_a_caller_the_emulator_cannot_verify() {
    let (authenticating, reading) = routers();
    // The resources the rows name, stored through the reading router, so a refusal below is
    // about the caller rather than about a resource that is not there.
    let created = served(
        &reading,
        "PUT",
        &format!("/backup-vaults/{VAULT}"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        created.0, 200,
        "setup: CreateBackupVault must succeed, got {created:?}"
    );
    let stored = served(
        &reading,
        "PUT",
        "/tiering-configurations",
        Some(json!({
            "TieringConfiguration": {
                "TieringConfigurationName": CONFIGURATION,
                "BackupVaultName": VAULT,
                "ResourceSelection": [selection()],
            },
        })),
    )
    .await;
    assert_eq!(
        stored.0, 200,
        "setup: CreateTieringConfiguration must succeed, got {stored:?}"
    );
    let configuration_before = served(
        &reading,
        "GET",
        &format!("/tiering-configurations/{CONFIGURATION}"),
        None,
    )
    .await;

    let presentations = [
        Presented {
            what: "an Authorization header this emulator cannot verify",
            authorization: Some(unverifiable_authorization()),
            query: String::new(),
        },
        Presented {
            what: "the query fields of a presigned URL this emulator cannot verify",
            authorization: None,
            query: unverifiable_query(),
        },
    ];

    for presented in &presentations {
        for row in addressed() {
            let case = format!(
                "{} (gated={}) with {}",
                row.operation, row.gated, presented.what
            );
            let (status, body) = call_as(&authenticating, &row, presented).await;
            assert_eq!(
                status, UNVERIFIED_STATUS,
                "case {case:?}: expected HTTP {UNVERIFIED_STATUS} for an unverifiable caller, \
                 got {status} {body:?}"
            );
        }
    }

    // Nothing any refused call asked for was performed: no job, no configuration, no vault,
    // and the configuration the update named is byte-for-byte what the setup stored.
    let jobs = served(
        &reading,
        "GET",
        &format!("/backup-jobs?backupVaultName={VAULT}"),
        None,
    )
    .await;
    assert_eq!(
        jobs.1["BackupJobs"].as_array().map(Vec::len),
        Some(0),
        "case \"after the refusals\": no backup job may have been started, got {:?}",
        jobs.1
    );
    let unverified_configuration = served(
        &reading,
        "GET",
        "/tiering-configurations/unverified_configuration",
        None,
    )
    .await;
    assert_eq!(
        unverified_configuration.0, 400,
        "case \"after the refusals\": the refused create must have stored nothing, got {:?}",
        unverified_configuration
    );
    let unverified_vault = served(&reading, "GET", "/backup-vaults/unverified-vault", None).await;
    assert_eq!(
        unverified_vault.0, 403,
        "case \"after the refusals\": the refused vault create must have stored nothing, got \
         {unverified_vault:?}"
    );
    let configuration_after = served(
        &reading,
        "GET",
        &format!("/tiering-configurations/{CONFIGURATION}"),
        None,
    )
    .await;
    assert_eq!(
        configuration_after, configuration_before,
        "case \"after the refusals\": the refused update must have rewritten nothing, got \
         {configuration_after:?} after {configuration_before:?}"
    );
}

/// One request through the reading router, which serves a caller it does not verify.
async fn served(
    router: &MultiServiceRouter,
    method: &'static str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let addressed = Addressed {
        operation: "setup",
        gated: false,
        method,
        path: path.to_string(),
        body,
    };
    let presented = Presented {
        what: "a request the reading router serves",
        authorization: Some(unverifiable_authorization()),
        query: String::new(),
    };
    call_as(router, &addressed, &presented).await
}
