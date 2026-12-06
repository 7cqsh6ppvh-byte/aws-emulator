// SPDX-License-Identifier: CC0-1.0

//! Which PARAMETER BLOCK of a rule's target applies to which kind of resource, and the
//! refusal a target carrying one that cannot apply to its own earns.
//!
//! RULE: each optional parameter block of `Target` configures a delivery to ONE class of
//! resource — the class its own documentation names — so a target whose `Arn` addresses a
//! resource of any other class names a block no delivery to it could ever use, and the whole
//! request is refused rather than stored. `Target$Arn` is what selects the applicable block:
//! `EcsParameters`, `HttpParameters`, `RunCommandParameters` and the rest are separate
//! optional members of `Target` (`smithy_query(query="shape", shape="Target")`), and nothing
//! in the model ties one to the ARN beside it, so the pairing is stated here.
//!
//! The refusal is worded per BLOCK ([`UnusableBlockWording`]): one names the `Target` member
//! in the plural, one names it in the singular, and the shard-assignment parameters name
//! themselves in prose. A block this API is not recorded refusing takes the form the others
//! share.
//!
//! The check is decided ahead of the framework's constraint walk (`crate::service`, which
//! serves this operation behind it) and after every constraint that walk applies to the
//! target's own members, which is the order the recordings place it in: a request carrying an
//! inapplicable block is answered for the BLOCK once nothing else about its members is owed.
//!
//! The mirror image of this rule is the block a class can only be delivered to WITH
//! (`super::request_validation`'s `missing_parameter_block`, which answers
//! `Parameter(s) <member> must be specified for target: <id>.`): that one is about a target
//! that named no block, this one about a target that named a block for another class.
//!
//! What a target's ARN NAMES is settled before either: an ARN that addresses nothing a rule
//! could invoke is refused as the ARN it is not, because the class a block would be judged
//! against is not established at all ([`unsupported_block_violation`] leaves that refusal
//! where it is stated).

use crate::ops::types::Target;

/// One optional PARAMETER BLOCK of `Target`: the member it sits at, how a target that can
/// have no use for it is refused, and the resource classes it configures a delivery to.
struct TargetParameterBlock {
    /// The `Target` member carrying the block, as a refusal names it — the shape's own
    /// member name, which is how this API spells a parameter in a message.
    member: &'static str,
    /// How the service WORDS the refusal of a target that can have no use for this block.
    unusable: UnusableBlockWording,
    /// Whether the target CARRIES that block.
    carried: fn(&Target) -> bool,
    /// The classes the block configures: the ARN's service namespace and, where that
    /// service's targets are addressed by a resource TYPE, the type a target of this class
    /// names (`None` where every target of that service is one of this class).
    configures: &'static [TargetResourceClass],
}

