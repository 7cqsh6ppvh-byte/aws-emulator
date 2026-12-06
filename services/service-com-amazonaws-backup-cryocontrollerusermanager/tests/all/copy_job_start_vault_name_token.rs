// SPDX-License-Identifier: CC0-1.0

//! What a `StartCopyJob` is told when the NAME it would read its source vault by is not one a
//! backup vault can be called.
//!
//! The rule under test: AWS Backup numbers each condition that refuses a call and reports that
//! number in the refusal's `Code`, so this condition states its own token with its own fixed
//! sentence — the same pair for every form a name outside the grammar can take, and a
//! different pair from the neighbouring conditions of the same member and the same call.
//!
//! The grammar is the model's, read off the member's own constraint
//! (`smithy_query(query="operation", operation="StartCopyJob")`: `SourceBackupVaultName`
//! targets `BackupVaultName`, pattern `^[a-zA-Z0-9\-\_]{2,50}$`), so the rows span the ways a
//! value can fall outside it — each published length bound and one past it, and characters
//! outside the admitted alphabet — and the bounds themselves are asserted INSIDE it, so what
//! the token is attributed to is the condition and not the member.
//!
//! The conditions themselves — the token, the sentence and `Context` of each — are the sibling
//! suite's (`copy_job_start_refusals.rs`), reused here rather than restated, so there is one
//! statement of what each condition says.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::copy_job_start_refusals::{
    refused_copy, stated_by, Stated, UNSET, VAULT_NAME_INVALID, VAULT_NAME_NULL,
};
use crate::plan_and_selection_refusals::{given_backup_job_role, router_with_iam};
use crate::vault_and_backup_job::{create_vault, name_of_length, vault_arn, ACCOUNT, REGION};

/// The vaults the cases copy between, and the action the role they are driven under allows.
const SOURCE_VAULT: &str = "copy-name-token-source";
const DESTINATION_VAULT: &str = "copy-name-token-destination";
const TABLE_CREATING_ACTION: &str = "dynamodb:CreateBackup";

/// The error shape this service declares for a member carrying a value it cannot accept, and
/// the one it declares for a member carrying no value at all — both HTTP 400 client errors of
/// this call (`smithy_query(query="operation", operation="StartCopyJob")`).
const PARAMETER_VALUE_SHAPE: &str = "InvalidParameterValueException";
const MISSING_VALUE_SHAPE: &str = "MissingParameterValueException";

/// The condition a request that names a vault this account does not hold is answered for once
/// the name itself is one a vault can be called: the recovery point it would read resolves to
/// nothing, which the sibling suite words.
const RECOVERY_POINT_NOT_FOUND: (&str, &str) = ("ERROR_2603", "Cannot find recovery point");

/// The lowest and the highest number of characters the model admits in the member, and one
/// past each — read off the pattern's length bound (`{2,50}`).
const SHORTEST_ADMITTED: usize = 2;
const LONGEST_ADMITTED: usize = 50;

/// A recovery-point ARN of this account and Region in the form the model documents for the
/// member, so every row carries a well-formed one and is about the vault NAME.
fn some_point() -> String {
    format!("arn:aws:backup:{REGION}:{ACCOUNT}:recovery-point:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")
}

/// The router, the vaults and the assumable role every case here is driven against: a request
/// naming a vault the grammar admits gets past this condition, so each refusal below is about
/// the name.
async fn given_a_copyable_account() -> (MultiServiceRouter, String, String) {
    let router = router_with_iam();
    for vault in [SOURCE_VAULT, DESTINATION_VAULT] {
        let (status, created) = create_vault(&router, vault, "{}").await;
        assert_eq!(
            status, 200,
            "setup {vault:?}: expected CreateBackupVault 200, got {status} {created:?}"
        );
    }
    let role =
        given_backup_job_role(&router, "/", "copy-name-token-role", TABLE_CREATING_ACTION).await;
    let destination = vault_arn(REGION, DESTINATION_VAULT);
    (router, role, destination)
}

