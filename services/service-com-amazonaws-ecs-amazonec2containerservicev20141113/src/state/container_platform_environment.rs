// SPDX-License-Identifier: CC0-1.0

//! The PLATFORM ENVIRONMENT Amazon ECS runs a container of a task it launched with: the
//! EXECUTION ENVIRONMENT the container runs in, and the REGION the task runs in.
//!
//! # The rule this module implements
//!
//! A container Amazon ECS launched runs with variables the PLATFORM supplies, in addition to
//! the ones its own container definition lists (`ContainerDefinition$environment`, "the
//! environment variables to pass to a container", which is the caller's own list):
//!
//! * [`EXECUTION_ENVIRONMENT_VARIABLE`] states WHICH execution environment the container runs
//!   in, as the infrastructure the task was placed on — `Task$launchType` is "the
//!   infrastructure where your task runs on" — under the prefix every Amazon ECS execution
//!   environment carries ([`EXECUTION_ENVIRONMENT_PREFIX`]);
//! * [`REGION_VARIABLE`] and [`DEFAULT_REGION_VARIABLE`] both state the REGION the task runs
//!   in, which are the two variables an AWS SDK inside the container resolves its Region from.
//!
//! Recorded behaviour of the service: the Amazon ECS model describes a container definition's
//! own `environment` and says nothing about the variables the platform adds to it.
//!
//! Every value is read off the TASK and nothing a caller sent: the Region is the Region segment
//! of the task's own ARN — the Region the request that placed it was addressed to, and so the
//! Region it runs in ([`super::request_arn`]) — and the execution environment is the
//! infrastructure that task reports, whichever that is, so a container of an EC2-hosted task
//! states that infrastructure exactly as a container of a Fargate task states Fargate.
//!
//! # Where they sit, and who sees them
//!
//! Like every other variable Amazon ECS injects, these go in BEFORE the definition's own
//! `environment` and before a launch's `ContainerOverride$environment`: a revision or an
//! override that spells one of these names itself is what the container's process sees, which
//! is the precedence the address of the task metadata endpoint
//! ([`super::task_metadata_endpoint`]) and the path of the task role's credentials
//! ([`super::container_credentials_endpoint`]) are given.
//!
//! They are part of the environment of every session that runs INSIDE a container, for the
//! same reason those two are: the container's own program ([`super::container_runtime`]), the
//! health-check probe the agent runs in it ([`super::container_health`]) and the session an
//! `ExecuteCommand` opens ([`super::exec_sessions`]).

use std::collections::BTreeMap;

use super::*;

/// The variable the execution environment of a container Amazon ECS launched is stated under,
/// which is where an AWS SDK inside the container reports its execution environment from.
pub const EXECUTION_ENVIRONMENT_VARIABLE: &str = "AWS_EXECUTION_ENV";

/// The two variables the Region a container runs in is stated under, which are the ones an AWS
/// SDK inside the container resolves its Region from. Both carry the same Region: the task's.
pub const REGION_VARIABLE: &str = "AWS_REGION";
pub const DEFAULT_REGION_VARIABLE: &str = "AWS_DEFAULT_REGION";

/// The prefix an Amazon ECS execution environment is spelled with, which the infrastructure the
/// task runs on follows.
const EXECUTION_ENVIRONMENT_PREFIX: &str = "AWS_ECS_";

/// The EXECUTION ENVIRONMENT a container of a task placed with `launch_type` runs in, and
/// `None` for a launch type that names no infrastructure this service places tasks on.
///
/// The infrastructure is the launch type itself for each launch type a placement names
/// ([`PLACEMENT_LAUNCH_TYPES`]). The remaining one is reached only through a capacity provider:
/// a managed-instances placement runs on Amazon EC2 instances Amazon ECS operates
/// ([`launch_type_through_capacity_provider`]), so its containers run in the Amazon EC2
/// execution environment. A task reporting NO launch type was placed on the capacity registered
/// to its cluster ([`DEFAULT_LAUNCH_TYPE`]), which is that same infrastructure.
#[must_use]
pub fn execution_environment(launch_type: Option<&str>) -> Option<String> {
    let infrastructure = match launch_type.unwrap_or(DEFAULT_LAUNCH_TYPE) {
        LAUNCH_TYPE_MANAGED_INSTANCES => DEFAULT_LAUNCH_TYPE,
        named if PLACEMENT_LAUNCH_TYPES.contains(&named) => named,
        _ => return None,
    };
    Some(format!("{EXECUTION_ENVIRONMENT_PREFIX}{infrastructure}"))
}

