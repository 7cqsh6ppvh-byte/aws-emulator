// SPDX-License-Identifier: CC0-1.0

//! The IDENTITY a managed node's guest reports for itself: `aws sts get-caller-identity` run
//! through Run Command, with Systems Manager, Amazon EC2, IAM and AWS STS on one engine
//! ([`super::ec2_instance_managed_nodes`]).
//!
//! RULE under test: a managed node's guest provides the AWS CLI its image ships, and a command
//! line of a group that CLI's reading performs is carried out against this emulator's own
//! service, signed as the session of the role the instance profile carries — so
//! `aws sts get-caller-identity` ("returns details about the IAM user or role whose credentials
//! are used to call the operation") is answered the assumed-role session of THAT role, named for
//! the instance, printed in the form the line asked for, and the invocation reports `Success`
//! with response code 0 and nothing on standard error. It is never answered as a program the
//! guest does not have.
//!
//! Why a client cares: a bootstrap script's first act is routinely to check which role it got —
//! "am I the instance profile I expect" — and every runbook that uses the node's own credentials
//! goes through that same program. A guest that answers the shell's `command not found` for it
//! leaves a client unable to tell an absent program from a denied call, and every in-guest
//! workflow built on the node's own identity unreachable.
//!
//! The rows differ along what the rule generalises over: the printing the line asks for (the
//! whole document, tab-separated values, one member selected by a query) and the Region the call
//! is addressed to — none of which changes WHO the node is. That the reported identity follows
//! the node's own profile rather than anything fixed is its own case, over two nodes running as
//! two different roles.

use serde_json::Value;

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, AL2023_NAME_PATTERN,
};
use super::guest_instance_profile_identity::{
    online, profile_carrying_role, settled_invocation,
};

/// A Region that is not the one the command is sent to, for the row that names one on the
/// command line: the identity a credential speaks for is the same wherever the call is made.
const OTHER_REGION: &str = "eu-west-1";

/// What one node reported for itself: the three members the operation answers.
struct Reported {
    user_id: String,
    account: String,
    arn: String,
}

