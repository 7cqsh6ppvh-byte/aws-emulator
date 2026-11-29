// SPDX-License-Identifier: CC0-1.0

//! The INVOCATION half of the templated ECS target: the `RunTask` one occurrence makes
//! in the cluster the target's ARN names.
//!
//! `Target$EcsParameters` is "the templated target type for the Amazon ECS `RunTask` API
//! operation", so a schedule whose `Target$Arn` names an ECS CLUSTER is invoked by
//! RUNNING the task that block describes in that cluster — the same reading every other
//! templated kind is invoked by ([`super::invocation`]), where the ARN names the resource
//! and the API is the one that kind of resource is invoked by. Every member of the block
//! is a member of the run: the task definition, the count, the launch type, the network an
//! `awsvpc` task joins, the platform version, the group, the capacity-provider strategy,
//! the placement constraints and strategy, the managed-tag and execute-command switches,
//! the tag propagation, the tags and the reference id.
//!
//! What the schedule HANDS the target is the run's `overrides`: `RunTask$overrides` is
//! "a list of container overrides in JSON format that specify the name of a container in
//! the specified task definition and the overrides it should receive", which is why
//! `Target$Input` — "the text, or well-formed JSON, passed to the target" — is read as
//! that `TaskOverride` document ([`task_override`]). A schedule stating no `Input` of its
//! own overrides nothing and runs the revision as it is registered.
//!
//! ## How the call is made
//!
//! Through the one statement of how an AWS API call is made in process
//! ([`integration::aws_sdk_call`]) rather than through a client of its own, because the
//! call is the SAME `ecs:runTask` a universal target names
//! (`arn:<partition>:scheduler:::aws-sdk:ecs:runTask`): one request document serves the
//! attempt and the dead-letter record of an attempt that failed
//! ([`run_task_request`]), so a schedule's ECS invocation is one call written once,
//! whichever kind of target named it.
//!
//! ## What an answer means
//!
//! `RunTask` answers "the newly created task resource" beside "any failures associated
//! with the call" (`RunTaskResponse`), so a call that placed at least one task delivered
//! the occurrence and a call that placed NONE delivered nothing: that is a failed
//! invocation carrying the account Amazon ECS gave of it ([`placed`]), which the
//! schedule's retry policy and its dead-letter route then act on, rather than a success
//! nothing ran behind.

use ::serde_json::{Map, Value};
use ::service_com_amazonaws_sfn_awsstepfunctions::state::integration;

use crate::ops::types::{EcsParameters, Target};

use super::dead_letter::{
    failure_of_answer, failure_of_entry, unanswered, Attempt, UNREADABLE_FAILURE_CODE,
};

/// The ARN namespace of Amazon ECS, whose clusters a schedule runs tasks in
/// (`smithy_query(query="service_info")` of that service: `arnNamespace` `ecs`).
pub(crate) const ECS_ARN_NAMESPACE: &str = "ecs";

/// The resource type an Amazon ECS cluster's ARN names
/// (`arn:<partition>:ecs:<region>:<account>:cluster/<name>`), which is the resource a
/// templated ECS target addresses.
const CLUSTER_RESOURCE_TYPE: &str = "cluster";

/// The IAM action this invocation performs: "EventBridge Scheduler … calls `RunTask`" for
/// a schedule whose target names a cluster, which is the permission its execution role has
/// to carry.
pub(crate) const RUN_TASK_ACTION: &str = "ecs:RunTask";

/// The condition key naming the CLUSTER the run places its task in — the key Amazon ECS
/// publishes for that action — so a grant scoped to one cluster authorizes runs into that
/// cluster and no other.
pub(crate) const CLUSTER_CONDITION_KEY: &str = "ecs:cluster";

/// The SDK service id of Amazon ECS and the SDK's own name for the operation this
/// invocation makes, as the one statement of an in-process AWS call names a call
/// ([`integration::aws_sdk_call`]).
const ECS_SDK_SERVICE: &str = "ecs";
/// See [`ECS_SDK_SERVICE`].
const RUN_TASK_OPERATION: &str = "runTask";

/// How many tasks a run places when the target's parameters name no count:
/// `EcsParameters$TaskCount` is "the number of tasks to create based on `TaskDefinition`.
/// The default is 1."
const DEFAULT_TASK_COUNT: i64 = 1;

/// The lowest status that is not a success, where the answer carries a refusal rather than
/// the operation's own result.
const FIRST_ERROR_STATUS: u16 = 400;

