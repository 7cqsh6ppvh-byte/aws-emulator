// SPDX-License-Identifier: CC0-1.0

//! WHY a Lambda deployment's AppSpec content was rejected, as the only thing in
//! the response that says so: `errorInformation.message`.
//!
//! The content of an `appSpecContent` (or `string`) revision is validated inside
//! the deployment, not in `CreateDeployment`, and every content that yields no
//! deployment configuration fails the deployment with the SAME
//! `errorInformation.code`
//! (`smithy_query(query="shape",shape="ErrorInformation")` carries the code and
//! "an accompanying error message"). So the message is what a client classifying
//! the rejection branches on: it opens with the statement shared by the whole
//! class and goes on with the clause for the step of reading the file that
//! rejected this content — the file did not parse, or it parsed and states no
//! `Resources` section.
//!
//! Every row drives the two operations a client uses: `CreateDeployment` with the
//! content, then `GetDeployment` polled to the terminal status.

use serde_json::{json, Value};

use crate::codedeploy_lifecycle::{seeded_group, terminal_deployment, Emulator};

/// The `ErrorCode` every AppSpec-content rejection of a Lambda deployment shares
/// (`smithy_query(query="shape",shape="ErrorCode")` carries the enum), which is
/// why the message is the only discriminator.
const INVALID_LAMBDA_CONFIGURATION: &str = "INVALID_LAMBDA_CONFIGURATION";

/// The predefined configuration that shifts all of a Lambda deployment's traffic
/// in one step, so a row's deployment is not held open for a shifting window.
const ALL_AT_ONCE: &str = "CodeDeployDefault.LambdaAllAtOnce";

/// The statement every AppSpec-content rejection opens with, spelled out here as
/// a client matching on it reads it: fixed text, naming neither the deployment nor
/// the content it was handed, and ending with its own sentence terminator.
pub(crate) const APP_SPEC_FAILURE_PREFIX: &str = "The deployment failed because the AppSpec file \
     that specifies the AWS Lambda deployment configuration is missing or has an invalid \
     configuration.";

/// The cause clause of a body that is not a parseable document.
pub(crate) const UNPARSEABLE_CLAUSE: &str =
    "The input AppSpec file is a not well-formed yaml. The template cannot be parsed.";

/// The cause clause of a body that parses and states no `Resources` section.
pub(crate) const NO_RESOURCES_CLAUSE: &str =
    "A Resources section must be specified in the Lambda AppSpec file.";

/// The whole message of a body that is not a parseable document.
pub(crate) fn unparseable_app_spec_message() -> String {
    format!("{APP_SPEC_FAILURE_PREFIX} {UNPARSEABLE_CLAUSE}")
}

/// The whole message of a body that parses and states no `Resources` section.
pub(crate) fn no_resources_app_spec_message() -> String {
    format!("{APP_SPEC_FAILURE_PREFIX} {NO_RESOURCES_CLAUSE}")
}

/// Create a Lambda application and group of its own for `case`, and deploy
/// `content` to it, answering the minted deployment id.
///
/// Each row gets its own group because a group runs one deployment at a time: the
/// rows' deployments then run side by side, and the suite waits once for the
/// windows the clock owes them all rather than once per row.
async fn deploy_content(emulator: &Emulator, index: usize, content: &str) -> String {
    let application = format!("appspec-reject-{index:02}");
    let group = seeded_group(emulator, &application, "Lambda").await;
    let created = emulator
        .ok(
            "CreateDeployment",
            json!({
                "applicationName": application,
                "deploymentGroupName": group,
                "deploymentConfigName": ALL_AT_ONCE,
                "revision": {
                    "revisionType": "AppSpecContent",
                    "appSpecContent": {"content": content},
                },
            }),
        )
        .await;
    let deployment_id = created["deploymentId"].as_str().unwrap_or_default();
    assert!(
        !deployment_id.is_empty(),
        "content {content:?}: CreateDeployment must accept the content and mint an id, got \
         {created:?}"
    );
    deployment_id.to_string()
}

/// The `errorInformation` of the terminal deployment `deployment_id` reached.
async fn failure_of(emulator: &Emulator, deployment_id: &str, case: &str) -> Value {
    let info = terminal_deployment(emulator, deployment_id, case).await;
    assert_eq!(
        info["status"].as_str(),
        Some("Failed"),
        "case {case:?}: expected the deployment to end Failed, got {info:?}"
    );
    assert_eq!(
        info["errorInformation"]["code"].as_str(),
        Some(INVALID_LAMBDA_CONFIGURATION),
        "case {case:?}: expected the {INVALID_LAMBDA_CONFIGURATION} code, got {info:?}"
    );
    info["errorInformation"].clone()
}