/// The platform variables a container of a task placed with `launch_type` in `region` carries.
///
/// A task this store knows no Region for carries no Region variable rather than an empty one: a
/// variable set to nothing is not what a Region resolution reads, and nothing here invents a
/// Region the task was not placed in.
#[must_use]
pub fn platform_environment(launch_type: Option<&str>, region: &str) -> BTreeMap<String, String> {
    let mut variables: BTreeMap<String, String> = BTreeMap::new();
    if let Some(environment) = execution_environment(launch_type) {
        variables.insert(EXECUTION_ENVIRONMENT_VARIABLE.to_string(), environment);
    }
    if !region.is_empty() {
        for name in [REGION_VARIABLE, DEFAULT_REGION_VARIABLE] {
            variables.insert(name.to_string(), region.to_string());
        }
    }
    variables
}

/// Those same variables for ONE task, with both read off the task's own record: the launch type
/// it reports, and the Region of its own ARN.
///
/// What a session inside a container of that task is given where the Region has not already been
/// resolved for another reason ([`super::container_health`], [`super::exec_sessions`]); the
/// container's own run resolves it once for the launch and passes it to
/// [`platform_environment`] directly.
pub(super) fn task_platform_environment(task: &TaskRecord) -> BTreeMap<String, String> {
    let region = super::request_arn::RequestArn::parse(&task.task_arn)
        .map(|arn| arn.region.to_string())
        .unwrap_or_default();
    platform_environment(task.launch_type.as_deref(), &region)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the execution environment states the infrastructure the task was placed on, for
    /// every launch type a task can report — and a value that names no infrastructure this
    /// service places tasks on states none.
    #[test]
    fn the_execution_environment_states_the_infrastructure_the_task_runs_on() {
        let cases: [(Option<&str>, Option<&str>); 7] = [
            (Some("FARGATE"), Some("AWS_ECS_FARGATE")),
            (Some("EC2"), Some("AWS_ECS_EC2")),
            (Some("EXTERNAL"), Some("AWS_ECS_EXTERNAL")),
            // Managed instances are Amazon EC2 instances Amazon ECS operates, and a task that
            // reports no launch type at all runs on the capacity registered to its cluster.
            (Some("MANAGED_INSTANCES"), Some("AWS_ECS_EC2")),
            (None, Some("AWS_ECS_EC2")),
            (Some("fargate"), None),
            (Some(""), None),
        ];
        for (launch_type, expected) in cases {
            let stated = execution_environment(launch_type);
            assert_eq!(
                stated.as_deref(),
                expected,
                "case {launch_type:?}: expected the execution environment {expected:?}, got \
                 {stated:?}"
            );
        }
    }

    /// RULE: both Region variables carry the Region the task runs in, whichever Region that is,
    /// and a task with no Region carries neither rather than an empty one.
    #[test]
    fn both_region_variables_carry_the_region_the_task_runs_in() {
        for region in ["us-west-2", "eu-central-1", "ap-southeast-4", ""] {
            let variables = platform_environment(Some("FARGATE"), region);
            let stated: Vec<Option<&String>> = [REGION_VARIABLE, DEFAULT_REGION_VARIABLE]
                .iter()
                .map(|name| variables.get(*name))
                .collect();
            let expected = (!region.is_empty()).then(|| region.to_string());
            for (name, value) in [REGION_VARIABLE, DEFAULT_REGION_VARIABLE].iter().zip(&stated) {
                assert_eq!(
                    value.cloned(),
                    expected,
                    "case {region:?}: expected {name} to carry {expected:?}, got {value:?}"
                );
            }
        }
    }
}