/// Run `commands` in the node's guest and answer the whole invocation, asserting it is the
/// invocation of a script every line of which succeeded: `Success`, response code 0 and an empty
/// standard error — which is what the CLI leaves behind when its call was carried out.
async fn succeeded_in_guest(
    emulator: &Emulator,
    case: &str,
    instance_id: &str,
    commands: &[String],
) -> String {
    let invocation: Value = settled_invocation(emulator, case, instance_id, commands).await;
    assert_eq!(
        invocation["Status"].as_str().unwrap_or_default(),
        "Success",
        "case {case:?}: expected the invocation to succeed, got {invocation}"
    );
    assert_eq!(
        invocation["ResponseCode"].as_i64(),
        Some(0),
        "case {case:?}: expected response code 0, got {invocation}"
    );
    assert_eq!(
        invocation["StandardErrorContent"].as_str().unwrap_or("-"),
        "",
        "case {case:?}: expected nothing on standard error, got {invocation}"
    );
    invocation["StandardOutputContent"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The identity the node's guest reports with the plain invocation, read out of the document the
/// CLI printed.
async fn reported_identity(emulator: &Emulator, case: &str, instance_id: &str) -> Reported {
    let written =
        succeeded_in_guest(emulator, case, instance_id, &["aws sts get-caller-identity".to_string()])
            .await;
    let document: Value = serde_json::from_str(written.trim()).unwrap_or_else(|error| {
        panic!("case {case:?}: the CLI must print the response document ({error}): {written:?}")
    });
    Reported {
        user_id: document["UserId"].as_str().unwrap_or_default().to_string(),
        account: document["Account"].as_str().unwrap_or_default().to_string(),
        arn: document["Arn"].as_str().unwrap_or_default().to_string(),
    }
}

/// The session ARN AWS reports for the calls an instance makes with its instance profile: a
/// session of that role, named for the instance.
fn session_arn(role_name: &str, instance_id: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{role_name}/{instance_id}",
        engine::emulator_account_id()
    )
}

/// RULE: the guest's CLI reports the assumed-role session of the role the node's instance
/// profile carries, in the form the line asked for.
#[tokio::test]
async fn a_guest_reports_the_role_session_it_signs_its_calls_with() {
    let case = "a node whose profile carries a role its agent registers with";
    let role_name = "guest-identity-role";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = profile_carrying_role(&emulator, case, "guest-identity-profile", role_name).await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    online(&emulator, case, &instance).await;

    let identity = reported_identity(&emulator, case, &instance).await;
    let expected_arn = session_arn(role_name, &instance);
    assert_eq!(
        identity.arn, expected_arn,
        "case {case:?}: expected the session of the node's own role, got {:?}",
        identity.arn
    );
    assert_eq!(
        identity.account,
        engine::emulator_account_id(),
        "case {case:?}: expected the account the node is in, got {:?}",
        identity.account
    );
    // The user id is the composite of the role's own unique id and the session's name, and the
    // role id is minted per run — so what is asserted is the rule, not the run's value.
    let (role_id, session_name) = identity
        .user_id
        .split_once(':')
        .unwrap_or_else(|| panic!("case {case:?}: expected a composite user id, got {:?}", identity.user_id));
    assert!(
        !role_id.is_empty() && session_name == instance,
        "case {case:?}: expected <role id>:{instance} as the user id, got {:?}",
        identity.user_id
    );

    // (case, the command line, what the printing the line asked for must answer)
    let rows: [(&str, String, String); 4] = [
        (
            "the session ARN selected by a query, which is how a script reads just the role",
            "aws sts get-caller-identity --query Arn --output text".to_string(),
            expected_arn.clone(),
        ),
        (
            "the account selected by a query",
            "aws sts get-caller-identity --query Account --output text".to_string(),
            engine::emulator_account_id().to_string(),
        ),
        (
            "the user id selected by a query",
            "aws sts get-caller-identity --query UserId --output text".to_string(),
            identity.user_id.clone(),
        ),
        (
            "a Region named for the call, which does not change who the node is",
            format!("aws sts get-caller-identity --region {OTHER_REGION} --query Arn --output text"),
            expected_arn.clone(),
        ),
    ];
    for (row, command, expected) in rows {
        let written =
            succeeded_in_guest(&emulator, row, &instance, std::slice::from_ref(&command)).await;
        assert_eq!(
            written.trim(),
            expected,
            "case {row:?}: {command:?} must print {expected:?}, got {written:?}"
        );
    }

    // The whole answer as tab-separated values, which is how a script reads every member at
    // once: the three the operation answers and nothing else.
    let row = "the answer as tab-separated values";
    let written = succeeded_in_guest(
        &emulator,
        row,
        &instance,
        &["aws sts get-caller-identity --output text".to_string()],
    )
    .await;
    let mut printed: Vec<&str> = written.trim().split('\t').collect();
    printed.sort_unstable();
    let mut expected = vec![
        identity.user_id.as_str(),
        identity.account.as_str(),
        identity.arn.as_str(),
    ];
    expected.sort_unstable();
    assert_eq!(
        printed, expected,
        "case {row:?}: expected the three members tab-separated, got {written:?}"
    );
}

/// RULE's other half: WHICH identity is reported follows the node's own instance profile, so two
/// nodes running as two different roles report two different sessions.
#[tokio::test]
async fn the_reported_identity_follows_the_node_s_own_profile() {
    let case = "two nodes, each running as a role of its own";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    // (the profile's name, the role it carries)
    let rows: [(&str, &str); 2] = [
        ("first-identity-profile", "first-identity-role"),
        ("second-identity-profile", "second-identity-role"),
    ];
    let mut reported: Vec<(String, String)> = Vec::new();
    for (profile_name, role_name) in rows {
        let profile = profile_carrying_role(&emulator, case, profile_name, role_name).await;
        let instance = emulator.launch(case, &image, Some(&profile)).await;
        emulator.launched_ago(&instance, launched_long_enough_ago());
        online(&emulator, case, &instance).await;
        let written = succeeded_in_guest(
            &emulator,
            role_name,
            &instance,
            &["aws sts get-caller-identity --query Arn --output text".to_string()],
        )
        .await;
        assert_eq!(
            written.trim(),
            session_arn(role_name, &instance),
            "case {case:?}: the node running as {role_name:?} must report its own session, got \
             {written:?}"
        );
        reported.push((role_name.to_string(), written.trim().to_string()));
    }
    let [(_, first), (_, second)] = reported.as_slice() else {
        panic!("case {case:?}: both nodes must have reported an identity, got {reported:?}")
    };
    assert_ne!(
        first, second,
        "case {case:?}: two nodes running as different roles must not report one identity"
    );
}
