// SPDX-License-Identifier: CC0-1.0

//! The BLUE/GREEN CONFIGURATION a deployment group carries: the one place
//! `blueGreenDeploymentConfiguration` is asked whether the compute platform the
//! group belongs to has a replacement environment for it to configure — and the
//! precondition it does NOT carry, which is its own deployment style.
//!
//! `blueGreenDeploymentConfiguration` is "information about blue/green deployment
//! options for a deployment group"
//! (`smithy_query(query="shape",shape="BlueGreenDeploymentConfiguration")`) and
//! every option it holds reads as an option of a BLUE/GREEN deployment: when newly
//! provisioned instances start receiving traffic (`deploymentReadyOption`), how the
//! replacement environment is provisioned (`greenFleetProvisioningOption`), and what
//! becomes of the original environment once the deployment succeeds
//! (`terminateBlueInstancesOnDeploymentSuccess`). Whether a group runs blue/green
//! deployments is what the OTHER member says — `deploymentStyle`, over
//! `DeploymentType` (IN_PLACE | BLUE_GREEN) and `DeploymentOption`
//! (WITH_TRAFFIC_CONTROL | WITHOUT_TRAFFIC_CONTROL) — so the two members can plainly
//! disagree, and it is tempting to read that disagreement as a request CodeDeploy
//! would refuse with the modelled
//! `InvalidBlueGreenDeploymentConfigurationException` it holds for a blue/green
//! configuration "provided in an invalid format".
//!
//! MEASURED BEHAVIOUR SAYS OTHERWISE. A `CreateDeploymentGroup` is served, and the
//! group created, when it carries a blue/green configuration beside a deployment
//! type of IN_PLACE, beside a deployment option of WITHOUT_TRAFFIC_CONTROL, and when
//! a blue/green group carries no such configuration at all. The two members carry no
//! cross-precondition: the configuration is stored as given and read back as given,
//! and the deployment style decides which of those options a deployment of the group
//! acts on. What a group's style IS still judged against is its compute platform and
//! its own pair ([`super::deployment_style_gate`]), and its load balancer against
//! what that style requires ([`super::load_balancer_gate`]).
//!
//! # The precondition the configuration DOES carry: its compute platform
//!
//! Every option the struct holds configures a FLEET OF INSTANCES — the original
//! environment's instances are terminated or kept alive, the replacement
//! environment's are discovered or provisioned, and traffic is routed to them once
//! they are ready. A compute platform that has no such fleet to configure therefore
//! has nothing the struct can describe, and `blueGreenDeploymentConfiguration` is
//! scoped BY COMPUTE PLATFORM rather than by deployment style: on the Lambda
//! platform, whose deployments shift an alias's traffic between two function
//! versions, a deployment group that carries the struct AT ALL is refused —
//! `InvalidBlueGreenDeploymentConfigurationException` (HTTP 400),
//! [`LAMBDA_BLUE_GREEN_CONFIGURATION_UNSUPPORTED`] — under every deployment style,
//! including the blue/green, traffic-controlled pair a Lambda group may otherwise
//! run. The instance platforms keep it: a Server group stores and reads it back
//! whatever its style, and an Amazon ECS group's replacement task set is exactly
//! what the options describe.
//!
//! Judged by [`blue_green_configuration_refusal`] from every operation that WRITES a
//! deployment group, BEFORE anything is stored, so no group of a platform without a
//! fleet ever holds the struct and no read of this service's state can report one.
//!
//! The behaviour this module records is pinned, over the wire, by
//! `tests/all/blue_green_configuration_precondition.rs`, so a later change cannot
//! reintroduce a refusal CodeDeploy does not give.

use crate::ops::types::BlueGreenDeploymentConfiguration;

use super::appspec::COMPUTE_PLATFORM_LAMBDA;

/// `InvalidBlueGreenDeploymentConfigurationException` (HTTP 400): the sentence a
/// deployment group on the Lambda compute platform that carries a
/// `blueGreenDeploymentConfiguration` is refused with.
///
/// Entirely fixed text: it names the PLATFORM CLASS and the member the request may
/// not carry, so neither the group, the application, the style nor any other name,
/// id or value of the request stands in it.
pub const LAMBDA_BLUE_GREEN_CONFIGURATION_UNSUPPORTED: &str =
    "For Lambda deployment group, blueGreenDeploymentConfiguration can not be specified";

