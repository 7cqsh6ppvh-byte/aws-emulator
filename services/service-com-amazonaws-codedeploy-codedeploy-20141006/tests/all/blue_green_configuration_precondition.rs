// SPDX-License-Identifier: CC0-1.0

//! What a deployment group's `blueGreenDeploymentConfiguration` is judged against:
//! its COMPUTE PLATFORM, and nothing else — driven over the wire through the same
//! front door a client uses.
//!
//! RULE 1: the blue/green configuration and the deployment style of a deployment
//! group carry no cross-precondition. Every option the configuration holds reads as
//! an option of a blue/green deployment (when the replacement environment starts
//! taking traffic, how it is provisioned, what becomes of the original one), and the
//! deployment type is what says whether the group runs such a deployment — but a
//! call that states a type other than BLUE_GREEN while carrying a blue/green
//! configuration is SERVED (recorded behaviour): the configuration is stored as
//! given and read back as given, and the modelled
//! `InvalidBlueGreenDeploymentConfigurationException` is not what such a group
//! earns. The preconditions a group's STYLE is judged against — the style its
//! compute platform can run, and the load balancer that style requires — are
//! asserted in `deployment_style_precondition.rs` and
//! `deployment_group_role_and_target_group_names.rs`.
//!
//! RULE 2: the configuration's options all describe a FLEET OF INSTANCES, so the
//! member is scoped by compute platform: a group of a platform that has no such
//! fleet — the Lambda platform, whose deployments shift an alias's traffic between
//! two function versions — may not carry the member at all, under any deployment
//! style, and the call is refused with
//! `InvalidBlueGreenDeploymentConfigurationException` before anything is stored. The
//! instance platforms keep it.
//!
//! These cases exist so a later change can neither reintroduce a refusal CodeDeploy
//! does not give (the style one) nor drop the one it does give (the platform one).

use serde_json::{json, Value};

use crate::codedeploy_lifecycle::{error_code, require_platform_members, Emulator};

/// The role every group below runs as; this suite mounts no IAM, so the account has
/// no records to resolve it against and only the group's own configuration is
/// judged.
const SERVICE_ROLE: &str = "arn:aws:iam::123456789012:role/CodeDeployRole";

/// A blue/green configuration naming what becomes of the ORIGINAL environment.
fn terminating_config() -> Value {
    json!({
        "terminateBlueInstancesOnDeploymentSuccess": {
            "action": "TERMINATE",
            "terminationWaitTimeInMinutes": 60,
        }
    })
}

/// A blue/green configuration naming the other two options instead: when the
/// replacement environment starts taking traffic, and how it is provisioned.
fn provisioning_config() -> Value {
    json!({
        "deploymentReadyOption": {
            "actionOnTimeout": "CONTINUE_DEPLOYMENT",
            "waitTimeInMinutes": 0,
        },
        "greenFleetProvisioningOption": {"action": "DISCOVER_EXISTING"},
    })
}

/// Create an application on `platform`.
async fn given_application(emulator: &Emulator, name: &str, platform: &str) {
    emulator
        .ok(
            "CreateApplication",
            json!({"applicationName": name, "computePlatform": platform}),
        )
        .await;
}

/// Read `group` back, answering its `deploymentGroupInfo`.
async fn stored_group(emulator: &Emulator, application: &str, group: &str) -> Value {
    emulator
        .ok(
            "GetDeploymentGroup",
            json!({"applicationName": application, "deploymentGroupName": group}),
        )
        .await["deploymentGroupInfo"]
        .clone()
}

