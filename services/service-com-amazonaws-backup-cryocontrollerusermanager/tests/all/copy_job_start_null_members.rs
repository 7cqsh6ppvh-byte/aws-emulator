// SPDX-License-Identifier: CC0-1.0

//! A `StartCopyJob` whose required members are STATED WITH NOTHING: left out, stated as JSON
//! `null`, or stated with no characters at all.
//!
//! The rule under test: a required member a request states with nothing carries no value, so
//! it is the member's ABSENCE condition — the same class, token and fixed sentence a request
//! that omits the member altogether is refused with — and never the condition a value of that
//! member can break (its form). The rows span every `@required` member of the call
//! (`smithy_query(query="operation", operation="StartCopyJob")`: `RecoveryPointArn`,
//! `SourceBackupVaultName`, `DestinationBackupVaultArn`, `IamRoleArn`) and, for each, the ways
//! a request can leave it unstated, so what is asserted is that they agree and that each is
//! that member's own condition.
//!
//! One member is the rule's boundary and is asserted as such: the model declares the grammar
//! of `SourceBackupVaultName` (`^[a-zA-Z0-9\-\_]{2,50}$`, read off the member's own
//! constraint), so a value outside it — the empty one included — is judged by that grammar
//! and earns the condition AWS words for a name no backup vault can be called.
//!
//! The conditions themselves — the token, the sentence and `Context` of each — are the
//! sibling suite's (`copy_job_start_refusals.rs`), reused here rather than restated, so there
//! is one statement of what each condition says.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::copy_job_start_refusals::{
    refused_copy, stated_by, Stated, RECOVERY_POINT_NULL, ROLE_ARN_INVALID, UNSET, VAULT_ARN_NULL,
    VAULT_NAME_INVALID, VAULT_NAME_NULL,
};
use crate::plan_and_selection_refusals::{given_backup_job_role, router_with_iam};
use crate::vault_and_backup_job::{create_vault, vault_arn, ACCOUNT, REGION};

/// The vaults the cases copy between, and the action the role they are driven under allows.
const SOURCE_VAULT: &str = "copy-unstated-source";
const DESTINATION_VAULT: &str = "copy-unstated-destination";
const TABLE_CREATING_ACTION: &str = "dynamodb:CreateBackup";

/// A recovery-point ARN of this account and Region in the form the model documents for the
/// member, so a row that states the member carries a well-formed value and the row is about
/// the member it leaves unstated.
fn some_point() -> String {
    format!("arn:aws:backup:{REGION}:{ACCOUNT}:recovery-point:11111111-2222-3333-4444-555555555555")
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

/// The router, the vaults and the assumable role every case here is driven against: a
/// well-formed request against them is served, so each refusal below is about the member the
/// request leaves unstated.
async fn given_a_copyable_account() -> (MultiServiceRouter, String, String) {
    let router = router_with_iam();
    create_both_vaults(&router).await;
    let role = given_backup_job_role(
        &router,
        "/",
        "copy-unstated-role",
        TABLE_CREATING_ACTION,
    )
    .await;
    let destination = vault_arn(REGION, DESTINATION_VAULT);
    (router, role, destination)
}

/// RULE: a required member stated as JSON `null` carries no value, so the copy start is
/// refused with that member's own absence condition — the same answer, member for member, as
/// a request that omits it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_stated_as_null_is_the_member_left_unstated() {
    let (router, role, destination) = given_a_copyable_account().await;
    let point = some_point();

    // Every required member of the call, with the body that states the other three and the
    // condition this one's absence is refused with.
    let members: Vec<(&str, Value, &str, Stated)> = vec![
        (
            "RecoveryPointArn",
            json!({
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": role,
            }),
            "MissingParameterValueException",
            stated_by(RECOVERY_POINT_NULL, UNSET),
        ),
        (
            "SourceBackupVaultName",
            json!({
                "RecoveryPointArn": point,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": role,
            }),
            "MissingParameterValueException",
            stated_by(VAULT_NAME_NULL, UNSET),
        ),
        (
            "DestinationBackupVaultArn",
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "IamRoleArn": role,
            }),
            "MissingParameterValueException",
            stated_by(VAULT_ARN_NULL, UNSET),
        ),
        (
            "IamRoleArn",
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
            }),
            "InvalidParameterValueException",
            stated_by(ROLE_ARN_INVALID, UNSET),
        ),
    ];

    for (member, omitted, errortype, expected) in members {
        let mut stated_null = omitted.clone();
        stated_null[member] = Value::Null;
        for (form, body) in [("omitted", omitted), ("stated as null", stated_null)] {
            let case = format!("{member} {form}");
            assert_refused_with(&router, &case, &body, errortype, &expected).await;
        }
    }
}

/// RULE: a required member stated with NO CHARACTERS carries no value either, so it earns the
/// same absence condition — except for the member whose grammar the model declares, which
/// that grammar judges.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_stated_with_no_characters_is_the_member_left_unstated() {
    let (router, role, destination) = given_a_copyable_account().await;
    let point = some_point();

    // (the member stated with no characters, the body, the error shape, the condition) — the
    // two members the model types as an `ARN` with no pattern are the service's own to judge,
    // and the role's absence condition is its form one, so an empty value earns that.
    let rows: Vec<(&str, Value, &str, Stated)> = vec![
        (
            "RecoveryPointArn",
            json!({
                "RecoveryPointArn": "",
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": role,
            }),
            "MissingParameterValueException",
            stated_by(RECOVERY_POINT_NULL, UNSET),
        ),
        (
            "DestinationBackupVaultArn",
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": "",
                "IamRoleArn": role,
            }),
            "MissingParameterValueException",
            stated_by(VAULT_ARN_NULL, UNSET),
        ),
        (
            "IamRoleArn",
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": SOURCE_VAULT,
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": "",
            }),
            "InvalidParameterValueException",
            stated_by(ROLE_ARN_INVALID, UNSET),
        ),
        // The boundary of the rule: this member's grammar is the model's, and it admits no
        // empty value, so the empty one is the condition AWS words for a name outside it.
        (
            "SourceBackupVaultName",
            json!({
                "RecoveryPointArn": point,
                "SourceBackupVaultName": "",
                "DestinationBackupVaultArn": destination,
                "IamRoleArn": role,
            }),
            "InvalidParameterValueException",
            stated_by(VAULT_NAME_INVALID, UNSET),
        ),
    ];

    for (member, body, errortype, expected) in rows {
        let case = format!("{member} stated with no characters");
        assert_refused_with(&router, &case, &body, errortype, &expected).await;
    }
}

/// One copy start, answered 400 with `errortype` and the `(Code, Message, Context)` of
/// `expected` — what every case above asserts.
async fn assert_refused_with(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
    errortype: &str,
    expected: &Stated,
) {
    let (status, answered_type, refusal) = refused_copy(router, body).await;
    assert_eq!(
        (status, answered_type.as_str()),
        (400, errortype),
        "case {case:?}: expected that member's own class, got {status} {answered_type} \
         {refusal:?}"
    );
    assert_eq!(
        &refusal, expected,
        "case {case:?}: expected that condition's own Code, Message and Context"
    );
}
