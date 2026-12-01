// SPDX-License-Identifier: CC0-1.0

//! What a `StartCopyJob` that cannot be served is TOLD: the `Code`, the `Message` and the
//! `Context` of each condition that stops a copy, and the order the conditions are decided
//! in.
//!
//! The rules under test, each over a table rather than one request:
//!
//! * every refusal of this call carries the token and the FIXED sentence AWS Backup states
//!   for THAT condition, with `Context` carrying the request ARN the condition was decided on
//!   and nothing where AWS states nothing there — never the class-wide per-member template,
//!   whose sentence names a member and whose `Context` is a member NAME;
//! * a required member the request leaves unstated is that member's own condition: the
//!   recovery point and either vault in the class the model gives a parameter that is
//!   missing, each with the sentence AWS states for THAT member, and the role the copy would
//!   be performed under in the parameter-value class with the sentence the recorded refusal
//!   of a copy start naming no role carries — the same condition a role ARN that is stated
//!   and is not an ARN earns;
//! * a value of a member is judged before either end of the copy is resolved, and the ROLE
//!   before the recovery point: a copy runs by assuming that role, so a role AWS Backup
//!   cannot assume stops the call whatever the source vault holds, and the caller is never
//!   told to fix a recovery point when the role is the problem;
//! * a well-formed request against a stored, finished recovery point is still served, so
//!   every refusal above is about its condition and not about the operation.
//!
//! Every case drives real HTTP through the router: the Backup wire is the shared harness in
//! `vault_and_backup_job.rs`, and IAM is mounted beside Backup on one engine
//! (`plan_and_selection_refusals.rs`'s `router_with_iam`), because whether a role can be
//! assumed is a question put to IAM over the emulator's own in-process callback and answered
//! from the record `CreateRole` wrote.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::plan_and_selection_refusals::{create_role, given_backup_job_role, router_with_iam};
use crate::recovery_point_deletion::completed_point;
use crate::vault_and_backup_job::{
    call, call_reported, create_vault, name_of_length, vault_arn, ACCOUNT, REGION,
};

/// The vault every case copies FROM, and the vault every case copies INTO.
const SOURCE_VAULT: &str = "copy-refusal-source";
const DESTINATION_VAULT: &str = "copy-refusal-destination";

/// The creating action AWS publishes for a DynamoDB table's backup role (AWS Backup,
/// *Managed policies*), so a role provisioned with it can perform the backup that writes the
/// source point the control copies.
const TABLE_CREATING_ACTION: &str = "dynamodb:CreateBackup";

/// The `(Code, Message, Context)` a refusal states: what every case here compares.
pub(crate) type Stated = (String, String, String);

/// The role name and path `StartBackupJob` is driven under by the shared recovery-point
/// setup, so creating it in IAM is what makes that setup's backups performable here.
const SERVICE_ROLE_PATH: &str = "/service-role/";
const SERVICE_ROLE_NAME: &str = "AWSBackupDefaultServiceRole";

/// The tokens and the fixed sentences AWS Backup states each of this call's conditions with.
pub(crate) const RECOVERY_POINT_NULL: (&str, &str) = ("ERROR_4603", "Recovery Point ARN is null");
const RECOVERY_POINT_ARN_INVALID: (&str, &str) = ("ERROR_3603", "Invalid recovery point ARN");
const RECOVERY_POINT_NOT_FOUND: (&str, &str) = ("ERROR_2603", "Cannot find recovery point");
pub(crate) const VAULT_ARN_NULL: (&str, &str) = ("ERROR_41005", "Backup Vault ARN is null");
const ROLE_NOT_ASSUMABLE: (&str, &str) = ("ERROR_3017", "IAM Role cannot be assumed by AWS Backup");
pub(crate) const VAULT_NAME_NULL: (&str, &str) = ("ERROR_4002", "Backup vault name is null");
/// The conditions this emulator states with a sentence and NO token: the token AWS numbers
/// each of them with on this call is not one the model, the operation's documentation or a
/// recorded answer of this service states, so the emulator states the class and the sentence
/// and carries no `Code` rather than a value no AWS answer does. These two rows therefore pin
/// what the emulator states TODAY — the day a recorded answer names those tokens, the
/// builders in `crate::state`'s copy-start refusals carry them and these two constants gain
/// them with it.
pub(crate) const VAULT_NAME_INVALID: (&str, &str) = (UNSET, "Backup vault name is not valid");
pub(crate) const ROLE_ARN_INVALID: (&str, &str) = (UNSET, "Provided IamRoleArn is invalid.");