/// RULE, at the operation that CREATES a group: whatever deployment style the call
/// states, a blue/green configuration is stored and reads back.
///
/// Rows differ along the style the call states (both values of `DeploymentType`
/// against both values of `DeploymentOption`, the half-stated forms and no style at
/// all, where the server-side default decides) and along the configuration carried
/// (each group of options, and an all-empty one).
#[tokio::test]
async fn a_blue_green_configuration_is_stored_whatever_style_the_call_states() {
    let emulator = Emulator::new();
    let application = "blue-green-inert";
    given_application(&emulator, application, "Server").await;

    // (case, the deploymentStyle the call states — null for none, the
    // blueGreenDeploymentConfiguration it carries, the deploymentType the stored
    // group runs by)
    let cases: Vec<(&str, Value, Value, &str)> = vec![
        (
            "blue/green with traffic control",
            json!({"deploymentType": "BLUE_GREEN", "deploymentOption": "WITH_TRAFFIC_CONTROL"}),
            terminating_config(),
            "BLUE_GREEN",
        ),
        (
            // The one pair CodeDeploy does not support is blue/green WITHOUT
            // traffic control (`deployment_style_precondition`), so the blue/green
            // rows here state the supported pair.
            "blue/green with traffic control, carrying the provisioning options",
            json!({"deploymentType": "BLUE_GREEN", "deploymentOption": "WITH_TRAFFIC_CONTROL"}),
            provisioning_config(),
            "BLUE_GREEN",
        ),
        (
            "in-place without traffic control",
            json!({"deploymentType": "IN_PLACE", "deploymentOption": "WITHOUT_TRAFFIC_CONTROL"}),
            terminating_config(),
            "IN_PLACE",
        ),
        (
            "in-place with traffic control",
            json!({"deploymentType": "IN_PLACE", "deploymentOption": "WITH_TRAFFIC_CONTROL"}),
            provisioning_config(),
            "IN_PLACE",
        ),
        (
            "a style stating only the in-place type",
            json!({"deploymentType": "IN_PLACE"}),
            terminating_config(),
            "IN_PLACE",
        ),
        (
            "a style stating only traffic control",
            json!({"deploymentOption": "WITH_TRAFFIC_CONTROL"}),
            terminating_config(),
            // The type nothing stated is the server-side default's.
            "IN_PLACE",
        ),
        (
            "no style at all",
            Value::Null,
            terminating_config(),
            "IN_PLACE",
        ),
        (
            // The member is stored however much of it is filled in.
            "an all-empty configuration beside an in-place style",
            json!({"deploymentType": "IN_PLACE", "deploymentOption": "WITHOUT_TRAFFIC_CONTROL"}),
            json!({}),
            "IN_PLACE",
        ),
    ];

    for (index, (case, style, config, expected_type)) in cases.iter().enumerate() {
        let group = format!("bg-inert-{index}");
        let mut request = json!({
            "applicationName": application,
            "deploymentGroupName": group,
            "serviceRoleArn": SERVICE_ROLE,
            "blueGreenDeploymentConfiguration": config,
        });
        if !style.is_null() {
            request["deploymentStyle"] = style.clone();
        }
        let (status, body) = emulator.call("CreateDeploymentGroup", request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the group to be created, got {status} with {body:?}"
        );
        let stored = stored_group(&emulator, application, &group).await;
        assert_eq!(
            stored["deploymentStyle"]["deploymentType"].as_str(),
            Some(*expected_type),
            "case {case:?}: expected the group to run by {expected_type}, got {stored:?}"
        );
        for (member, value) in config.as_object().into_iter().flatten() {
            assert_eq!(
                &stored["blueGreenDeploymentConfiguration"][member], value,
                "case {case:?}: expected the stored configuration to carry {member} as {value}, \
                 got {stored:?}"
            );
        }
    }
}