/// RULE: a deployment that fails because its revision's AppSpec content yields no
/// deployment configuration reports, after the statement shared by that whole
/// class of failures, the clause for the step of reading the file that rejected
/// this content — one clause for content that is no parseable document, another
/// for content that parses and states no `Resources` section, and the shared
/// statement alone where the file was read and it is what the section declares
/// that fails.
#[tokio::test]
async fn an_app_spec_content_failure_names_the_step_that_rejected_the_file() {
    let emulator = Emulator::new();
    // Rows differ along what the rule generalises over: WHICH step rejected the
    // content, and the form the content takes within that step — a broken flow
    // collection, an unterminated quoted scalar, an anchor that was never
    // declared and nesting past what this emulator parses all fail to parse; a
    // YAML mapping, the same document written as JSON, a `Resources` key with
    // nothing under it and a document that is one scalar all parse and state no
    // section.
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a body whose flow collection is never closed",
            "version: 0.0\nResources: [{\"broken\": {\"Type\": \nhooks - - :\n".to_string(),
            unparseable_app_spec_message(),
        ),
        (
            "a body whose quoted scalar is never terminated",
            "version: 0.0\nResources: \"unterminated\n".to_string(),
            unparseable_app_spec_message(),
        ),
        (
            "a body referring to an anchor it never declares",
            "version: 0.0\nResources: *nowhere\n".to_string(),
            unparseable_app_spec_message(),
        ),
        (
            "a body nested deeper than any AppSpec",
            "[".repeat(512),
            unparseable_app_spec_message(),
        ),
        (
            "a document stating only its version",
            "version: 0.0\n".to_string(),
            no_resources_app_spec_message(),
        ),
        (
            "the same document written as JSON",
            json!({"version": 0.0}).to_string(),
            no_resources_app_spec_message(),
        ),
        (
            "a document whose Resources key carries nothing",
            "version: 0.0\nResources:\n".to_string(),
            no_resources_app_spec_message(),
        ),
        (
            "a document that is one scalar",
            "an appspec this is not\n".to_string(),
            no_resources_app_spec_message(),
        ),
        (
            "a Resources section declaring another platform's resource",
            "version: 0.0\nResources:\n  - web:\n      Type: AWS::ECS::Service\n".to_string(),
            APP_SPEC_FAILURE_PREFIX.to_string(),
        ),
        (
            "a Lambda resource that states no properties",
            "version: 0.0\nResources:\n  - handler:\n      Type: AWS::Lambda::Function\n"
                .to_string(),
            APP_SPEC_FAILURE_PREFIX.to_string(),
        ),
        (
            "a Resources section declaring nothing",
            "version: 0.0\nResources: []\n".to_string(),
            APP_SPEC_FAILURE_PREFIX.to_string(),
        ),
    ];

    let mut started: Vec<(&str, String, String)> = Vec::new();
    for (index, (case, content, expected)) in rows.iter().enumerate() {
        let deployment_id = deploy_content(&emulator, index, content).await;
        started.push((case, expected.clone(), deployment_id));
    }

    for (case, expected, deployment_id) in started {
        let failure = failure_of(&emulator, &deployment_id, case).await;
        assert_eq!(
            failure["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {:?}",
            failure["message"]
        );
    }
}

/// RULE: the two causes that share the one error code are told apart by the
/// message, so a body that does not parse and a body that parses and declares no
/// `Resources` section fail with DIFFERENT messages, each opening with the
/// statement they share.
#[tokio::test]
async fn the_two_causes_sharing_the_code_fail_with_different_messages() {
    let emulator = Emulator::new();
    let unparseable = deploy_content(
        &emulator,
        0,
        "version: 0.0\nResources: [{\"broken\": {\"Type\": \nhooks - - :\n",
    )
    .await;
    let no_resources = deploy_content(&emulator, 1, "version: 0.0\n").await;

    let unparseable = failure_of(&emulator, &unparseable, "a body that does not parse").await;
    let no_resources = failure_of(&emulator, &no_resources, "a body with no Resources").await;

    let read = |failure: &Value| failure["message"].as_str().unwrap_or_default().to_string();
    let (first, second) = (read(&unparseable), read(&no_resources));
    assert_ne!(
        first, second,
        "the two causes sharing one error code must be distinguishable by their messages, got \
         {first:?} for both"
    );
    for (case, message, clause) in [
        ("a body that does not parse", &first, UNPARSEABLE_CLAUSE),
        ("a body with no Resources", &second, NO_RESOURCES_CLAUSE),
    ] {
        assert!(
            message.starts_with(APP_SPEC_FAILURE_PREFIX),
            "case {case:?}: expected the shared statement {APP_SPEC_FAILURE_PREFIX:?} first, got \
             {message:?}"
        );
        assert!(
            message.ends_with(clause),
            "case {case:?}: expected the cause clause {clause:?} last, got {message:?}"
        );
    }
}