/// What a case reports for a body member the refusal does not carry.
pub(crate) const UNSET: &str = "<unset>";

/// A trust document admitting a service that is NOT this one's (`backup.amazonaws.com`, the
/// principal a role AWS Backup acts under has to admit), so a role created with it is one AWS
/// Backup cannot assume even though this account holds it. (The sibling suites' trust builder
/// is private to the file that owns the trust-document rows, and this suite needs the one
/// document those rows do not provision.)
fn other_service_trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": "ec2.amazonaws.com"},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// `PUT /copy-jobs`, as the model binds `StartCopyJob`, answered with the status, the error
/// shape the response NAMES to a client (`x-amzn-errortype`) and the `Code`, `Message` and
/// `Context` members of the body — the four things a client reads a refusal from.
pub(crate) async fn refused_copy(
    router: &MultiServiceRouter,
    body: &Value,
) -> (u16, String, Stated) {
    let (status, errortype, answered) =
        call_reported(router, "PUT", "/copy-jobs", Some(&body.to_string())).await;
    (status, errortype, stated_members(&answered))
}

/// The `(Code, Message, Context)` a refusal body states, [`UNSET`] for a member it carries
/// none of — a plain triple rather than a type of its own, since what every case here
/// compares is those three strings.
fn stated_members(body: &Value) -> Stated {
    let member = |name: &str| {
        body.get(name)
            .and_then(Value::as_str)
            .unwrap_or(UNSET)
            .to_string()
    };
    (member("Code"), member("Message"), member("Context"))
}

/// The triple a condition states: its `(Code, Message)` pair, with `context`.
pub(crate) fn stated_by(condition: (&str, &str), context: &str) -> Stated {
    (
        condition.0.to_string(),
        condition.1.to_string(),
        context.to_string(),
    )
}

/// Both vaults the cases name, in [`REGION`].
async fn create_both_vaults(router: &MultiServiceRouter) {
    for vault in [SOURCE_VAULT, DESTINATION_VAULT] {
        let (status, created) = create_vault(router, vault, "{}").await;
        assert_eq!(
            status, 200,
            "setup {vault:?}: expected CreateBackupVault 200, got {status} {created:?}"
        );
    }
}

/// A recovery-point ARN of this account and Region that no backup ever wrote, in the form
/// the model documents for the member ("for example,
/// `arn:aws:backup:us-east-1:123456789012:recovery-point:1EB3B5E7-9EB0-435A-A80B-108B488B0D45`").
fn unwritten_point(id: &str) -> String {
    format!("arn:aws:backup:{REGION}:{ACCOUNT}:recovery-point:{id}")
}

