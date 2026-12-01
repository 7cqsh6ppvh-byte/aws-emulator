// SPDX-License-Identifier: CC0-1.0

//! The input member a `Task` state's integration call does NOT have to carry: the token
//! the invoked operation leaves to its client to mint.
//!
//! RULE: an integration call is made with an AWS SDK client, and such a client generates a
//! unique value for an input member the invoked operation's model marks
//! `@idempotencyToken` that the state's parameters leave unset — so the call reaches the
//! service with a token it never asked the workflow author for, a fresh one per call, and
//! a token the parameters DO state is sent exactly as written.
//!
//! The rows differ along what the rule generalises over: the operation of the invoked
//! service the `Resource` names (a write that stages a version, the update that stages one
//! too, a read that marks no such member at all), whether the parameters state the token or
//! leave it unset, and how many times one definition is run.
//!
//! Driven over both services' own wire protocols through the production
//! `MultiServiceRouter` with Step Functions, IAM and Secrets Manager mounted on ONE engine,
//! which is `tests/all/secretsmanager_sdk_task_integration.rs`'s wiring: `tests/all/main.rs`
//! is this binary's crate root, so it is reached through `crate::<suite>`. The observable
//! effect of the generated token is that service's own: "this parameter specifies the
//! unique identifier for the new version", so the version a write stages IS the token the
//! call carried, and the owning service answers with it.

use serde_json::{json, Value};

use crate::secretsmanager_sdk_task_integration::{
    result, version_token, Chain, Workflow, GET_SECRET_VALUE, GET_SECRET_VALUE_ACTION,
    PUT_SECRET_VALUE, PUT_SECRET_VALUE_ACTION, SUCCEEDED,
};

/// The AWS SDK integration family's `Resource` for the update that can stage a version of
/// its own: that family's token for the service and the operation in lowerCamelCase.
const UPDATE_SECRET: &str = "arn:aws:states:::aws-sdk:secretsmanager:updateSecret";

/// The IAM action that call is taken under: the operation publishes its permission under
/// its own name.
const UPDATE_SECRET_ACTION: &str = "secretsmanager:UpdateSecret";

/// The staging label a write stakes its new version under, and the one a read that names
/// no version answers from.
const CURRENT_STAGE: &str = "AWSCURRENT";

/// The modelled bounds of the member the invoked service leaves to its client:
/// `ClientRequestToken` targets `ClientRequestTokenType`, `@length {min:32, max:64}`, on
/// `CreateSecret`, `PutSecretValue`, `UpdateSecret` and `RotateSecret` alike
/// (`smithy_query(query="operation",operation="PutSecretValue,UpdateSecret",
/// model_path="services/service-com-amazonaws-secretsmanager-secretsmanager/smithy-model/
/// com-amazonaws-secretsmanager-secretsmanager.json")`). A value the client minted has to be
/// one the member can carry, so a generated token is held to those bounds.
const TOKEN_CHARS: std::ops::RangeInclusive<usize> = 32..=64;

/// A policy granting `actions` over `resource`.
fn grant_of(actions: &[&str], resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": resource }],
    })
}

/// The `VersionId` a served task's result carries, which for a version-creating write is
/// the token the call was made with.
fn version_of(output: &Value, case: &str) -> String {
    output
        .get("VersionId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a VersionId in {output}"))
        .to_string()
}

/// One row: the operation a `Task` names, the parameters its state builds, and whether the
/// token the version is staked under is the one the parameters stated.
struct Row {
    case: &'static str,
    machine: &'static str,
    resource: &'static str,
    /// The value the write stores, which the owning service must then hold.
    written: &'static str,
    /// The token the parameters STATE, or `None` where they leave the member unset and the
    /// client is the one to mint it.
    stated: Option<String>,
}

/// A `Task` state whose Secrets Manager write states no `ClientRequestToken` stages a
/// version all the same, under a token the CALL minted — and one that states a token
/// stages it under exactly that token.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_with_no_token_stages_a_version_under_one_the_call_minted() {
    let chain = Chain::new();
    let name = "workflow/token-minted-secret";
    let secret_arn = chain.secret(name, "the-created-credential").await;
    let role_arn = chain
        .role(
            "MintedTokenRole",
            &grant_of(
                &[
                    GET_SECRET_VALUE_ACTION,
                    PUT_SECRET_VALUE_ACTION,
                    UPDATE_SECRET_ACTION,
                ],
                &secret_arn,
            ),
        )
        .await;

    let rows = vec![
        Row {
            case: "a version write whose parameters leave the token unset",
            machine: "minted-put-value",
            resource: PUT_SECRET_VALUE,
            written: "the-value-the-call-staged",
            stated: None,
        },
        Row {
            case: "the UPDATE of the same secret, its token likewise unset",
            machine: "minted-update-secret",
            resource: UPDATE_SECRET,
            written: "the-value-the-update-staged",
            stated: None,
        },
        Row {
            case: "a version write whose parameters state the token themselves",
            machine: "stated-put-value",
            resource: PUT_SECRET_VALUE,
            written: "the-value-the-stated-token-staged",
            stated: Some(version_token("stated-by-the-definition")),
        },
    ];

    // Every token any row's call was made under, so no two of them are the same value.
    let mut staked: Vec<String> = Vec::new();
    for row in rows {
        let Row {
            case,
            machine,
            resource,
            written,
            stated,
        } = row;
        let mut parameters = json!({ "SecretId": &secret_arn, "SecretString": written });
        if let Some(stated) = &stated {
            parameters["ClientRequestToken"] = json!(stated);
        }
        let machine_arn = chain
            .created(machine, Workflow::Express, &role_arn, resource, &parameters)
            .await;
        let answer = chain
            .ran(&machine_arn, Workflow::Express, "only", case)
            .await;
        let output = result(&answer, case);
        let version = version_of(&output, case);

        match &stated {
            // The token the parameters stated is the one the call was made with: the
            // member is what a definition asking for its own retry to be one call writes.
            Some(stated) => assert_eq!(
                &version, stated,
                "case {case:?}: expected the stated token as the new version, got {output}"
            ),
            // A token the CALL minted: a value the member can carry, which the definition
            // never wrote and cannot have been derived from it.
            None => {
                assert!(
                    TOKEN_CHARS.contains(&version.chars().count()),
                    "case {case:?}: expected a token inside {TOKEN_CHARS:?} characters, got \
                     {version:?}"
                );
                assert!(
                    !version.contains(written) && !version.contains(&secret_arn),
                    "case {case:?}: expected a minted token rather than one read off the \
                     request, got {version:?}"
                );
            }
        }
        assert!(
            !staked.contains(&version),
            "case {case:?}: expected a token of this call's own, got {version:?} again"
        );
        staked.push(version.clone());

        // The write really happened in the service that OWNS the secret, under that very
        // token: the current version it answers is the one the call staged.
        let read = chain
            .secrets("GetSecretValue", &json!({ "SecretId": &secret_arn }))
            .await;
        assert_eq!(
            (
                read.get("SecretString").and_then(Value::as_str),
                read.get("VersionId").and_then(Value::as_str),
            ),
            (Some(written), Some(version.as_str())),
            "case {case:?}: expected the staged version to be the one the task wrote, got {read}"
        );
        assert_eq!(
            read.get("VersionStages")
                .and_then(Value::as_array)
                .map(Vec::as_slice),
            Some([json!(CURRENT_STAGE)].as_slice()),
            "case {case:?}: expected the new version to be the current one, got {read}"
        );
    }
}