/// The copy start that names its source vault `name`, with every other member well formed.
fn copy_from(name: &str, destination: &str, role: &str) -> Value {
    json!({
        "RecoveryPointArn": some_point(),
        "SourceBackupVaultName": name,
        "DestinationBackupVaultArn": destination,
        "IamRoleArn": role,
    })
}

/// RULE: a source vault name outside the grammar the model declares for one is refused with
/// that condition's own token and fixed sentence, whatever form the name takes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_source_vault_name_outside_the_grammar_states_its_own_token() {
    let (router, role, destination) = given_a_copyable_account().await;

    // Every way a value can fall outside `^[a-zA-Z0-9\-\_]{2,50}$`: shorter than the length
    // bound (no characters at all, and one short of it), longer than it by one, and a
    // character outside the admitted alphabet — in forms the admitted alphabet does not hold
    // (punctuation, whitespace, a path separator, a character outside ASCII).
    let mut names: Vec<String> = vec![
        String::new(),
        name_of_length(SHORTEST_ADMITTED - 1),
        name_of_length(LONGEST_ADMITTED + 1),
    ];
    names.extend(
        [
            "vault.name",
            "vault name",
            "vault/name",
            "vault:name",
            "vault+name",
            "vault*",
            "vaült",
            "   ",
        ]
        .iter()
        .map(ToString::to_string),
    );
    // And a name far past the bound, so the refusal is the condition's rather than a function
    // of how far outside the value is.
    names.push(name_of_length(LONGEST_ADMITTED * 4));

    let expected = stated_by(VAULT_NAME_INVALID, UNSET);
    for name in names {
        let case = format!("a SourceBackupVaultName outside the grammar ({name:?})");
        let (status, errortype, refusal) =
            refused_copy(&router, &copy_from(&name, &destination, &role)).await;
        assert_eq!(
            (status, errortype.as_str()),
            (400, PARAMETER_VALUE_SHAPE),
            "case {case:?}: expected the parameter-value class, got {status} {errortype} \
             {refusal:?}"
        );
        assert_eq!(
            refusal, expected,
            "case {case:?}: expected that condition's own Code, Message and Context, got \
             {refusal:?}"
        );
    }
}

/// RULE: the token belongs to the CONDITION, so the same member's neighbouring conditions
/// state different ones — a name the grammar admits gets past this condition altogether, and a
/// member carrying no name at all is the missing-value condition with its own token.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_token_is_the_condition_s_and_not_the_member_s() {
    let (router, role, destination) = given_a_copyable_account().await;

    // (case, the body, the error shape, the condition the answer states) — each published
    // bound of the length the grammar admits is INSIDE it, as is a name spanning the admitted
    // alphabet, so such a request is judged on the recovery point it names; a member stated
    // with nothing is the member's absence condition instead.
    let mut rows: Vec<(String, Value, &str, Stated)> = Vec::new();
    for length in [SHORTEST_ADMITTED, LONGEST_ADMITTED, 7] {
        let name = name_of_length(length);
        rows.push((
            format!("a SourceBackupVaultName of {length} characters ({name:?})"),
            copy_from(&name, &destination, &role),
            "ResourceNotFoundException",
            stated_by(RECOVERY_POINT_NOT_FOUND, &some_point()),
        ));
    }
    rows.push((
        "no SourceBackupVaultName at all".to_string(),
        json!({
            "RecoveryPointArn": some_point(),
            "DestinationBackupVaultArn": destination,
            "IamRoleArn": role,
        }),
        MISSING_VALUE_SHAPE,
        stated_by(VAULT_NAME_NULL, UNSET),
    ));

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
            "case {case:?}: expected that condition's own Code, Message and Context, got \
             {refusal:?}"
        );
    }

    // The two conditions of the one member are told apart by their tokens, which is what a
    // client keys its handling on.
    assert_ne!(
        VAULT_NAME_INVALID.0, VAULT_NAME_NULL.0,
        "expected the name-outside-the-grammar condition and the absent-name condition to \
         state different tokens, got {:?} for both",
        VAULT_NAME_INVALID.0
    );
}