/// RULE: each condition that refuses a copy start is answered with the class, the token and
/// the fixed sentence AWS Backup states for THAT condition, and `Context` carries the request
/// ARN the condition was decided on — or nothing, where AWS carries nothing there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_condition_states_its_own_code_message_and_context() {
    let router = router_with_iam();
    create_both_vaults(&router).await;
    let assumable = given_backup_job_role(
        &router,
        "/",
        "copy-refusal-role",
        TABLE_CREATING_ACTION,
    )
    .await;
    let untrusted = create_role(
        &router,
        "/",
        "copy-refusal-other-service-role",
        &other_service_trust(),
    )
    .await;
    let destination = vault_arn(REGION, DESTINATION_VAULT);
    let point = unwritten_point("11111111-2222-3333-4444-555555555555");
    let other_point = unwritten_point("99999999-8888-7777-6666-555555555555");

    // (case, the body the start carries, the error shape it is answered with, the refusal
    // body's three members) — the rows span every condition this call states, and within a
    // condition they differ along what the rule generalises over: which member carries
    // nothing, the FORM a value takes that is not an ARN, the way a vault name can be
    // outside the grammar the model declares for it, and what a well-formed role ARN can
    // name.
    let rows: Vec<(String, Value, &str, Stated)> = vec![
        (
            "no RecoveryPointArn".to_string(),
            json!({
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": assumable,
            }),
            "MissingParameterValueException",
            stated_by(RECOVERY_POINT_NULL, UNSET),
        ),
        (
            "no SourceBackupVaultName".to_string(),
            json!({
                "RecoveryPointArn": point,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": assumable,
            }),
            "MissingParameterValueException",
            stated_by(VAULT_NAME_NULL, UNSET),
        ),
        (
            "no DestinationBackupVaultArn".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "IamRoleArn": assumable,
            }),
            "MissingParameterValueException",
            stated_by(VAULT_ARN_NULL, UNSET),
        ),
        (
            "no IamRoleArn".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
            }),
            "InvalidParameterValueException",
            stated_by(ROLE_ARN_INVALID, UNSET),
        ),
        (
            "an IamRoleArn that is not an ARN".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": "AWSBackupDefaultServiceRole",
            }),
            "InvalidParameterValueException",
            stated_by(ROLE_ARN_INVALID, UNSET),
        ),
        (
            "an empty IamRoleArn".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": "",
            }),
            "InvalidParameterValueException",
            stated_by(ROLE_ARN_INVALID, UNSET),
        ),
        (
            "a role of another account".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": "arn:aws:iam::210987654321:role/copy-refusal-role",
            }),
            "InvalidParameterValueException",
            stated_by(
                ROLE_NOT_ASSUMABLE,
                "arn:aws:iam::210987654321:role/copy-refusal-role",
            ),
        ),
        (
            "an IAM user rather than a role".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": format!("arn:aws:iam::{ACCOUNT}:user/copy-refusal-role"),
            }),
            "InvalidParameterValueException",
            stated_by(
                ROLE_NOT_ASSUMABLE,
                &format!("arn:aws:iam::{ACCOUNT}:user/copy-refusal-role"),
            ),
        ),
        (
            "a role this account holds nothing under".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/never-created"),
            }),
            "InvalidParameterValueException",
            stated_by(
                ROLE_NOT_ASSUMABLE,
                &format!("arn:aws:iam::{ACCOUNT}:role/never-created"),
            ),
        ),
        (
            "a role whose trust admits another service".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": untrusted,
            }),
            "InvalidParameterValueException",
            stated_by(ROLE_NOT_ASSUMABLE, &untrusted),
        ),
        (
            "a recovery point nothing answers to".to_string(),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": assumable,
            }),
            "ResourceNotFoundException",
            stated_by(RECOVERY_POINT_NOT_FOUND, &point),
        ),
        (
            "another recovery point nothing answers to".to_string(),
            json!({
                "RecoveryPointArn": other_point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": assumable,
            }),
            "ResourceNotFoundException",
            stated_by(RECOVERY_POINT_NOT_FOUND, &other_point),
        ),
    ];

    // Every FORM a `RecoveryPointArn` the request STATES can take that is not an ARN at all:
    // the model types the member as `ARN` with no pattern (smithy_query(query="operation",
    // operation="StartCopyJob")), so the service is what refuses it. A value with no
    // characters states nothing and is the member's absence condition instead, which
    // `copy_job_start_null_members.rs` pins beside the other two forms of that.
    let mut rows = rows;
    for value in [
        "not-an-arn",
        "arn:aws:backup",
        "arn::backup::123456789012:recovery-point:1EB3B5E7",
        "recovery-point:1EB3B5E7",
    ] {
        rows.push((
            format!("a RecoveryPointArn that is not an ARN ({value:?})"),
            json!({
                "RecoveryPointArn": value,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": assumable,
            }),
            "InvalidParameterValueException",
            stated_by(RECOVERY_POINT_ARN_INVALID, UNSET),
        ));
    }
    // Every way a `SourceBackupVaultName` can be outside the grammar the model declares for
    // it (`^[a-zA-Z0-9\-\_]{2,50}$`, read off the member's own constraint): one character
    // short of the length bound, one past it, and a character outside the alphabet.
    let one_short = name_of_length(1);
    let one_too_long = name_of_length(51);
    for value in [
        one_short.clone(),
        one_too_long.clone(),
        "two words".to_string(),
        "slashed/name".to_string(),
    ] {
        rows.push((
            format!("a SourceBackupVaultName outside the grammar ({value:?})"),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": value,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": assumable,
            }),
            "InvalidParameterValueException",
            stated_by(VAULT_NAME_INVALID, UNSET),
        ));
    }
    // And each PUBLISHED bound of that grammar is INSIDE it: a name of 2 and of 50
    // characters is a vault name, so such a request is judged on the recovery point it names
    // rather than refused for the name.
    for value in [name_of_length(2), name_of_length(50)] {
        rows.push((
            format!("a SourceBackupVaultName at a published bound ({value:?})"),
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": value,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": assumable,
            }),
            "ResourceNotFoundException",
            stated_by(RECOVERY_POINT_NOT_FOUND, &point),
        ));
    }

    for (case, body, errortype, expected) in rows {
        let case = case.as_str();
        let (status, answered_type, refusal) = refused_copy(&router, &body).await;
        assert_eq!(
            (status, answered_type.as_str()),
            (400, errortype),
            "case {case:?}: expected that condition's own class, got {status} {answered_type} \
             {refusal:?}"
        );
        assert_eq!(
            refusal, expected,
            "case {case:?}: expected that condition's own Code, Message and Context"
        );
    }

    // And none of it copied anything: the destination vault holds no recovery point.
    let (status, listed) = call(
        &router,
        "GET",
        &format!("/backup-vaults/{DESTINATION_VAULT}/recovery-points"),
        None,
    )
    .await;
    assert_eq!(
        (status, listed["RecoveryPoints"].as_array().map(Vec::len)),
        (200, Some(0)),
        "expected a refused copy to store nothing, got {status} {listed:?}"
    );
}