/// RULE, at the other operation that WRITES a group: an update that moves a
/// blue/green group to an in-place style keeps the configuration the group carries
/// rather than being refused for it, and one that replaces the configuration of an
/// in-place group is served too.
#[tokio::test]
async fn an_update_may_move_the_style_while_the_configuration_stays() {
    let emulator = Emulator::new();
    let application = "blue-green-inert-update";
    given_application(&emulator, application, "Server").await;
    let group = "blue-green-inert-update-group";
    emulator
        .ok(
            "CreateDeploymentGroup",
            json!({
                "applicationName": application,
                "deploymentGroupName": group,
                "serviceRoleArn": SERVICE_ROLE,
                "deploymentStyle": {
                    "deploymentType": "BLUE_GREEN",
                    "deploymentOption": "WITH_TRAFFIC_CONTROL",
                },
                "blueGreenDeploymentConfiguration": terminating_config(),
            }),
        )
        .await;

    // (case, the members the update names, the deploymentType the group runs by
    // afterwards)
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "the style alone moved to in-place, the configuration left where it was",
            json!({
                "deploymentStyle": {
                    "deploymentType": "IN_PLACE",
                    "deploymentOption": "WITHOUT_TRAFFIC_CONTROL",
                }
            }),
            "IN_PLACE",
        ),
        (
            "a replacement configuration on the now in-place group",
            json!({"blueGreenDeploymentConfiguration": provisioning_config()}),
            "IN_PLACE",
        ),
        (
            "both members moved back together",
            json!({
                "deploymentStyle": {
                    "deploymentType": "BLUE_GREEN",
                    "deploymentOption": "WITH_TRAFFIC_CONTROL",
                },
                "blueGreenDeploymentConfiguration": terminating_config(),
            }),
            "BLUE_GREEN",
        ),
    ];

    for (case, members, expected_type) in cases {
        let mut request = json!({
            "applicationName": application,
            "currentDeploymentGroupName": group,
        });
        for (member, value) in members.as_object().into_iter().flatten() {
            request[member] = value.clone();
        }
        let (status, body) = emulator.call("UpdateDeploymentGroup", request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the update to be served, got {status} with {body:?}"
        );
        let stored = stored_group(&emulator, application, group).await;
        assert_eq!(
            stored["deploymentStyle"]["deploymentType"].as_str(),
            Some(expected_type),
            "case {case:?}: expected the group to run by {expected_type}, got {stored:?}"
        );
        assert!(
            stored["blueGreenDeploymentConfiguration"].is_object(),
            "case {case:?}: expected the group to keep a blue/green configuration, got {stored:?}"
        );
    }
}

/// `InvalidBlueGreenDeploymentConfigurationException`: the sentence a deployment
/// group of a platform with no instance fleet is refused with. Fixed text in full —
/// it names the platform CLASS and the member, so no name, id or value of the
/// request stands in it.
const LAMBDA_CONFIGURATION_REFUSED: &str =
    "For Lambda deployment group, blueGreenDeploymentConfiguration can not be specified";

/// The application each platform's groups are created under.
fn application_for(platform: &str) -> String {
    format!("blue-green-platform-{platform}")
}