/// The members of `RunTask`'s own request, in that operation's model spelling
/// (`smithy_query(query="operation",operation="RunTask",model_path="services/
/// service-com-amazonaws-ecs-amazonec2containerservicev20141113/smithy-model/
/// com-amazonaws-ecs-amazonec2containerservicev20141113.json")`).
const CLUSTER_MEMBER: &str = "cluster";
/// See [`CLUSTER_MEMBER`].
const TASK_DEFINITION_MEMBER: &str = "taskDefinition";
/// See [`CLUSTER_MEMBER`].
const COUNT_MEMBER: &str = "count";
/// See [`CLUSTER_MEMBER`].
const LAUNCH_TYPE_MEMBER: &str = "launchType";
/// See [`CLUSTER_MEMBER`].
const NETWORK_CONFIGURATION_MEMBER: &str = "networkConfiguration";
/// See [`CLUSTER_MEMBER`].
const PLATFORM_VERSION_MEMBER: &str = "platformVersion";
/// See [`CLUSTER_MEMBER`].
const GROUP_MEMBER: &str = "group";
/// See [`CLUSTER_MEMBER`].
const CAPACITY_PROVIDER_STRATEGY_MEMBER: &str = "capacityProviderStrategy";
/// See [`CLUSTER_MEMBER`].
const ENABLE_ECS_MANAGED_TAGS_MEMBER: &str = "enableECSManagedTags";
/// See [`CLUSTER_MEMBER`].
const ENABLE_EXECUTE_COMMAND_MEMBER: &str = "enableExecuteCommand";
/// See [`CLUSTER_MEMBER`].
const PLACEMENT_CONSTRAINTS_MEMBER: &str = "placementConstraints";
/// See [`CLUSTER_MEMBER`].
const PLACEMENT_STRATEGY_MEMBER: &str = "placementStrategy";
/// See [`CLUSTER_MEMBER`].
const PROPAGATE_TAGS_MEMBER: &str = "propagateTags";
/// See [`CLUSTER_MEMBER`].
const REFERENCE_ID_MEMBER: &str = "referenceId";
/// See [`CLUSTER_MEMBER`].
const TAGS_MEMBER: &str = "tags";
/// See [`CLUSTER_MEMBER`].
const OVERRIDES_MEMBER: &str = "overrides";

/// The members of the nested shapes a run's own members carry, in the same model's
/// spelling: the network an `awsvpc` task joins (`NetworkConfiguration`,
/// `AwsVpcConfiguration`), one item of a capacity-provider strategy
/// (`CapacityProviderStrategyItem`), one placement constraint (`PlacementConstraint`) and
/// one placement strategy (`PlacementStrategy`).
const AWSVPC_CONFIGURATION_MEMBER: &str = "awsvpcConfiguration";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const SUBNETS_MEMBER: &str = "subnets";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const SECURITY_GROUPS_MEMBER: &str = "securityGroups";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const ASSIGN_PUBLIC_IP_MEMBER: &str = "assignPublicIp";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const CAPACITY_PROVIDER_MEMBER: &str = "capacityProvider";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const WEIGHT_MEMBER: &str = "weight";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const BASE_MEMBER: &str = "base";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const TYPE_MEMBER: &str = "type";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const EXPRESSION_MEMBER: &str = "expression";
/// See [`AWSVPC_CONFIGURATION_MEMBER`].
const FIELD_MEMBER: &str = "field";

/// The members one `Tag` of the run names: "one part of a key-value pair that make up a
/// tag" and "the optional part of a key-value pair that make up a tag"
/// (`smithy_query(query="shape", shape="com.amazonaws.ecs#Tag")` on the model named
/// above) — which is also how a tag is named where `EcsParameters$Tags` writes one out
/// ([`tags`]).
const TAG_KEY_MEMBER: &str = "key";
/// See [`TAG_KEY_MEMBER`].
const TAG_VALUE_MEMBER: &str = "value";

/// The members `TaskOverride` models (`smithy_query(query="shape",
/// shape="com.amazonaws.ecs#TaskOverride")` on the model named above), which are the
/// members a schedule's `Input` is read as.
///
/// A document that names none of them overrides nothing: the text is a CALLER's, so what
/// is carried over is what that shape models and a member it does not model is left where
/// it was written rather than sent to an operation that does not take it.
const TASK_OVERRIDE_MEMBERS: [&str; 7] = [
    "containerOverrides",
    "cpu",
    "ephemeralStorage",
    "executionRoleArn",
    "inferenceAcceleratorOverrides",
    "memory",
    "taskRoleArn",
];

/// The members of `RunTask`'s own ANSWER this reads: "a full description of the tasks
/// that were run" and "any failures associated with the call", each failure's `reason`
/// ("the reason for the failure") and `detail` ("the details of the failure").
const TASKS_MEMBER: &str = "tasks";
/// See [`TASKS_MEMBER`].
const FAILURES_MEMBER: &str = "failures";
/// See [`TASKS_MEMBER`].
const REASON_MEMBER: &str = "reason";
/// See [`TASKS_MEMBER`].
const DETAIL_MEMBER: &str = "detail";

/// Whether `parsed` names an ECS CLUSTER, which is the resource a templated ECS target
/// addresses.
///
/// A cluster's ARN names the cluster directly (`cluster/<name>`): an ARN of this service
/// naming another of its resources — a task, a service, a task definition — names no
/// target this module runs a task for, so a schedule pointed at one invokes nothing rather
/// than being run against a cluster read out of it.
pub(crate) fn names_cluster(parsed: &::service_common::arn::Arn<'_>) -> bool {
    if parsed.vendor != ECS_ARN_NAMESPACE || parsed.resource_type() != CLUSTER_RESOURCE_TYPE {
        return false;
    }
    parsed
        .resource
        .strip_prefix(CLUSTER_RESOURCE_TYPE)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|name| !name.is_empty() && !name.contains(['/', ':']))
}