/// ONE definition that states no token mints a token per CALL: two runs of it stage TWO
/// versions, and the owning service holds both.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_run_of_one_definition_stages_a_version_of_its_own() {
    let chain = Chain::new();
    let secret_arn = chain
        .secret("workflow/token-per-run-secret", "the-created-credential")
        .await;
    let role_arn = chain
        .role(
            "TokenPerRunRole",
            &grant_of(&[PUT_SECRET_VALUE_ACTION], &secret_arn),
        )
        .await;
    let machine_arn = chain
        .created(
            "token-per-run",
            Workflow::Express,
            &role_arn,
            PUT_SECRET_VALUE,
            &json!({ "SecretId": &secret_arn, "SecretString": "the-value-each-run-staged" }),
        )
        .await;

    let mut staged: Vec<String> = Vec::new();
    for run in ["first", "second"] {
        let case = format!("the {run} run of one definition");
        let answer = chain.ran(&machine_arn, Workflow::Express, run, &case).await;
        let version = version_of(&result(&answer, &case), &case);
        assert!(
            !staged.contains(&version),
            "case {case:?}: expected a version of its own, got {version:?} again"
        );
        staged.push(version);
    }

    // Both versions are the owning service's own records: a run that staged a version
    // under a token the call minted is a version that service holds.
    let listed = chain
        .secrets(
            "ListSecretVersionIds",
            &json!({ "SecretId": &secret_arn, "IncludeDeprecated": true }),
        )
        .await;
    let held: Vec<&str> = listed
        .get("Versions")
        .and_then(Value::as_array)
        .map(|versions| {
            versions
                .iter()
                .filter_map(|version| version.get("VersionId").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    for version in &staged {
        assert!(
            held.contains(&version.as_str()),
            "expected Secrets Manager to hold the version {version:?} a run staged, got {listed}"
        );
    }
}

/// An operation whose model marks NO such member is called with the request the state
/// built and nothing besides: a read stages no version, so what a later caller sees is
/// what the write before it left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_read_that_marks_no_token_member_stages_nothing() {
    let chain = Chain::new();
    let value = "the-read-credential";
    let secret_arn = chain.secret("workflow/read-only-secret", value).await;
    let role_arn = chain
        .role(
            "ReadOnlyTokenRole",
            &grant_of(&[GET_SECRET_VALUE_ACTION], &secret_arn),
        )
        .await;
    let before = chain
        .secrets("GetSecretValue", &json!({ "SecretId": &secret_arn }))
        .await;
    let machine_arn = chain
        .created(
            "read-stages-nothing",
            Workflow::Express,
            &role_arn,
            GET_SECRET_VALUE,
            &json!({ "SecretId": &secret_arn }),
        )
        .await;

    let case = "a read whose operation marks no token member";
    let answer = chain
        .ran(&machine_arn, Workflow::Express, "only", case)
        .await;
    assert_eq!(
        answer.get("status").and_then(Value::as_str),
        Some(SUCCEEDED),
        "case {case:?}: expected {SUCCEEDED}, got {answer}"
    );
    let output = result(&answer, case);
    assert_eq!(
        (
            output.get("SecretString").and_then(Value::as_str),
            output.get("VersionId").and_then(Value::as_str),
        ),
        (
            Some(value),
            before.get("VersionId").and_then(Value::as_str),
        ),
        "case {case:?}: expected the version the read answered to be the one already \
         current, got {output}"
    );

    // And the secret's versions are the ones the read found: it staked none.
    let after = chain
        .secrets("ListSecretVersionIds", &json!({ "SecretId": &secret_arn }))
        .await;
    assert_eq!(
        after.get("Versions").and_then(Value::as_array).map(Vec::len),
        Some(1),
        "case {case:?}: expected the read to have staged no version, got {after}"
    );
}