/// RULE 2, at the operation that CREATES a group: the member is admissible only on a
/// compute platform that HAS the instance fleet its options describe, so a Lambda
/// group carrying it is refused — under every deployment style — and nothing is
/// stored for the refused call.
///
/// Rows differ along the compute platform (`ComputePlatform`'s own values,
/// `smithy_query(query="shape",shape="ComputePlatform")`: Server | Lambda | ECS),
/// along the deployment style the call states (both admissible pairs, a half-stated
/// one and no style at all, where the server-side default decides) and along the
/// configuration carried (each group of options
/// `BlueGreenDeploymentConfiguration` declares, an all-empty one, and none).
#[tokio::test]
async fn a_blue_green_configuration_is_scoped_by_compute_platform() {
    let emulator = Emulator::new();
    for platform in ["Server", "Lambda", "ECS"] {
        given_application(&emulator, &application_for(platform), platform).await;
    }

    // (case, the platform of the application the group is created under, the
    // deploymentStyle the call states — null for none, the
    // blueGreenDeploymentConfiguration it carries — null for none, whether the
    // call is refused)
    let cases: Vec<(&str, &str, Value, Value, bool)> = vec![
        (
            "a Lambda group that is blue/green with traffic control",
            "Lambda",
            json!({"deploymentType": "BLUE_GREEN", "deploymentOption": "WITH_TRAFFIC_CONTROL"}),
            terminating_config(),
            true,
        ),
        (
            // The platform decides, not the style: the in-place pair is refused
            // for the member just the same.
            "a Lambda group that is in-place without traffic control",
            "Lambda",
            json!({"deploymentType": "IN_PLACE", "deploymentOption": "WITHOUT_TRAFFIC_CONTROL"}),
            provisioning_config(),
            true,
        ),
        (
            "a Lambda group stating only the in-place type",
            "Lambda",
            json!({"deploymentType": "IN_PLACE"}),
            terminating_config(),
            true,
        ),
        (
            "a Lambda group stating no style at all",
            "Lambda",
            Value::Null,
            provisioning_config(),
            true,
        ),
        (
            // Present is present, however little of it is filled in.
            "a Lambda group carrying an all-empty configuration",
            "Lambda",
            json!({"deploymentType": "IN_PLACE", "deploymentOption": "WITHOUT_TRAFFIC_CONTROL"}),
            json!({}),
            true,
        ),
        (
            "a Lambda group carrying no configuration at all",
            "Lambda",
            json!({"deploymentType": "BLUE_GREEN", "deploymentOption": "WITH_TRAFFIC_CONTROL"}),
            Value::Null,
            false,
        ),
        (
            "a Server group that is blue/green with traffic control",
            "Server",
            json!({"deploymentType": "BLUE_GREEN", "deploymentOption": "WITH_TRAFFIC_CONTROL"}),
            terminating_config(),
            false,
        ),
        (
            "a Server group that is in-place without traffic control",
            "Server",
            json!({"deploymentType": "IN_PLACE", "deploymentOption": "WITHOUT_TRAFFIC_CONTROL"}),
            provisioning_config(),
            false,
        ),
        (
            // The Amazon ECS platform's replacement TASK SET is exactly what the
            // options describe, so that platform keeps the member too. Its own
            // preconditions (the one style it runs, and the load balancer that
            // style requires) are filled in for the row.
            "an ECS group carrying the termination option",
            "ECS",
            Value::Null,
            terminating_config(),
            false,
        ),
        (
            "an ECS group carrying the provisioning options",
            "ECS",
            Value::Null,
            provisioning_config(),
            false,
        ),
    ];

    for (index, (case, platform, style, config, refused)) in cases.iter().enumerate() {
        let application = application_for(platform);
        let group = format!("bg-platform-{index}");
        let mut request = json!({
            "applicationName": application,
            "deploymentGroupName": group,
            "serviceRoleArn": SERVICE_ROLE,
        });
        if !style.is_null() {
            request["deploymentStyle"] = style.clone();
        }
        if !config.is_null() {
            request["blueGreenDeploymentConfiguration"] = config.clone();
        }
        require_platform_members(platform, &mut request);
        let (status, body) = emulator.call("CreateDeploymentGroup", request).await;

        if !*refused {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the group to be created, got {status} with {body:?}"
            );
            let stored = stored_group(&emulator, &application, &group).await;
            if config.is_null() {
                // The service never synthesises the member for a group whose
                // call carried none.
                assert!(
                    stored["blueGreenDeploymentConfiguration"].is_null(),
                    "case {case:?}: expected the stored group to carry no blue/green \
                     configuration, got {stored:?}"
                );
            } else {
                for (member, value) in config.as_object().into_iter().flatten() {
                    assert_eq!(
                        &stored["blueGreenDeploymentConfiguration"][member], value,
                        "case {case:?}: expected the stored configuration to carry {member} as \
                         {value}, got {stored:?}"
                    );
                }
            }
            continue;
        }

        assert_eq!(
            (status, error_code(&body).as_str(), body["message"].as_str()),
            (
                400,
                "InvalidBlueGreenDeploymentConfigurationException",
                Some(LAMBDA_CONFIGURATION_REFUSED)
            ),
            "case {case:?}: expected 400 InvalidBlueGreenDeploymentConfigurationException \
             {LAMBDA_CONFIGURATION_REFUSED:?}, got {status} with {body:?}"
        );
        // The refusal has no effect on state: the group is in no listing, and its
        // name resolves to nothing.
        let listed = emulator
            .ok(
                "ListDeploymentGroups",
                json!({"applicationName": application}),
            )
            .await;
        let names = listed["deploymentGroups"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            !names.iter().any(|listed| listed.as_str() == Some(&group)),
            "case {case:?}: expected {group} to be listed by nothing, got {names:?}"
        );
        let (read_status, read_body) = emulator
            .call(
                "GetDeploymentGroup",
                json!({"applicationName": application, "deploymentGroupName": group}),
            )
            .await;
        let not_found = format!("No Deployment Group found for name: {group}");
        assert_eq!(
            (
                read_status,
                error_code(&read_body).as_str(),
                read_body["message"].as_str()
            ),
            (
                400,
                "DeploymentGroupDoesNotExistException",
                Some(not_found.as_str())
            ),
            "case {case:?}: expected the refused group to resolve to nothing with \
             {not_found:?}, got {read_status} with {read_body:?}"
        );
    }
}

