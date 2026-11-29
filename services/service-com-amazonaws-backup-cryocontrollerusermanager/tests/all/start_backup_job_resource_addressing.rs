// SPDX-License-Identifier: CC0-1.0

//! `StartBackupJob` decides AUTHORIZATION over the resource it is asked to back up, before
//! any of the request's own parameter rules.
//!
//! The rule under test: authorization is decided over the resource the request ADDRESSES,
//! and a policy grants an action on a resource by its ARN — so a `ResourceArn` that is not
//! an ARN at all names no resource any grant could cover, and the call is refused in this
//! service's access-denied class (HTTP 403 `AccessDeniedException` with that class's fixed
//! sentence, which names nothing of the request) rather than reported back as a bad
//! parameter value. Nothing is performed: no job is stored, so the vault's listing stays
//! empty.
//!
//! The rows walk each structural part of `arn:<partition>:<service>:<region>:<account>:<resource>`
//! that a value can fail to carry, including the value with no ARN shape at all. The
//! positive control starts the same request with a well-formed ARN and reads the job back,
//! and the sibling member `IamRoleArn` — the role the backup would be performed UNDER, which
//! is a parameter of the request and not the resource it addresses — keeps its own
//! parameter-value refusal.
//!
//! Every case drives real HTTP through the router; the harness is the shared one in
//! `vault_and_backup_job.rs`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::vault_and_backup_job::{
    call, create_vault, error_code, router, start_job, string_at, ACCOUNT, REGION,
};

/// The vault every case in this suite backs up into.
const VAULT: &str = "addressing-vault";

/// The fixed sentence AWS Backup answers an authorization refusal with: built from nothing
/// in the request, which is why it can be asserted verbatim.
const DENIED_MESSAGE: &str = "Insufficient privileges to perform this action.";

/// An IAM role ARN a backup job may be started with.
fn role_arn() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/service-role/AWSBackupDefaultServiceRole")
}

/// Values that are not an ARN, walking each structural part one can be missing.
fn not_arns() -> Vec<(&'static str, &'static str)> {
    vec![
        ("no ARN shape at all", "not-a-real-arn-at-all"),
        ("an empty value", ""),
        ("a bare resource name", "demo-table"),
        ("the scheme only", "arn:"),
        ("too few fields", "arn:aws:dynamodb:us-west-2:000000000000"),
        (
            "an empty partition",
            "arn::dynamodb:us-west-2:000000000000:table/demo",
        ),
        (
            "an empty service",
            "arn:aws::us-west-2:000000000000:table/demo",
        ),
        (
            "an empty resource",
            "arn:aws:dynamodb:us-west-2:000000000000:",
        ),
        ("a URL, not an ARN", "https://example.invalid/table/demo"),
    ]
}

/// One `StartBackupJob` naming `resource`.
async fn start_on(router: &MultiServiceRouter, resource: &str) -> (u16, Value) {
    let body = json!({
        "BackupVaultName": VAULT,
        "ResourceArn": resource,
        "IamRoleArn": role_arn(),
    });
    start_job(router, &body.to_string()).await
}

/// The `BackupJobId`s the vault's listing reports.
async fn listed_jobs(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = call(
        router,
        "GET",
        &format!("/backup-jobs?backupVaultName={VAULT}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "ListBackupJobs must answer, got {body:?}");
    body["BackupJobs"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|job| string_at(job, "BackupJobId"))
        .collect()
}

/// A `ResourceArn` that names no addressable resource is refused in the access-denied class,
/// and starts nothing.
#[tokio::test]
async fn a_resource_arn_that_is_not_an_arn_is_refused_for_lack_of_privileges() {
    let mut answers: Vec<(&str, u16, Value)> = Vec::new();
    for (case, resource) in not_arns() {
        let router = router();
        let created = create_vault(&router, VAULT, "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );

        let (status, refused) = start_on(&router, resource).await;
        assert_eq!(
            (
                status,
                error_code(&refused).as_str(),
                string_at(&refused, "Message").as_str()
            ),
            (403, "AccessDeniedException", DENIED_MESSAGE),
            "case {case:?} ({resource:?}): expected 403 AccessDeniedException with the class's \
             fixed sentence, got {status} {refused:?}"
        );
        assert!(
            !refused.to_string().contains("ResourceArn"),
            "case {case:?}: the refusal must name nothing of the request, got {refused:?}"
        );

        let listed = listed_jobs(&router).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: a refused start must leave the vault's listing empty, got {listed:?}"
        );
        answers.push((case, status, refused));
    }

    // One answer for the whole class: no row's refusal may differ from another's.
    let (first_case, _, first_body) = &answers[0];
    for (case, _, body) in &answers[1..] {
        assert_eq!(
            body, first_body,
            "case {case:?}: every refusal of an unaddressable resource must answer what \
             {first_case:?} answered, got {body:?}"
        );
    }
}

/// The positive control: the same request with a well-formed ARN is served, and the job it
/// started reads back through the vault's listing.
#[tokio::test]
async fn a_well_formed_resource_arn_still_starts_a_job() {
    for (case, resource) in [
        (
            "a table of this account",
            format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/demo"),
        ),
        // An ARN with empty region and account fields IS well formed.
        ("a bucket", "arn:aws:s3:::demo-bucket".to_string()),
        (
            "another partition",
            "arn:aws-cn:dynamodb:cn-north-1:000000000000:table/demo".to_string(),
        ),
    ] {
        let router = router();
        let created = create_vault(&router, VAULT, "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );

        let (status, started) = start_on(&router, &resource).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a well-formed ARN must be accepted, got {status} {started:?}"
        );
        let job_id = string_at(&started, "BackupJobId");
        let listed = listed_jobs(&router).await;
        assert!(
            listed.contains(&job_id),
            "case {case:?}: the started job must read back through the listing, got {listed:?}"
        );
    }
}

/// The role the backup would be performed UNDER is a parameter of the request, not the
/// resource it addresses, so a malformed `IamRoleArn` keeps the parameter-value refusal.
#[tokio::test]
async fn a_malformed_role_arn_is_still_a_parameter_refusal() {
    for (case, role) in not_arns() {
        let router = router();
        let created = create_vault(&router, VAULT, "{}").await;
        assert_eq!(
            created.0, 200,
            "setup {case:?}: CreateBackupVault must succeed, got {created:?}"
        );

        let body = json!({
            "BackupVaultName": VAULT,
            "ResourceArn": format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/demo"),
            "IamRoleArn": role,
        });
        let (status, refused) = start_job(&router, &body.to_string()).await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "InvalidParameterValueException"),
            "case {case:?} ({role:?}) as IamRoleArn: expected 400 \
             InvalidParameterValueException, got {status} {refused:?}"
        );
        assert_eq!(
            string_at(&refused, "Context").as_str(),
            "IamRoleArn",
            "case {case:?}: the refusal must blame the member it refused, got {refused:?}"
        );
    }
}