/// How the service words the refusal of a target carrying a block it can have no use for.
///
/// Reference data about the BLOCK, because this API words that refusal per block rather than
/// once for the rule: two of the three forms name the `Target` member the block sits at — in
/// the plural and in the singular — and one names its parameters in prose. Each is stated
/// below ([`unsupported_target_parameters`], [`parameters_not_valid_for_the_target`],
/// [`invalid_parameters_for_the_target`]).
enum UnusableBlockWording {
    /// `Parameter(s) <member> not supported for target: <id>.`
    NotSupportedForTheTarget,
    /// `Parameter <member> is not valid for target <id>.`
    NotValidForTheTarget,
    /// `<the parameters, in prose> for target <id> is invalid.`
    NamingTheParameters(&'static str),
}

/// One class of resource a parameter block can configure a delivery to: the service
/// namespace of the target's ARN, and the resource type within it (`None` for a service
/// whose every target is of one class, whose ARNs may carry no resource type at all — an
/// Amazon SQS queue's ARN is its name).
type TargetResourceClass = (&'static str, Option<&'static str>);

/// Every parameter block this model declares on `Target`, with the class each one
/// configures, read off the member documentation that names it
/// (`smithy_query(query="shape", shape="Target")`).
///
/// Only the blocks that configure a delivery to a CLASS are here. `Input`, `InputPath`,
/// `InputTransformer`, `DeadLetterConfig` and `RetryPolicy` are not: each is about the event
/// handed over or about what happens when a handover fails, which every class of target
/// shares, so none of them is a parameter a target can be the wrong kind of resource for.
const TARGET_PARAMETER_BLOCKS: [TargetParameterBlock; 9] = [
    // "The custom parameter you can use to control the shard assignment, when the target is
    // a Kinesis data stream" (`Target$KinesisParameters`). A data stream's ARN names the
    // stream: `stream/<name>`. The ONE block whose refusal names its parameters in prose
    // rather than the member they sit at.
    TargetParameterBlock {
        member: "KinesisParameters",
        unusable: UnusableBlockWording::NamingTheParameters("Kinesis Parameters"),
        carried: |target| target.kinesis_parameters.is_some(),
        configures: &[("kinesis", Some("stream"))],
    },
    // "Parameters used when you are using the rule to invoke Amazon EC2 Run Command"
    // (`Target$RunCommandParameters`). Such a target is addressed by the Systems Manager
    // DOCUMENT the command runs.
    TargetParameterBlock {
        member: "RunCommandParameters",
        unusable: UnusableBlockWording::NotValidForTheTarget,
        carried: |target| target.run_command_parameters.is_some(),
        configures: &[("ssm", Some("document"))],
    },
    // "Contains the Amazon ECS task definition and task count to be used, if the event
    // target is an Amazon ECS task" (`Target$EcsParameters`): the task runs on the CLUSTER
    // the target names.
    TargetParameterBlock {
        member: "EcsParameters",
        unusable: UnusableBlockWording::NotSupportedForTheTarget,
        carried: |target| target.ecs_parameters.is_some(),
        configures: &[(ECS_ARN_NAMESPACE, Some("cluster"))],
    },
    // "If the event target is an Batch job, this contains the job definition, job name, and
    // other parameters" (`Target$BatchParameters`): the job is submitted to the job QUEUE
    // the target names.
    TargetParameterBlock {
        member: "BatchParameters",
        unusable: UnusableBlockWording::NotSupportedForTheTarget,
        carried: |target| target.batch_parameters.is_some(),
        configures: &[("batch", Some("job-queue"))],
    },
    // "Contains the message group ID to use when the target is an Amazon SQS fair or FIFO
    // queue" (`Target$SqsParameters`). A queue's ARN names the queue directly, so the class
    // is the service alone.
    TargetParameterBlock {
        member: "SqsParameters",
        unusable: UnusableBlockWording::NotSupportedForTheTarget,
        carried: |target| target.sqs_parameters.is_some(),
        configures: &[(SQS_ARN_NAMESPACE, None)],
    },
    // "Contains the HTTP parameters to use when the target is a API Gateway endpoint or
    // EventBridge ApiDestination" (`Target$HttpParameters`) — the two classes this block
    // names: an API Gateway invocation ARN, which is of the `execute-api` service, and an
    // API destination of this service's own.
    TargetParameterBlock {
        member: "HttpParameters",
        unusable: UnusableBlockWording::NotSupportedForTheTarget,
        carried: |target| target.http_parameters.is_some(),
        configures: &[
            ("execute-api", None),
            (crate::state::ARN_NAMESPACE, Some("api-destination")),
        ],
    },
    // "These are custom parameters to be used when the target is a Amazon Redshift cluster
    // to invoke the Amazon Redshift Data API ExecuteStatement"
    // (`Target$RedshiftDataParameters`). The Data API runs a statement against a
    // provisioned cluster or against a serverless WORKGROUP, which is the same class of
    // target reached through the same API.
    TargetParameterBlock {
        member: "RedshiftDataParameters",
        unusable: UnusableBlockWording::NotSupportedForTheTarget,
        carried: |target| target.redshift_data_parameters.is_some(),
        configures: &[
            ("redshift", Some("cluster")),
            ("redshift-serverless", Some("workgroup")),
        ],
    },
    // "Contains the SageMaker AI Model Building Pipeline parameters to start execution of a
    // SageMaker AI Model Building Pipeline" (`Target$SageMakerPipelineParameters`): the
    // pipeline the execution is started on.
    TargetParameterBlock {
        member: "SageMakerPipelineParameters",
        unusable: UnusableBlockWording::NotSupportedForTheTarget,
        carried: |target| target.sage_maker_pipeline_parameters.is_some(),
        configures: &[("sagemaker", Some("pipeline"))],
    },
    // "Contains the GraphQL operation to be parsed and executed, if the event target is an
    // AppSync API" (`Target$AppSyncParameters`). An AppSync target's ARN names the API's
    // published endpoint or the API itself, so the class is the service alone.
    TargetParameterBlock {
        member: "AppSyncParameters",
        unusable: UnusableBlockWording::NotSupportedForTheTarget,
        carried: |target| target.app_sync_parameters.is_some(),
        configures: &[("appsync", None)],
    },
];

/// The ARN namespace of Amazon ECS, whose cluster an ECS task target names.
const ECS_ARN_NAMESPACE: &str = "ecs";

/// The ARN namespace of Amazon SQS, whose queue a queue target names.
const SQS_ARN_NAMESPACE: &str = "sqs";

impl TargetParameterBlock {
    /// Whether this block configures a delivery to the resource `arn` names.
    ///
    /// The class is read off the ARN through the one ARN parse
    /// (`service_common::arn`), so it is decided by the service namespace and the resource
    /// type the value states and never inferred from a name.
    fn configures_the(&self, arn: &::service_common::arn::Arn<'_>) -> bool {
        self.configures
            .iter()
            .any(|(vendor, resource_type)| {
                arn.vendor == *vendor
                    && resource_type.is_none_or(|named| arn.resource_type() == named)
            })
    }