/// RULE 2, at the other operation that WRITES a group: an update may not put the
/// member on a group of a platform that has no fleet for it either, and the group it
/// refuses keeps carrying none.
///
/// Rows differ along the configuration the update names (each group of options, and
/// an all-empty one) and along whether the update names other members beside it.
#[tokio::test]
async fn an_update_may_not_put_the_configuration_on_a_lambda_group() {
    let emulator = Emulator::new();
    let application = "blue-green-platform-update";
    given_application(&emulator, application, "Lambda").await;
    let group = "blue-green-platform-update-group";
    emulator
        .ok(
            "CreateDeploymentGroup",
            json!({
                "applicationName": application,
                "deploymentGroupName": group,
                "serviceRoleArn": SERVICE_ROLE,
                "deploymentStyle": {
                    "deploymentType": "BLUE_GREEN",
                    "deploymentOption": "WITH_TRAFFIC_CONTROL",
                },
            }),
        )
        .await;

    // (case, the members the update names besides the configuration, the
    // configuration it names)
    let cases: Vec<(&str, Value, Value)> = vec![
        (
            "the configuration alone",
            json!({}),
            terminating_config(),
        ),
        (
            "the provisioning options alone",
            json!({}),
            provisioning_config(),
        ),
        (
            "an all-empty configuration alone",
            json!({}),
            json!({}),
        ),
        (
            // A member the update would otherwise have been served for does not
            // carry the configuration in with it.
            "the configuration beside an in-place style and a new role",
            json!({
                "deploymentStyle": {
                    "deploymentType": "IN_PLACE",
                    "deploymentOption": "WITHOUT_TRAFFIC_CONTROL",
                },
                "serviceRoleArn": "arn:aws:iam::123456789012:role/OtherCodeDeployRole",
            }),
            terminating_config(),
        ),
    ];

    for (case, members, config) in cases {
        let mut request = json!({
            "applicationName": application,
            "currentDeploymentGroupName": group,
            "blueGreenDeploymentConfiguration": config,
        });
        for (member, value) in members.as_object().into_iter().flatten() {
            request[member] = value.clone();
        }
        let (status, body) = emulator.call("UpdateDeploymentGroup", request).await;
        assert_eq!(
            (status, error_code(&body).as_str(), body["message"].as_str()),
            (
                400,
                "InvalidBlueGreenDeploymentConfigurationException",
                Some(LAMBDA_CONFIGURATION_REFUSED)
            ),
            "case {case:?}: expected 400 InvalidBlueGreenDeploymentConfigurationException \
             {LAMBDA_CONFIGURATION_REFUSED:?}, got {status} with {body:?}"
        );
        let stored = stored_group(&emulator, application, group).await;
        assert!(
            stored["blueGreenDeploymentConfiguration"].is_null(),
            "case {case:?}: expected the group to carry no blue/green configuration, got {stored:?}"
        );
        // Nothing else the refused update named was applied either.
        assert_eq!(
            stored["deploymentStyle"]["deploymentType"].as_str(),
            Some("BLUE_GREEN"),
            "case {case:?}: expected the refused update to leave the style where it was, \
             got {stored:?}"
        );
    }
}