/// RULE: the conditions are decided in the order AWS Backup decides them — a member's own
/// value before either end of the copy, and the ROLE the copy would be performed under
/// before the recovery point it would read — so a request that breaks two of them is
/// answered for the one that is decided first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_role_is_decided_before_the_recovery_point_and_the_members_before_both() {
    let router = router_with_iam();
    create_both_vaults(&router).await;
    let unheld = format!("arn:aws:iam::{ACCOUNT}:role/never-created");
    let destination = vault_arn(REGION, DESTINATION_VAULT);
    let point = unwritten_point("11111111-2222-3333-4444-555555555555");

    // (case, the body, the refusal it is answered for) — every row breaks the role condition
    // AND one more, so what each asserts is WHICH condition the answer is about.
    let rows: Vec<(&str, Value, Stated)> = vec![
        (
            "a role nothing can assume and a recovery point nothing answers to",
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": unheld,
            }),
            stated_by(ROLE_NOT_ASSUMABLE, &unheld),
        ),
        (
            "a role nothing can assume and a source vault this account does not hold",
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": "never-created-vault",
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": unheld,
            }),
            stated_by(ROLE_NOT_ASSUMABLE, &unheld),
        ),
        (
            "a role nothing can assume and a RecoveryPointArn that is not an ARN",
            json!({
                "RecoveryPointArn": "not-an-arn",
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": unheld,
            }),
            stated_by(RECOVERY_POINT_ARN_INVALID, UNSET),
        ),
        (
            "a role nothing can assume and no RecoveryPointArn at all",
            json!({
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": unheld,
            }),
            stated_by(RECOVERY_POINT_NULL, UNSET),
        ),
        (
            "a role nothing can assume and no destination vault at all",
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "IamRoleArn": unheld,
            }),
            stated_by(VAULT_ARN_NULL, UNSET),
        ),
    ];

    for (case, body, expected) in rows {
        let (status, errortype, refusal) = refused_copy(&router, &body).await;
        assert_eq!(
            (status, refusal),
            (400, expected),
            "case {case:?}: expected the condition decided first, got {status} {errortype}"
        );
    }
}

/// RULE: the refusals above are about their conditions and not about the operation — a
/// request naming a stored, finished recovery point, a vault this account holds and a role
/// AWS Backup can assume still starts the copy, and the copy job it mints reads back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_that_breaks_no_condition_still_starts_the_copy() {
    let router = router_with_iam();
    create_both_vaults(&router).await;
    // The role the shared recovery-point setup drives `StartBackupJob` under, provisioned the
    // one way this crate provisions a backup job's role beside a mounted IAM: held by this
    // account, trusted by this service and allowed the action that creates a table's recovery
    // point, so the backup that writes the source point is one that can be performed.
    let role = given_backup_job_role(
        &router,
        SERVICE_ROLE_PATH,
        SERVICE_ROLE_NAME,
        TABLE_CREATING_ACTION,
    )
    .await;
    let resource = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/copy-refusal-control");
    let stored = completed_point(&router, SOURCE_VAULT, &resource).await;

    let (status, started) = call(
        &router,
        "PUT",
        "/copy-jobs",
        Some(
            &json!({
                "RecoveryPointArn": stored,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": vault_arn(REGION, DESTINATION_VAULT),
                "IamRoleArn": role,
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the control\": expected StartCopyJob 200, got {status} {started:?}"
    );
    let copy_job_id = started
        .get("CopyJobId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !copy_job_id.is_empty(),
        "case \"the control\": expected a CopyJobId, got {started:?}"
    );

    // The round trip: the copy job the start minted is a STORED resource, so the describe
    // reads it back against the same source point.
    let (status, described) = call(
        &router,
        "GET",
        &format!("/copy-jobs/{copy_job_id}"),
        None,
    )
    .await;
    assert_eq!(
        (
            status,
            described["CopyJob"]["SourceRecoveryPointArn"].as_str()
        ),
        (200, Some(stored.as_str())),
        "case \"the control\": expected the stored copy job to read back, got {status} \
         {described:?}"
    );
}