    /// The refusal a target that can have no use for this block earns, as this service words
    /// it for THIS block ([`UnusableBlockWording`]).
    fn unusable_refusal(&self, target_id: &str) -> String {
        match self.unusable {
            UnusableBlockWording::NotSupportedForTheTarget => {
                unsupported_target_parameters(self.member, target_id)
            }
            UnusableBlockWording::NotValidForTheTarget => {
                parameters_not_valid_for_the_target(self.member, target_id)
            }
            UnusableBlockWording::NamingTheParameters(parameters) => {
                invalid_parameters_for_the_target(parameters, target_id)
            }
        }
    }
}

/// What the service states for a target carrying a parameter block no delivery to its own
/// resource could be made with: the `Target` member that carries the block, and the `Id` of
/// the target that carried it.
///
/// The sibling of the sentence a target that named no block at all earns
/// (`super::request_validation`'s `missing_target_parameters`, "Parameter(s) <member> must be
/// specified for target: <id>."): the two are the halves of one rule, so a caller is told
/// whether to ADD the block its target needs or to DROP the one its target has no use for.
fn unsupported_target_parameters(member: &str, target_id: &str) -> String {
    format!("Parameter(s) {member} not supported for target: {target_id}.")
}

/// What the service states for a target carrying a block whose refusal names the member in
/// the singular: the `Target` member, and the `Id` of the target that carried it.
///
/// The second of the three forms this API is recorded wording this one rule in — see
/// [`UnusableBlockWording`], and the table above for which block earns which.
fn parameters_not_valid_for_the_target(member: &str, target_id: &str) -> String {
    format!("Parameter {member} is not valid for target {target_id}.")
}

/// What the service states for a target carrying the ONE block whose refusal names its
/// parameters in prose: those parameters, and the `Id` of the target that carried them.
///
/// Why a second sentence exists at all: this API words the refusal per BLOCK, and the
/// recorded refusal of a target that can have no use for the shard-assignment parameters
/// names them as the caller's documentation names them rather than naming the member they sit
/// at. Which block earns which sentence is reference data on the table above.
fn invalid_parameters_for_the_target(parameters: &str, target_id: &str) -> String {
    format!("{parameters} for target {target_id} is invalid.")
}

/// Why `target` carries a parameter block that cannot apply to the resource its `Arn` names,
/// or `None` when every block it carries can.
///
/// The blocks are judged in the order this model declares them on `Target`, so one target
/// carrying two inapplicable blocks is refused for the same one every time.
///
/// A value that is no ARN at all names no class, so nothing is refused here for it: what is
/// wrong with such a target is the ARN, which is refused as the ARN it is not
/// (`super::target_arn_violation`). An ARN that names a resource its own service has no
/// target of is the same case — the class it would be judged against is not established, and
/// what the caller has to repair is the ARN rather than the block
/// (`super::request_validation::uninvocable_target_arn` states that refusal, which this
/// check therefore leaves to it).
#[must_use]
pub fn unsupported_block_violation(target: &Target) -> Option<String> {
    let arn = ::service_common::arn::parse(&target.arn)?;
    if super::request_validation::uninvocable_target_arn(&target.arn).is_some() {
        return None;
    }
    TARGET_PARAMETER_BLOCKS
        .iter()
        .find(|block| (block.carried)(target) && !block.configures_the(&arn))
        .map(|block| block.unusable_refusal(&target.id))
}

/// Why a `PutTargets` request names a target carrying a parameter block that cannot apply to
/// it, or `None` when none of its targets does.
///
/// Reported in the REQUEST's own order, and the request is refused as a WHOLE: a rule
/// carrying a target configured for another class of resource would report back a healthy
/// rule that delivers nothing.
#[must_use]
pub fn request_violation(targets: &[Target]) -> Option<String> {
    targets.iter().find_map(unsupported_block_violation)
}