/// The refusal a deployment group that carries this configuration earns, or `None`
/// when its compute platform has a fleet the configuration's options describe.
///
/// `compute_platform` is the platform of the application the group belongs to and
/// `blue_green_deployment_configuration` the configuration the group would CARRY.
/// The verdict does not consult the group's deployment style: the scope is the
/// platform, so a Lambda group is refused under every style, and an instance
/// platform accepts the struct under every style.
///
/// Call it from every operation that writes a deployment group, BEFORE anything is
/// stored.
#[must_use]
pub fn blue_green_configuration_refusal(
    compute_platform: &str,
    blue_green_deployment_configuration: Option<&BlueGreenDeploymentConfiguration>,
) -> Option<&'static str> {
    if compute_platform == COMPUTE_PLATFORM_LAMBDA
        && blue_green_deployment_configuration.is_some()
    {
        return Some(LAMBDA_BLUE_GREEN_CONFIGURATION_UNSUPPORTED);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{blue_green_configuration_refusal, LAMBDA_BLUE_GREEN_CONFIGURATION_UNSUPPORTED};
    use crate::ops::types::{
        BlueGreenDeploymentConfiguration, BlueInstanceTerminationOption, DeploymentReadyOption,
        GreenFleetProvisioningOption,
    };

    /// A configuration naming what becomes of the original environment.
    fn terminating() -> BlueGreenDeploymentConfiguration {
        BlueGreenDeploymentConfiguration {
            terminate_blue_instances_on_deployment_success: Some(BlueInstanceTerminationOption {
                action: Some("TERMINATE".to_string()),
                termination_wait_time_in_minutes: 5,
            }),
            ..empty()
        }
    }

    /// A configuration naming when the replacement environment takes traffic and how
    /// it is provisioned.
    fn provisioning() -> BlueGreenDeploymentConfiguration {
        BlueGreenDeploymentConfiguration {
            deployment_ready_option: Some(DeploymentReadyOption {
                action_on_timeout: Some("CONTINUE_DEPLOYMENT".to_string()),
                wait_time_in_minutes: 0,
            }),
            green_fleet_provisioning_option: Some(GreenFleetProvisioningOption {
                action: Some("DISCOVER_EXISTING".to_string()),
            }),
            ..empty()
        }
    }

    /// The struct with none of its three options filled in: present, all the same.
    fn empty() -> BlueGreenDeploymentConfiguration {
        BlueGreenDeploymentConfiguration::default()
    }

    /// RULE: `blueGreenDeploymentConfiguration` is scoped by COMPUTE PLATFORM — the
    /// Lambda platform has no fleet its options can describe, so a Lambda group
    /// carrying the struct is refused however much of it is filled in, while the
    /// instance platforms accept it.
    ///
    /// The platforms are `ComputePlatform`'s own values
    /// (`smithy_query(query="shape",shape="ComputePlatform")`: Server | Lambda |
    /// ECS) and the configurations each group of members
    /// `BlueGreenDeploymentConfiguration` declares
    /// (`terminateBlueInstancesOnDeploymentSuccess`, `deploymentReadyOption`,
    /// `greenFleetProvisioningOption`), plus the all-empty struct and no struct at
    /// all.
    #[test]
    fn only_a_platform_with_a_fleet_may_carry_a_blue_green_configuration() {
        // (case, compute platform, the configuration the group would carry, the
        // sentence it is refused with)
        let rows: Vec<(
            &str,
            &str,
            Option<BlueGreenDeploymentConfiguration>,
            Option<&str>,
        )> = vec![
            (
                "a Lambda group carrying the termination option",
                "Lambda",
                Some(terminating()),
                Some(LAMBDA_BLUE_GREEN_CONFIGURATION_UNSUPPORTED),
            ),
            (
                "a Lambda group carrying the provisioning options",
                "Lambda",
                Some(provisioning()),
                Some(LAMBDA_BLUE_GREEN_CONFIGURATION_UNSUPPORTED),
            ),
            (
                "a Lambda group carrying an all-empty configuration",
                "Lambda",
                Some(empty()),
                Some(LAMBDA_BLUE_GREEN_CONFIGURATION_UNSUPPORTED),
            ),
            ("a Lambda group carrying none", "Lambda", None, None),
            (
                "a Server group carrying the termination option",
                "Server",
                Some(terminating()),
                None,
            ),
            (
                "a Server group carrying an all-empty configuration",
                "Server",
                Some(empty()),
                None,
            ),
            ("a Server group carrying none", "Server", None, None),
            (
                "an ECS group carrying the termination option",
                "ECS",
                Some(terminating()),
                None,
            ),
            (
                "an ECS group carrying the provisioning options",
                "ECS",
                Some(provisioning()),
                None,
            ),
            ("an ECS group carrying none", "ECS", None, None),
        ];

        for (case, compute_platform, configuration, expected) in rows {
            let answered =
                blue_green_configuration_refusal(compute_platform, configuration.as_ref());
            assert_eq!(
                answered, expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }
}