/// The resource the `ecs:RunTask` this invocation performs is performed ON: the TASK
/// DEFINITION the run names, which is the resource type Amazon ECS publishes for that
/// action — the cluster the task is placed in is carried as the condition key
/// [`CLUSTER_CONDITION_KEY`] instead, so a grant scoped to one cluster authorizes runs
/// into that cluster and no other.
///
/// A target carrying no `EcsParameters` names no task definition, so there is no run to
/// decide and the target's own ARN is all the access request can be about.
pub(crate) fn run_task_resource(target: &Target) -> &str {
    target
        .ecs_parameters
        .as_ref()
        .map_or(target.arn.as_str(), |parameters| {
            parameters.task_definition_arn.as_str()
        })
}

/// The `RunTask` request one occurrence of this target makes, or `None` for a target
/// carrying no `EcsParameters` — which names no task to run.
///
/// The ONE statement of that request: the attempt is made with it ([`run_task`]) and an
/// attempt that failed is dead-lettered as it ([`super::invocation`]), so the document a
/// client resubmits to replay the invocation is the request the invocation was made with.
/// Every member the target states is carried, and a member it leaves out is left absent
/// rather than filled in here — Amazon ECS's own defaults are that operation's to apply.
pub(crate) fn run_task_request(target: &Target, payload: &str) -> Option<Value> {
    let parameters = target.ecs_parameters.as_ref()?;
    let mut request = Map::new();
    request.insert(CLUSTER_MEMBER.to_string(), text(&target.arn));
    request.insert(
        TASK_DEFINITION_MEMBER.to_string(),
        text(&parameters.task_definition_arn),
    );
    request.insert(
        COUNT_MEMBER.to_string(),
        Value::from(
            parameters
                .task_count
                .map_or(DEFAULT_TASK_COUNT, i64::from),
        ),
    );
    for (member, value) in [
        (LAUNCH_TYPE_MEMBER, parameters.launch_type.as_deref()),
        (PLATFORM_VERSION_MEMBER, parameters.platform_version.as_deref()),
        (GROUP_MEMBER, parameters.group.as_deref()),
        (PROPAGATE_TAGS_MEMBER, parameters.propagate_tags.as_deref()),
        (REFERENCE_ID_MEMBER, parameters.reference_id.as_deref()),
    ] {
        if let Some(value) = value {
            request.insert(member.to_string(), text(value));
        }
    }
    for (member, stated) in [
        (
            ENABLE_ECS_MANAGED_TAGS_MEMBER,
            parameters.enable_ecs_managed_tags,
        ),
        (
            ENABLE_EXECUTE_COMMAND_MEMBER,
            parameters.enable_execute_command,
        ),
    ] {
        if let Some(stated) = stated {
            request.insert(member.to_string(), Value::Bool(stated));
        }
    }
    if let Some(network) = network_configuration(parameters) {
        request.insert(NETWORK_CONFIGURATION_MEMBER.to_string(), network);
    }
    // A list is carried only where the target named one: an empty list is not the same
    // request as none — "if a `capacityProviderStrategy` is specified, the `launchType`
    // parameter must be omitted" — so a target naming no list leaves the member absent.
    for (member, values) in [
        (
            CAPACITY_PROVIDER_STRATEGY_MEMBER,
            capacity_provider_strategy(parameters),
        ),
        (
            PLACEMENT_CONSTRAINTS_MEMBER,
            placement_constraints(parameters),
        ),
        (PLACEMENT_STRATEGY_MEMBER, placement_strategy(parameters)),
        (TAGS_MEMBER, tags(parameters)),
    ] {
        if !values.is_empty() {
            request.insert(member.to_string(), Value::Array(values));
        }
    }
    if let Some(overrides) = task_override(target, payload) {
        request.insert(OVERRIDES_MEMBER.to_string(), overrides);
    }
    Some(Value::Object(request))
}

/// Run the task this target describes, and answer what the call came to.
pub(crate) async fn run_task(
    callback: &::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    target: &Target,
    payload: &str,
) -> Attempt {
    let Some(request) = run_task_request(target, payload) else {
        return Attempt::NotAttempted(
            "the ECS target states no EcsParameters, so it names no task to run".to_string(),
        );
    };
    let call = match integration::aws_sdk_call(ECS_SDK_SERVICE, RUN_TASK_OPERATION) {
        Ok(call) => call,
        Err(why) => return Attempt::NotAttempted(why),
    };
    let answered = match integration::call_answered(callback, region, &call, &request).await {
        Ok(answered) => answered,
        // The call was made and nothing came back: that establishes nothing about the
        // request, so it is reported as a failure another attempt could still come to
        // something else for.
        Err(why) => return Attempt::Failed(unanswered(&why)),
    };
    if ::service_common::in_process_refusal::is_transport_refusal(answered.payload()) {
        return Attempt::NotAttempted(
            "no service of this emulator served the task run this ECS target names".to_string(),
        );
    }
    if answered.status() >= FIRST_ERROR_STATUS {
        return Attempt::Failed(failure_of_answer(
            answered.status(),
            answered.error_type(),
            answered.payload(),
        ));
    }
    placed(answered.payload())
}

/// What an ACCEPTED `RunTask` means for the occurrence: a call that placed at least one
/// task delivered it, and one that placed none placed nothing.
///
/// A call that placed nothing is a FAILED invocation carrying what Amazon ECS said about
/// it — `Failure$reason` is "the reason for the failure" and `Failure$detail` "the details
/// of the failure" — so it is retried, dead-lettered and counted like any other delivery
/// the target did not accept. A placement that service declined is a decision about the
/// request rather than a transient fault, so no further attempt is made for it; an answer
/// naming no reason at all carries [`UNREADABLE_FAILURE_CODE`], the code this service
/// reports a failure it could not read the class of under.
fn placed(payload: &[u8]) -> Attempt {
    let answered: Option<Value> = ::serde_json::from_slice(payload).ok();
    let member = |name: &str| {
        answered
            .as_ref()
            .and_then(|answered| answered.get(name))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    if !member(TASKS_MEMBER).is_empty() {
        return Attempt::Delivered;
    }
    let failures = member(FAILURES_MEMBER);
    let stated = |failure: &Value, name: &str| {
        failure
            .get(name)
            .and_then(Value::as_str)
            .filter(|stated| !stated.is_empty())
            .map(ToString::to_string)
    };
    let reported: Vec<String> = failures
        .iter()
        .filter_map(|failure| {
            match (
                stated(failure, REASON_MEMBER),
                stated(failure, DETAIL_MEMBER),
            ) {
                (Some(reason), Some(detail)) => Some(format!("{reason}: {detail}")),
                (Some(reason), None) => Some(reason),
                (None, Some(detail)) => Some(detail),
                (None, None) => None,
            }
        })
        .collect();
    let code = failures
        .first()
        .and_then(|failure| stated(failure, REASON_MEMBER))
        .unwrap_or_else(|| UNREADABLE_FAILURE_CODE.to_string());
    let message = if reported.is_empty() {
        "Amazon ECS placed no task for this run.".to_string()
    } else {
        format!(
            "Amazon ECS placed no task for this run: {}",
            reported.join("; ")
        )
    };
    Attempt::Failed(failure_of_entry(&code, &message, false))
}

/// The network an `awsvpc` task of this run joins, as `RunTask` takes it:
/// `EcsParameters$NetworkConfiguration` is "the network configuration for an ECS task",
/// and `None` for a target that named none.
fn network_configuration(parameters: &EcsParameters) -> Option<Value> {
    let vpc = parameters
        .network_configuration
        .as_ref()?
        .awsvpc_configuration
        .as_ref()?;
    let mut configuration = Map::new();
    configuration.insert(
        SUBNETS_MEMBER.to_string(),
        Value::Array(vpc.subnets.iter().map(|subnet| text(subnet)).collect()),
    );
    if let Some(groups) = vpc.security_groups.as_ref() {
        configuration.insert(
            SECURITY_GROUPS_MEMBER.to_string(),
            Value::Array(groups.iter().map(|group| text(group)).collect()),
        );
    }
    if let Some(public_ip) = vpc.assign_public_ip.as_deref() {
        configuration.insert(ASSIGN_PUBLIC_IP_MEMBER.to_string(), text(public_ip));
    }
    let mut network = Map::new();
    network.insert(
        AWSVPC_CONFIGURATION_MEMBER.to_string(),
        Value::Object(configuration),
    );
    Some(Value::Object(network))
}

/// The run's `capacityProviderStrategy`, one item per item the target states.
fn capacity_provider_strategy(parameters: &EcsParameters) -> Vec<Value> {
    parameters
        .capacity_provider_strategy
        .iter()
        .flatten()
        .map(|item| {
            let mut stated = Map::new();
            stated.insert(
                CAPACITY_PROVIDER_MEMBER.to_string(),
                text(&item.capacity_provider),
            );
            stated.insert(WEIGHT_MEMBER.to_string(), Value::from(i64::from(item.weight)));
            stated.insert(BASE_MEMBER.to_string(), Value::from(i64::from(item.base)));
            Value::Object(stated)
        })
        .collect()
}

/// The run's `placementConstraints`, one per constraint the target states.
fn placement_constraints(parameters: &EcsParameters) -> Vec<Value> {
    parameters
        .placement_constraints
        .iter()
        .flatten()
        .map(|constraint| {
            object(&[
                (TYPE_MEMBER, constraint.r#type.as_deref()),
                (EXPRESSION_MEMBER, constraint.expression.as_deref()),
            ])
        })
        .collect()
}

/// The run's `placementStrategy`, one per rule the target states.
fn placement_strategy(parameters: &EcsParameters) -> Vec<Value> {
    parameters
        .placement_strategy
        .iter()
        .flatten()
        .map(|strategy| {
            object(&[
                (TYPE_MEMBER, strategy.r#type.as_deref()),
                (FIELD_MEMBER, strategy.field.as_deref()),
            ])
        })
        .collect()
}

/// The run's `tags`, one per tag the target states.
///
/// `EcsParameters$Tags` is a list of string-to-string MAPS, each of which describes one
/// tag — "the metadata that you apply to the task … Each tag consists of a key and an
/// optional value, both of which you define" — while `RunTask$tags` takes each tag as a
/// `Tag` naming its `key` and its `value`. The map is free-form, so a client writes a tag
/// in either of the two ways that description admits, and both are read as the one tag
/// they describe:
///
/// * a map NAMING those two members ([`TAG_KEY_MEMBER`], [`TAG_VALUE_MEMBER`], compared
///   without regard to case, as the pair is written in both the ECS and the
///   CloudFormation spelling) describes the tag by them;
/// * any other map is the pair ITSELF, each entry a tag whose key is the entry's name and
///   whose value is the entry's value — which is what a map of tags is.
///
/// A map carrying several pairs therefore states several tags, read in key order so one
/// written map is always one request.
fn tags(parameters: &EcsParameters) -> Vec<Value> {
    parameters
        .tags
        .iter()
        .flatten()
        .flat_map(|written| {
            let named = |name: &str| {
                written
                    .iter()
                    .find(|(entry, _)| entry.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.as_str())
            };
            let names_the_pair = written.keys().all(|entry| {
                entry.eq_ignore_ascii_case(TAG_KEY_MEMBER)
                    || entry.eq_ignore_ascii_case(TAG_VALUE_MEMBER)
            });
            if let (true, Some(key)) = (names_the_pair, named(TAG_KEY_MEMBER)) {
                return vec![tag_document(key, named(TAG_VALUE_MEMBER))];
            }
            let mut pairs: Vec<(&String, &String)> = written.iter().collect();
            pairs.sort_by_key(|(key, _)| *key);
            pairs
                .into_iter()
                .map(|(key, value)| tag_document(key, Some(value.as_str())))
                .collect()
        })
        .collect()
}

/// One `Tag` of the run: its `key`, and its `value` where the target stated one — the
/// member being "the optional part of a key-value pair that make up a tag".
fn tag_document(key: &str, value: Option<&str>) -> Value {
    let mut stated = Map::new();
    stated.insert(TAG_KEY_MEMBER.to_string(), text(key));
    if let Some(value) = value {
        stated.insert(TAG_VALUE_MEMBER.to_string(), text(value));
    }
    Value::Object(stated)
}

/// The `TaskOverride` the schedule's payload carries, or `None` when the target states no
/// `Input` of its own or the text names no member that shape models.
///
/// The text is a CALLER's, so every member it names is carried as `TaskOverride` models it
/// ([`TASK_OVERRIDE_MEMBERS`]) and a member that shape does not model is left out of the
/// request rather than sent to an operation that does not take it. A required member of a
/// nested shape the document leaves out travels as it stands rather than being invented:
/// what such a document earns is Amazon ECS's own answer about it, which is what the
/// invocation then reports.
fn task_override(target: &Target, payload: &str) -> Option<Value> {
    target
        .input
        .as_deref()
        .filter(|input| !input.is_empty())?;
    let document: Value = ::serde_json::from_str(payload).ok()?;
    let written = document.as_object()?;
    let mut overrides = Map::new();
    for member in TASK_OVERRIDE_MEMBERS {
        if let Some(value) = written.get(member) {
            overrides.insert(member.to_string(), value.clone());
        }
    }
    (!overrides.is_empty()).then_some(Value::Object(overrides))
}

/// One member as the document carries it: text.
fn text(value: &str) -> Value {
    Value::String(value.to_string())
}

/// An object carrying each of `members` the target states, and nothing for the ones it
/// leaves out.
fn object(members: &[(&str, Option<&str>)]) -> Value {
    let mut stated = Map::new();
    for (member, value) in members {
        if let Some(value) = value {
            stated.insert((*member).to_string(), text(value));
        }
    }
    Value::Object(stated)
}

#[cfg(test)]
mod tests {
    //! The request this target's invocation is made with, and the reading of the answer
    //! it comes back to, over a SET of targets rather than one recorded schedule. The
    //! run itself is driven through real requests, against the cluster a client then
    //! reads the tasks of, in `tests/all/ecs_target_invocation.rs`.

    use super::*;
    use crate::ops::types::{
        AwsVpcConfiguration, CapacityProviderStrategyItem, NetworkConfiguration,
        PlacementConstraint, PlacementStrategy,
    };

    /// The cluster every target below names.
    const CLUSTER: &str = "arn:aws:ecs:eu-west-2:000000000000:cluster/batch";

    /// The revision every target below runs.
    const TASK_DEFINITION: &str = "arn:aws:ecs:eu-west-2:000000000000:task-definition/reports:3";

    /// A target naming the cluster, running `parameters`, with `input` as its `Input`.
    fn ecs_target(parameters: EcsParameters, input: Option<&str>) -> Target {
        Target {
            arn: CLUSTER.to_string(),
            role_arn: "arn:aws:iam::000000000000:role/scheduler".to_string(),
            input: input.map(ToString::to_string),
            ecs_parameters: Some(parameters),
            ..Target::default()
        }
    }

    /// The parameter block every row starts from: the one member the model requires.
    fn parameters() -> EcsParameters {
        EcsParameters {
            task_definition_arn: TASK_DEFINITION.to_string(),
            ..EcsParameters::default()
        }
    }

    /// RULE: an ARN names a templated ECS target only when it names a CLUSTER of that
    /// service directly. The rows differ along the vendor, along the resource type and
    /// along the shape of the resource.
    #[test]
    fn a_templated_ecs_target_is_one_whose_arn_names_a_cluster() {
        // (case, the target ARN, whether it names a cluster)
        let rows: [(&str, &str, bool); 6] = [
            ("a cluster", CLUSTER, true),
            (
                "a task of a cluster",
                "arn:aws:ecs:eu-west-2:000000000000:task/batch/0123456789abcdef",
                false,
            ),
            (
                "a service of a cluster",
                "arn:aws:ecs:eu-west-2:000000000000:service/batch/reports",
                false,
            ),
            (
                "a task definition",
                "arn:aws:ecs:eu-west-2:000000000000:task-definition/reports:3",
                false,
            ),
            (
                "a queue of another service",
                "arn:aws:sqs:eu-west-2:000000000000:orders",
                false,
            ),
            (
                "a cluster with no name",
                "arn:aws:ecs:eu-west-2:000000000000:cluster/",
                false,
            ),
        ];
        for (case, arn, expected) in rows {
            let parsed = ::service_common::arn::parse(arn)
                .unwrap_or_else(|| panic!("case {case:?}: {arn} is a well-formed ARN"));
            let names = names_cluster(&parsed);
            assert_eq!(
                names, expected,
                "case {case:?}: expected names_cluster={expected}, got {names}"
            );
        }
    }

    /// One row of the request table: the case, the parameter block it states, and the
    /// members the request then carries beyond the three every run carries.
    type MemberRow = (&'static str, EcsParameters, Vec<(&'static str, Value)>);

    /// One row of the tag table: the case, the `Tags` list as pairs per map, and the
    /// tags the run then carries.
    type TagRow = (&'static str, Vec<Vec<(&'static str, &'static str)>>, Value);

    /// RULE: the run is the target's whole parameter block — every member it states
    /// carried under the spelling `RunTask` models it, every member it omits absent — in
    /// the cluster the ARN names, running the revision the block names.
    ///
    /// The rows differ along which members the block states: the bare block, one with
    /// every scalar member, one carrying the network an `awsvpc` task joins, and one
    /// carrying each of the lists.
    #[test]
    fn the_run_carries_every_member_the_parameters_state() {
        // (case, the parameters, the members the request carries beyond the three
        // every run carries)
        let rows: [MemberRow; 4] = [
            ("the bare block", parameters(), Vec::new()),
            (
                "every scalar member stated",
                EcsParameters {
                    task_count: Some(4),
                    launch_type: Some("FARGATE".to_string()),
                    platform_version: Some("1.4.0".to_string()),
                    group: Some("reports".to_string()),
                    propagate_tags: Some("TASK_DEFINITION".to_string()),
                    reference_id: Some("nightly".to_string()),
                    enable_ecs_managed_tags: Some(true),
                    enable_execute_command: Some(false),
                    ..parameters()
                },
                vec![
                    ("count", Value::from(4)),
                    ("launchType", Value::from("FARGATE")),
                    ("platformVersion", Value::from("1.4.0")),
                    ("group", Value::from("reports")),
                    ("propagateTags", Value::from("TASK_DEFINITION")),
                    ("referenceId", Value::from("nightly")),
                    ("enableECSManagedTags", Value::from(true)),
                    ("enableExecuteCommand", Value::from(false)),
                ],
            ),
            (
                "the network an awsvpc task joins",
                EcsParameters {
                    network_configuration: Some(NetworkConfiguration {
                        awsvpc_configuration: Some(AwsVpcConfiguration {
                            subnets: vec!["subnet-0a1b".to_string(), "subnet-2c3d".to_string()],
                            security_groups: Some(vec!["sg-0a1b".to_string()]),
                            assign_public_ip: Some("ENABLED".to_string()),
                        }),
                    }),
                    ..parameters()
                },
                vec![(
                    "networkConfiguration",
                    ::serde_json::json!({
                        "awsvpcConfiguration": {
                            "subnets": ["subnet-0a1b", "subnet-2c3d"],
                            "securityGroups": ["sg-0a1b"],
                            "assignPublicIp": "ENABLED",
                        }
                    }),
                )],
            ),
            (
                "each list the block carries",
                EcsParameters {
                    capacity_provider_strategy: Some(vec![CapacityProviderStrategyItem {
                        capacity_provider: "FARGATE_SPOT".to_string(),
                        weight: 2,
                        base: 1,
                    }]),
                    placement_constraints: Some(vec![PlacementConstraint {
                        r#type: Some("memberOf".to_string()),
                        expression: Some("attribute:ecs.os-type == linux".to_string()),
                    }]),
                    placement_strategy: Some(vec![PlacementStrategy {
                        r#type: Some("spread".to_string()),
                        field: Some("attribute:ecs.availability-zone".to_string()),
                    }]),
                    tags: Some(vec![[
                        ("key".to_string(), "owner".to_string()),
                        ("value".to_string(), "batch".to_string()),
                    ]
                    .into_iter()
                    .collect()]),
                    ..parameters()
                },
                vec![
                    (
                        "capacityProviderStrategy",
                        ::serde_json::json!([{
                            "capacityProvider": "FARGATE_SPOT",
                            "weight": 2,
                            "base": 1,
                        }]),
                    ),
                    (
                        "placementConstraints",
                        ::serde_json::json!([{
                            "type": "memberOf",
                            "expression": "attribute:ecs.os-type == linux",
                        }]),
                    ),
                    (
                        "placementStrategy",
                        ::serde_json::json!([{
                            "type": "spread",
                            "field": "attribute:ecs.availability-zone",
                        }]),
                    ),
                    (
                        "tags",
                        ::serde_json::json!([{ "key": "owner", "value": "batch" }]),
                    ),
                ],
            ),
        ];

        for (case, parameters, carried) in rows {
            let target = ecs_target(parameters, None);
            let request = run_task_request(&target, "{}")
                .unwrap_or_else(|| panic!("case {case:?}: the target names a task to run"));
            for (member, expected) in [
                ("cluster", Value::from(CLUSTER)),
                ("taskDefinition", Value::from(TASK_DEFINITION)),
            ] {
                let read = request.get(member).cloned();
                assert_eq!(
                    read,
                    Some(expected.clone()),
                    "case {case:?}: expected {member} to be {expected}, got {read:?}"
                );
            }
            for (member, expected) in &carried {
                let read = request.get(*member).cloned();
                assert_eq!(
                    read.as_ref(),
                    Some(expected),
                    "case {case:?}: expected {member} to be {expected}, got {read:?}"
                );
            }
            // Every member the block does NOT state is absent from the request.
            let stated: Vec<&str> = carried.iter().map(|(member, _)| *member).collect();
            for member in [
                "launchType",
                "networkConfiguration",
                "platformVersion",
                "group",
                "capacityProviderStrategy",
                "placementConstraints",
                "placementStrategy",
                "propagateTags",
                "referenceId",
                "tags",
                "overrides",
            ] {
                if stated.contains(&member) {
                    continue;
                }
                let read = request.get(member);
                assert!(
                    read.is_none(),
                    "case {case:?}: expected {member} to be absent, got {read:?}"
                );
            }
            // A block stating no count runs the one task its own default states.
            if !stated.contains(&"count") {
                let read = request.get("count").cloned();
                assert_eq!(
                    read,
                    Some(Value::from(DEFAULT_TASK_COUNT)),
                    "case {case:?}: expected the default task count, got {read:?}"
                );
            }
        }
    }

    /// RULE: each map of `EcsParameters$Tags` describes ONE tag of the run, whether it
    /// NAMES the pair's two members or IS the pair itself.
    ///
    /// The rows differ along the form the map is written in (the pair named, the same
    /// named in the other case, the pair itself), along how many pairs one map carries,
    /// along how many maps the list carries, and along whether a value is stated at all.
    #[test]
    fn each_tag_map_is_read_as_the_tag_it_describes() {
        // (case, the `Tags` list, the tags the run carries)
        let rows: [TagRow; 7] = [
            ("no tags at all", Vec::new(), Value::Null),
            (
                "a map naming the pair's two members",
                vec![vec![("key", "owner"), ("value", "batch")]],
                ::serde_json::json!([{ "key": "owner", "value": "batch" }]),
            ),
            (
                "the same pair named in the other case",
                vec![vec![("Key", "owner"), ("Value", "batch")]],
                ::serde_json::json!([{ "key": "owner", "value": "batch" }]),
            ),
            (
                "a map that is the pair itself",
                vec![vec![("owner", "batch")]],
                ::serde_json::json!([{ "key": "owner", "value": "batch" }]),
            ),
            (
                "a map naming a key and no value",
                vec![vec![("key", "owner")]],
                ::serde_json::json!([{ "key": "owner" }]),
            ),
            (
                "one map carrying two pairs",
                vec![vec![("owner", "batch"), ("stage", "night")]],
                ::serde_json::json!([
                    { "key": "owner", "value": "batch" },
                    { "key": "stage", "value": "night" },
                ]),
            ),
            (
                "two maps, each one pair",
                vec![vec![("owner", "batch")], vec![("stage", "night")]],
                ::serde_json::json!([
                    { "key": "owner", "value": "batch" },
                    { "key": "stage", "value": "night" },
                ]),
            ),
        ];

        for (case, written, expected) in rows {
            let stated: Vec<::std::collections::HashMap<String, String>> = written
                .iter()
                .map(|pairs| {
                    pairs
                        .iter()
                        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                        .collect()
                })
                .collect();
            let target = ecs_target(
                EcsParameters {
                    tags: (!stated.is_empty()).then_some(stated),
                    ..parameters()
                },
                None,
            );
            let request = run_task_request(&target, "{}")
                .unwrap_or_else(|| panic!("case {case:?}: the target names a task to run"));
            let read = request.get("tags").cloned().unwrap_or(Value::Null);
            assert_eq!(
                read, expected,
                "case {case:?}: expected the run to carry {expected}, got {read}"
            );
        }
    }

    /// RULE: a target's `Input` is the run's `overrides`, read as the members
    /// `TaskOverride` models; a target stating none overrides nothing, and text naming no
    /// member of that shape overrides nothing either.    ///
    /// The rows differ along whether an `Input` is stated, along the members the document
    /// names, and along whether the text is a JSON object at all.
    #[test]
    fn the_input_is_read_as_the_runs_overrides() {
        // (case, the Input, the overrides the run carries)
        let rows: [(&str, Option<&str>, Option<Value>); 6] = [
            ("no Input at all", None, None),
            (
                "container overrides",
                Some(r#"{"containerOverrides":[{"name":"reports","command":["run"]}]}"#),
                Some(::serde_json::json!({
                    "containerOverrides": [{ "name": "reports", "command": ["run"] }]
                })),
            ),
            (
                "the task's own roles and sizes",
                Some(
                    r#"{"cpu":"512","memory":"1024","taskRoleArn":"arn:aws:iam::000000000000:role/t"}"#,
                ),
                Some(::serde_json::json!({
                    "cpu": "512",
                    "memory": "1024",
                    "taskRoleArn": "arn:aws:iam::000000000000:role/t",
                })),
            ),
            (
                "a document carrying a member the shape does not model",
                Some(r#"{"cpu":"512","marker":"one"}"#),
                Some(::serde_json::json!({ "cpu": "512" })),
            ),
            (
                "a document naming no member of the shape",
                Some(r#"{"marker":"one"}"#),
                None,
            ),
            ("text that is no JSON object", Some("run the reports"), None),
        ];

        for (case, input, expected) in rows {
            let target = ecs_target(parameters(), input);
            // The payload a target with no `Input` is handed is the default document,
            // exactly as the invocation renders it.
            let payload = input.unwrap_or("{}");
            let request = run_task_request(&target, payload)
                .unwrap_or_else(|| panic!("case {case:?}: the target names a task to run"));
            let read = request.get("overrides").cloned();
            assert_eq!(
                read, expected,
                "case {case:?}: expected overrides {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: a run that placed at least one task delivered the occurrence, and one that
    /// placed none is a failure carrying what Amazon ECS said about it.
    ///
    /// The rows differ along whether a task was placed, along whether a failure states a
    /// reason, a detail or both, and along how many failures the answer carries.
    #[test]
    fn a_run_that_placed_no_task_delivered_nothing() {
        // (case, the answer, the failure's code and whether the attempt delivered)
        let rows: [(&str, Value, Option<&str>); 6] = [
            (
                "one task placed",
                ::serde_json::json!({ "tasks": [{ "taskArn": "arn:aws:ecs:eu-west-2:000000000000:task/batch/0" }], "failures": [] }),
                None,
            ),
            (
                "two tasks placed",
                ::serde_json::json!({ "tasks": [{ "taskArn": "a" }, { "taskArn": "b" }] }),
                None,
            ),
            (
                "none placed, a reason and a detail stated",
                ::serde_json::json!({
                    "tasks": [],
                    "failures": [{ "arn": "arn:aws:ecs:eu-west-2:000000000000:container-instance/batch/0", "reason": "RESOURCE:MEMORY", "detail": "no instance has the memory" }],
                }),
                Some("RESOURCE:MEMORY"),
            ),
            (
                "none placed, a reason alone",
                ::serde_json::json!({ "tasks": [], "failures": [{ "reason": "AGENT" }] }),
                Some("AGENT"),
            ),
            (
                "none placed, nothing stated about it",
                ::serde_json::json!({ "tasks": [], "failures": [] }),
                Some(UNREADABLE_FAILURE_CODE),
            ),
            (
                "none placed, two failures reported",
                ::serde_json::json!({
                    "tasks": [],
                    "failures": [{ "reason": "RESOURCE:CPU" }, { "detail": "and one more" }],
                }),
                Some("RESOURCE:CPU"),
            ),
        ];

        for (case, answer, expected) in rows {
            let attempt = placed(answer.to_string().as_bytes());
            match (&attempt, expected) {
                (Attempt::Delivered, None) => {}
                (Attempt::Failed(failure), Some(code)) => {
                    assert_eq!(
                        failure.code, code,
                        "case {case:?}: expected the code {code}, got {attempt:?}"
                    );
                    assert!(
                        !failure.retryable,
                        "case {case:?}: a placement the service declined is not retried, got \
                         {attempt:?}"
                    );
                    assert!(
                        failure.message.contains("placed no task"),
                        "case {case:?}: expected the failure to say no task was placed, got \
                         {attempt:?}"
                    );
                }
                _ => panic!("case {case:?}: expected delivered={}, got {attempt:?}", expected.is_none()),
            }
        }
    }

    /// RULE: the `ecs:RunTask` the invocation performs is performed on the TASK
    /// DEFINITION the run names; a target naming no task to run has only its own ARN.
    #[test]
    fn the_run_is_authorized_over_the_task_definition() {
        let running = ecs_target(parameters(), None);
        let read = run_task_resource(&running);
        assert_eq!(
            read, TASK_DEFINITION,
            "case \"a target naming a task to run\": expected the task definition, got {read}"
        );
        let bare = Target {
            arn: CLUSTER.to_string(),
            role_arn: "arn:aws:iam::000000000000:role/scheduler".to_string(),
            ..Target::default()
        };
        let read = run_task_resource(&bare);
        assert_eq!(
            read, CLUSTER,
            "case \"a target naming no task to run\": expected the target's own ARN, got {read}"
        );
    }
}
