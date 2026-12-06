// SPDX-License-Identifier: CC0-1.0

//! HOOKS: the Hooks this account and Region has ACTIVATED, and what running one against a
//! stack operation — or against one resource of it — does.
//!
//! ## The rule this module implements
//!
//! A Hook is not part of the template being deployed: it is a record of the account and
//! Region, and CloudFormation consults it on every stack operation. A Hook that is ENABLED is
//! INVOKED at the invocation point its own filters target, against each target its
//! `TargetOperations` names — the stack OPERATION itself, or every resource action of it — for
//! a stack its stack filters admit, and the Hook's verdict decides what becomes of that
//! target: a Hook whose `FailureMode` is `FAIL` and whose handler refuses the target FAILS it,
//! so a resource vetoed at `PRE_PROVISION` is never created at all and an OPERATION vetoed
//! there provisions nothing, while a `WARN` Hook lets the operation continue.
//!
//! Both halves of each invocation are recorded on the event stream of what it judged — the
//! targeted resource's, or the stack's own for an invocation against the operation:
//! `HOOK_IN_PROGRESS` as the Hook is invoked and `HOOK_COMPLETE_SUCCEEDED` /
//! `HOOK_COMPLETE_FAILED` / `HOOK_FAILED` when it has answered, each `StackEvent` carrying
//! `HookType` (the Hook's own type name), `HookStatus`, `HookStatusReason` (what the handler
//! reported), `HookInvocationPoint`, `HookInvocationId` and `HookFailureMode`
//! ([`HookInvocation`] is those members). That is what tells a client — and an auditing or
//! compliance workflow reading `DescribeStackEvents` — WHICH Hook ran against what and why it
//! passed or failed.
//!
//! ## What is here, and what is not
//!
//! Here: the activated Hooks of a Region ([`ActivatedHook`], read off the stacks that
//! declared them), which resource action of which stack each one targets
//! ([`ActivatedHook::targets_stack`], [`ActivatedHook::targets_resource`],
//! [`ActivatedHook::targets_stack_operation`]), the invocation itself
//! ([`ran_before_create`] for a resource target, [`ran_before_stack`] for a stack-operation
//! one) and the event members it records.
//!
//! Each Hook's handler is really RUN, so the verdict this module acts on is the one that
//! handler produced:
//!
//! * an `AWS::CloudFormation::LambdaHook`'s handler is an AWS LAMBDA FUNCTION, and the function
//!   the declaration names is called in-process, synchronously, over the same signed callback
//!   every other provisioning call rides ([`super::dispatch`]), with the invocation request as
//!   its event;
//! * an `AWS::CloudFormation::GuardHook`'s handler is a CLOUDFORMATION GUARD RULE SET, read
//!   from the Amazon S3 object its `RuleLocation` addresses and evaluated over the target
//!   ([`guard`]).
//!
//! Nothing here interprets the Hook's intent, and no status is recorded for work nothing ran: a
//! handler that cannot be run, or that answers something that is not a verdict, is the model's
//! `HOOK_FAILED` ([`hook_status::FAILED`]).
//!
//! Not here: the Hook's own REGISTRY record ([`crate::state::registry`]), the planned
//! invocations a change set reports ([`crate::state::change_set_hooks`]), and the invocation
//! results `ListHookResults` reports ([`crate::state::hook_results`]).
//!
//! ## Bounds
//!
//! One invocation per activated Hook per resource action, so the set one deployment makes is
//! bounded by the Hooks the Region holds times the resources a template may declare. What a
//! handler's answer may leave on an event is bounded by the modelled `HookStatusReason`
//! (`len 1..1024`, [`MAX_STATUS_REASON_CHARS`]) and the document it may answer with at all by
//! [`MAX_VERDICT_BYTES`] — a Hook's handler is a client, so nothing it sends sizes this store.

use serde_json::{Map, Value};

use super::{dispatch, percent_encoded, StackProvenance, REST_JSON};
use crate::state::hook_results::{failure_mode, hook_status, invocation_point, target_action};
use crate::state::StoredResource;

/// The resource types a template activates a Hook with: a LAMBDA Hook, whose verdict is a
/// function's answer, and a GUARD Hook, whose verdict is what running its own CloudFormation
/// Guard rule set over the target says ([`crate::state::template::CLOUDFORMATION_LAMBDA_HOOK`],
/// [`crate::state::template::CLOUDFORMATION_GUARD_HOOK`]). Both handlers are ones this emulator
/// can really run, so both are invoked.
const LAMBDA_HOOK: &str = crate::state::template::CLOUDFORMATION_LAMBDA_HOOK;
const GUARD_HOOK: &str = crate::state::template::CLOUDFORMATION_GUARD_HOOK;

/// The properties of those types this module reads: the Hook's type-name `Alias`, the handler
/// its verdict comes from (the function of a Lambda Hook, the rule set of a Guard Hook), the
/// role CloudFormation runs that handler under, what a refusal does to the operation, whether
/// the Hook runs at all, which operations it targets, and the two filter documents.
const ALIAS: &str = "Alias";
const LAMBDA_FUNCTION: &str = "LambdaFunction";
const RULE_LOCATION: &str = "RuleLocation";
const EXECUTION_ROLE: &str = "ExecutionRole";
const FAILURE_MODE: &str = "FailureMode";
const HOOK_STATUS: &str = "HookStatus";
const TARGET_OPERATIONS: &str = "TargetOperations";
const TARGET_FILTERS: &str = "TargetFilters";
const STACK_FILTERS: &str = "StackFilters";

/// The `HookStatus` property's value for a Hook that RUNS: "ENABLED | DISABLED" — only an
/// enabled Hook is invoked, and a declaration stating nothing states no Hook to run.
const ENABLED: &str = "ENABLED";

/// The members of a Guard Hook's `RuleLocation`, which is an Amazon S3 location: the URI of
/// the object holding the rule set, and the version of that object a declaration pins.
const URI: &str = "Uri";
const VERSION_ID: &str = "VersionId";

/// The `TargetOperations` entry that selects a Hook invoked against a stack operation's
/// RESOURCES, and the one that selects a Hook invoked against the stack OPERATION itself —
/// the two this module runs. The remaining values target the change set and Cloud Control
/// operations.
const RESOURCE_OPERATION: &str = "RESOURCE";
const STACK_OPERATION: &str = "STACK";

/// The members of `TargetFilters`: the actions, the invocation points and the target type
/// names a Hook is invoked for, or the explicit `Targets` triples that state all three per
/// entry.
const ACTIONS: &str = "Actions";
const INVOCATION_POINTS: &str = "InvocationPoints";
const TARGET_NAMES: &str = "TargetNames";
const TARGETS: &str = "Targets";
const TARGET_NAME: &str = "TargetName";
const ACTION: &str = "Action";
const INVOCATION_POINT: &str = "InvocationPoint";

/// The members of `StackFilters`: how its lists combine, and the stack names it admits or
/// keeps out.
const FILTERING_CRITERIA: &str = "FilteringCriteria";
const STACK_NAMES: &str = "StackNames";
const INCLUDE: &str = "Include";
const EXCLUDE: &str = "Exclude";

/// `FilteringCriteria`'s two values: `ALL` (the documented default) requires every stated
/// filter to match, `ANY` requires one of them to.
const CRITERIA_ANY: &str = "ANY";

/// How many characters of a handler's message an event's `HookStatusReason` carries, from the
/// member's own modelled length (`HookStatusReason`, `len 1..1024`).
pub const MAX_STATUS_REASON_CHARS: usize = 1024;

/// How many bytes of a handler's answer are read as a verdict at all.
///
/// A Hook's answer is a small document — a status, an error code and a message — so a payload
/// past this is not one: it is read as no verdict rather than parsed, which is
/// [`hook_status::FAILED`] exactly as any other unreadable answer is. The bound is the one a
/// custom resource's response document is held to
/// ([`super::custom_resource::MAX_RESPONSE_BODY_BYTES`]), since both are a handler's one
/// answer about one target.
pub const MAX_VERDICT_BYTES: usize = super::custom_resource::MAX_RESPONSE_BODY_BYTES;

/// AWS Lambda's signing name, from its model (`sigv4Name: lambda`) — the service the handler
/// of a Lambda Hook is invoked in.
const LAMBDA_SIGNING_NAME: &str = "lambda";

/// The `hookStatus` a handler answers with when it PASSED the target, and the one it answers
/// with when it refused it ("Lambda Hooks: your function must return `hookStatus`").
const HANDLER_SUCCESS: &str = "SUCCESS";
const HANDLER_FAILED: &str = "FAILED";

/// WHOSE answer a Hook's verdict is: the handler the declaration names.
///
/// A Hook has no verdict of its own — "a Hook's verdict is produced by running the Hook's own
/// handler" — so what this module invokes is the handler, and which one it is follows from the
/// type the template activated the Hook with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookHandler {
    /// `AWS::CloudFormation::LambdaHook`: the function named by `LambdaFunction`, whose
    /// answer is the verdict.
    Lambda { function: String },
    /// `AWS::CloudFormation::GuardHook`: the CloudFormation Guard rule set at
    /// `RuleLocation`, whose evaluation over the target is the verdict ([`guard`]).
    Guard { rules: RuleSet },
}

/// WHERE a Guard Hook's rule set is: the Amazon S3 object its `RuleLocation` addresses.
///
/// "RuleLocation: specifies the S3 location of your Guard rules" — so the rules are read from
/// that object when the Hook is invoked, rather than held on the Hook: a client that stages a
/// different rule set under the same key has changed what the Hook evaluates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSet {
    /// `RuleLocation$Uri`: the Amazon S3 URI of the object holding the rule set.
    pub uri: String,
    /// `RuleLocation$VersionId`: the version of that object a declaration pins, where it pins
    /// one; `None` reads the current version.
    pub version: Option<String>,
}

/// One Hook this account and Region has activated, as the resource that declared it states it.
///
/// Read off the stacks of the Region ([`crate::state::ComAmazonawsCloudformationCloudformationState::activated_hooks`]):
/// the Hook exists because a stack created it, so a Hook whose stack is deleted is one nothing
/// invokes any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivatedHook {
    /// `StackEvent$HookType`: "the name of the Hook" — the `Alias` the declaration states
    /// ("the type name alias for the Hook"), which is the name a client configures the Hook
    /// and reads its events by.
    pub type_name: String,
    /// The Hook's own ARN in this account and Region's registry — the identifier
    /// `ListHookResults` reports an invocation's Hook by and filters on (`TypeArn`), which is
    /// the handle the resource that activated the Hook publishes for it.
    pub type_arn: String,
    /// The HANDLER whose answer IS this Hook's verdict ([`HookHandler`]).
    pub handler: HookHandler,
    /// `ExecutionRole`: the role CloudFormation runs that handler under, recorded because
    /// it is part of the Hook's configuration; `None` for a declaration stating none.
    pub execution_role: Option<String>,
    /// `StackEvent$HookFailureMode`: `FAIL` stops provisioning the target, `WARN` allows it to
    /// continue with a warning ([`failure_mode`]).
    pub failure_mode: String,
    /// `TargetOperations`: which of a stack operation's targets this Hook is invoked against.
    pub target_operations: Vec<String>,
    /// `TargetFilters$Actions`, `$InvocationPoints` and `$TargetNames`: the resource actions,
    /// the points and the target type names this Hook is invoked for. An EMPTY list states no
    /// filter on that dimension, so every value matches it.
    pub actions: Vec<String>,
    pub invocation_points: Vec<String>,
    pub target_names: Vec<String>,
    /// `TargetFilters$Targets`: the explicit `(action, invocation point, target name)` triples
    /// a declaration may state instead of the three lists above, each of which selects exactly
    /// one combination.
    pub targets: Vec<(String, String, String)>,
    /// `StackFilters$StackNames$Include` / `$Exclude`: the stacks this Hook is invoked for,
    /// and the ones it is not.
    pub stack_names_include: Vec<String>,
    pub stack_names_exclude: Vec<String>,
    /// `StackFilters$FilteringCriteria`: whether every stated stack filter has to match
    /// (`ALL`, the default) or one of them does (`ANY`).
    pub filtering_criteria: String,
}

impl ActivatedHook {
    /// The Hook `resource` activates, or `None` for a resource that activates none: one of
    /// another type, one whose `HookStatus` is not `ENABLED` — a disabled Hook is never
    /// invoked — and one that names no handler, which has no verdict to give.
    pub fn read(resource: &StoredResource) -> Option<Self> {
        let properties = &resource.properties;
        let handler = match resource.resource_type.as_str() {
            LAMBDA_HOOK => HookHandler::Lambda {
                function: text_of(properties, LAMBDA_FUNCTION)?,
            },
            GUARD_HOOK => HookHandler::Guard {
                rules: RuleSet {
                    uri: properties
                        .get(RULE_LOCATION)
                        .and_then(|location| text_of(location, URI))?,
                    version: properties
                        .get(RULE_LOCATION)
                        .and_then(|location| text_of(location, VERSION_ID)),
                },
            },
            _ => return None,
        };
        if !text_of(properties, HOOK_STATUS).is_some_and(|status| status == ENABLED) {
            return None;
        }
        // The Hook's own type name is the `Alias` its declaration states; a declaration
        // stating none leaves it on the name CloudFormation generated for the resource, which
        // is the last segment of the registry ARN the resource publishes
        // ([`crate::state::template`]'s return values put it there).
        let type_name = text_of(properties, ALIAS).unwrap_or_else(|| generated_name(resource));
        if type_name.is_empty() {
            return None;
        }        let filters = properties.get(TARGET_FILTERS);
        let stack_filters = properties.get(STACK_FILTERS);
        let stack_names = stack_filters.and_then(|filters| filters.get(STACK_NAMES));
        Some(Self {
            type_name,
            // The ARN the registry holds the activated Hook under, which is the identifier the
            // resource publishes for itself ([`crate::state::template`] puts it there).
            type_arn: resource.physical_resource_id.clone(),
            handler,
            execution_role: text_of(properties, EXECUTION_ROLE),
            // "FAIL: ... Stops provisioning resources" is the mode a declaration that states
            // none is read as: a Hook exists to refuse, and the model's own default for the
            // member a client omits is the one that refuses.
            failure_mode: text_of(properties, FAILURE_MODE)
                .unwrap_or_else(|| failure_mode::FAIL.to_string()),
            target_operations: texts_of(properties, TARGET_OPERATIONS),
            actions: filters.map(|filters| texts_of(filters, ACTIONS)).unwrap_or_default(),
            invocation_points: filters
                .map(|filters| texts_of(filters, INVOCATION_POINTS))
                .unwrap_or_default(),
            target_names: filters
                .map(|filters| texts_of(filters, TARGET_NAMES))
                .unwrap_or_default(),
            targets: filters.map(declared_targets).unwrap_or_default(),
            stack_names_include: stack_names
                .map(|names| texts_of(names, INCLUDE))
                .unwrap_or_default(),
            stack_names_exclude: stack_names
                .map(|names| texts_of(names, EXCLUDE))
                .unwrap_or_default(),
            filtering_criteria: stack_filters
                .and_then(|filters| text_of(filters, FILTERING_CRITERIA))
                .unwrap_or_default(),
        })
    }

    /// Whether this Hook is invoked for the stack `stack_name`: its `StackFilters`.
    ///
    /// An `Include` list admits the stacks it names and no others; an `Exclude` list keeps the
    /// stacks it names out. `FilteringCriteria` says how two stated filters combine — `ALL`
    /// (the default) requires both, `ANY` either — and a declaration stating no filter at all
    /// admits every stack of the Region, which is what an unfiltered Hook is for.
    pub fn targets_stack(&self, stack_name: &str) -> bool {
        let included = (!self.stack_names_include.is_empty())
            .then(|| self.stack_names_include.iter().any(|name| name == stack_name));
        let not_excluded = (!self.stack_names_exclude.is_empty())
            .then(|| !self.stack_names_exclude.iter().any(|name| name == stack_name));
        match (included, not_excluded) {
            (None, None) => true,
            (Some(matched), None) | (None, Some(matched)) => matched,
            (Some(included), Some(not_excluded)) => {
                if self.filtering_criteria == CRITERIA_ANY {
                    included || not_excluded
                } else {
                    included && not_excluded
                }
            }
        }
    }

    /// Whether this Hook is invoked against the resource `target_name` for `action` at
    /// `point`: its `TargetOperations` and `TargetFilters`.
    ///
    /// A declaration stating explicit `Targets` is invoked exactly for the triples it states.
    /// One stating the three lists is invoked where each list the declaration states contains
    /// the value — an empty list states no filter on that dimension, so every value passes it,
    /// which is what makes a Hook stating only `TargetNames` run for every action and point of
    /// those types.
    pub fn targets_resource(&self, action: &str, point: &str, target_name: &str) -> bool {
        if !self
            .target_operations
            .iter()
            .any(|operation| operation == RESOURCE_OPERATION)
        {
            return false;
        }
        if !self.targets.is_empty() {
            return self.targets.iter().any(|(stated_action, stated_point, stated_name)| {
                stated_action == action && stated_point == point && stated_name == target_name
            });
        }
        admits(&self.actions, action)
            && admits(&self.invocation_points, point)
            && admits(&self.target_names, target_name)
    }

    /// Whether this Hook is invoked against the stack OPERATION itself for `action` at
    /// `point`: its `TargetOperations` and the dimensions of its `TargetFilters` a stack
    /// operation has.
    ///
    /// "STACK: the Hook is invoked against the stack operation" — such an invocation judges
    /// the OPERATION rather than one resource of it, so the one target there is to filter on
    /// is the action and the point it runs at: the `TargetNames` of a `TargetFilters`
    /// document select a resource TYPE, and a stack operation is not one of those, so they
    /// select nothing here. An explicit `Targets` triple names a resource type too, so a
    /// declaration that states only those states no stack target.
    pub fn targets_stack_operation(&self, action: &str, point: &str) -> bool {
        if !self
            .target_operations
            .iter()
            .any(|operation| operation == STACK_OPERATION)
        {
            return false;
        }
        if !self.targets.is_empty() {
            return false;
        }
        admits(&self.actions, action) && admits(&self.invocation_points, point)
    }
}

/// Whether a stated filter list admits `value`: an empty list states no filter, so it admits
/// everything.
fn admits(stated: &[String], value: &str) -> bool {
    stated.is_empty() || stated.iter().any(|stated| stated == value)
}

/// The name CloudFormation generated for a Hook resource whose declaration states no `Alias`:
/// the last segment of the registry ARN the resource is known by, with each `-` of it read
/// back as the `::` of a type name.
fn generated_name(resource: &StoredResource) -> String {
    resource
        .physical_resource_id
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .replace('-', "::")
}

/// The text `properties` states for `member`, for a value that is text or a scalar a template
/// spelled as one; `None` for a member it states nothing for.
fn text_of(properties: &Value, member: &str) -> Option<String> {
    match properties.get(member)? {
        Value::String(text) => Some(text.clone()),
        Value::Null => None,
        scalar if scalar.is_boolean() || scalar.is_number() => Some(scalar.to_string()),
        _ => None,
    }
}

/// The texts `properties` states for the LIST member `member`, in the order it states them: a
/// member stating one value states a list of one, as a template may.
fn texts_of(properties: &Value, member: &str) -> Vec<String> {
    match properties.get(member) {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(|value| match value {
                Value::String(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        Some(Value::String(text)) => vec![text.clone()],
        _ => Vec::new(),
    }
}

/// The `(action, invocation point, target name)` triples a `TargetFilters` document states
/// under `Targets`, leaving out an entry that does not state all three: such an entry selects
/// no combination.
fn declared_targets(filters: &Value) -> Vec<(String, String, String)> {
    let Some(Value::Array(stated)) = filters.get(TARGETS) else {
        return Vec::new();
    };
    stated
        .iter()
        .filter_map(|target| {
            Some((
                text_of(target, ACTION)?,
                text_of(target, INVOCATION_POINT)?,
                text_of(target, TARGET_NAME)?,
            ))
        })
        .collect()
}

/// The members ONE Hook invocation records on the targeted resource's event, which is what
/// `DescribeStackEvents` serialises for it ([`crate::state::StoredEvent::hook`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookInvocation {
    /// `StackEvent$HookType`: the Hook's own type name.
    pub hook_type: String,
    /// `StackEvent$HookStatus` ([`hook_status`]).
    pub status: String,
    /// `StackEvent$HookStatusReason`: "provides the reason for the Hook status" — what the
    /// handler reported, bounded by [`MAX_STATUS_REASON_CHARS`]. `None` on the record that
    /// opens the invocation, which has nothing reported about it yet.
    pub status_reason: Option<String>,
    /// `StackEvent$HookInvocationPoint` ([`invocation_point`]).
    pub invocation_point: String,
    /// `StackEvent$HookInvocationId`: "the unique identifier of the Hook invocation", shared by
    /// both records of one invocation — the modelled 36-character uuid.
    pub invocation_id: String,
    /// `StackEvent$HookFailureMode` ([`failure_mode`]).
    pub failure_mode: String,
}

/// What a Hook's handler answered: the `HookStatus` the invocation reached, the reason it
/// reported, and how that reason is worded on the stack EVENT of the invocation.
struct Verdict {
    status: &'static str,
    /// What the invocation RESULT reports as its `HookStatusReason`: the handler's own message,
    /// as it reported it ([`crate::state::hook_results`]).
    reason: Option<String>,
    /// What the stack EVENT of the invocation reports. The same message for every Hook whose
    /// handler reported one about the target; a Guard Hook's refusal is reported inside
    /// CloudFormation's own envelope for a failed Hook ([`hook_failed_with`]).
    event_reason: Option<String>,
}

impl Verdict {
    /// A verdict whose EVENT and whose RESULT report the same thing: what the handler answered.
    fn reported(status: &'static str, reason: Option<String>) -> Self {
        Self {
            status,
            event_reason: reason.clone(),
            reason,
        }
    }

    /// Whether this verdict lets the targeted action go ahead: only a Hook that COMPLETED
    /// SUCCEEDED passes its target.
    fn passed(&self) -> bool {
        self.status == hook_status::COMPLETE_SUCCEEDED
    }
}

/// CloudFormation's envelope for a failed Hook's own message, as the stack event of the
/// invocation reports it.
///
/// Recorded behaviour: the fixed `Hook failed with message: ` and then what the handler
/// reported.
fn hook_failed_with(reported: &str) -> String {
    format!("Hook failed with message: {reported}")
}

/// Mint the `HookInvocationId` one invocation is recorded under: the modelled 8-4-4-4-12
/// lowercase-hex form (`HookInvocationId`, `len 36`), which is what every other identifier
/// this service mints carries ([`crate::state::new_identifier`]).
fn new_invocation_id() -> String {
    crate::state::new_identifier("hook-invocation")
}

/// What the RESOURCE's failure reads when a `FAIL`-mode Hook refused it: the sentence
/// CloudFormation words for a resource a Hook stopped, naming the Hook that stopped it and
/// quoting what that Hook reported.
///
/// Recorded behaviour: the sentence is not in the Smithy model, and this is the text
/// CloudFormation writes — its fixed part verbatim, with the Hook's own type name and the
/// message its handler returned as the only variable parts, both taken from the Hook's
/// configuration and from its answer. Public so a suite asserting a vetoed resource's reported
/// reason reads it from here rather than spelling it again.
pub fn hook_refused_reason(type_name: &str, reported: Option<&str>) -> String {
    match reported {
        Some(reason) if !reason.is_empty() => {
            format!("The following hook(s) failed: [{type_name}] : {reason}")
        }
        _ => format!("The following hook(s) failed: [{type_name}]"),
    }
}

/// Run every Hook of the Region that targets the CREATE of `resource` at `PRE_PROVISION`,
/// recording both records of each invocation on `transitions`, and answer with the reason the
/// resource's create FAILED where a `FAIL`-mode Hook refused it.
///
/// `None` is "the create may go ahead": every Hook that ran passed the resource, a Hook that
/// refused it is a `WARN` one — whose refusal "allows provisioning to continue with a warning
/// message", which is the event this call already recorded — or no Hook of the Region targets
/// this resource at all.
///
/// Called BEFORE anything is asked of the service that owns the type, which is what
/// `PRE_PROVISION` means: a resource a Hook vetoes is never created anywhere, so the owning
/// service is never asked for it and a client's read of it answers that it does not exist.
///
/// `in_progress` is the status the resource's own transition is OPEN under
/// ([`super::Reporting::in_progress`]): a Hook event is recorded against the resource while
/// its action is in progress, so it carries that same `ResourceStatus`.
///
/// Each invocation is also appended to `invoked` as the RESULT record of its own that
/// `ListHookResults` reports ([`HookInvocationRecord`]).
#[allow(clippy::too_many_arguments)]
pub(super) async fn ran_before_create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    stack: &StackProvenance,
    resource: &StoredResource,
    properties: &Value,
    in_progress: &str,
    transitions: &mut Vec<super::ResourceTransition>,
    invoked: &mut Vec<HookInvocationRecord>,
) -> Option<String> {
    let mut refused: Option<String> = None;
    for hook in &stack.hooks {
        if !hook.targets_stack(&stack.stack_name)
            || !hook.targets_resource(
                target_action::CREATE,
                invocation_point::PRE_PROVISION,
                &resource.resource_type,
            )
        {
            continue;
        }
        let invocation_id = new_invocation_id();
        let opened = HookInvocation {
            hook_type: hook.type_name.clone(),
            status: hook_status::IN_PROGRESS.to_string(),
            // Nothing has been reported about the invocation yet: the Hook is running.
            status_reason: None,
            invocation_point: invocation_point::PRE_PROVISION.to_string(),
            invocation_id: invocation_id.clone(),
            failure_mode: hook.failure_mode.clone(),
        };
        transitions.push(hook_event(resource, in_progress, opened.clone()));
        let verdict = invoke(
            ctx,
            region,
            hook,
            stack,
            &HookTarget::Resource {
                resource,
                properties,
            },
            target_action::CREATE,
            invocation_point::PRE_PROVISION,
        )
        .await;
        transitions.push(hook_event(
            resource,
            in_progress,
            HookInvocation {
                status: verdict.status.to_string(),
                status_reason: verdict.event_reason.clone(),
                ..opened
            },
        ));
        invoked.push(HookInvocationRecord {
            invocation_id,
            type_name: hook.type_name.clone(),
            type_arn: hook.type_arn.clone(),
            status: verdict.status.to_string(),
            status_reason: verdict.reason.clone(),
            failure_mode: hook.failure_mode.clone(),
            target_type: crate::state::hook_results::target_type::RESOURCE.to_string(),
            // What identifies the target of an invocation made BEFORE anything is
            // provisioned: the logical resource, which is all there is of it at
            // `PRE_PROVISION`.
            target_id: resource.logical_id.clone(),
            target_type_name: resource.resource_type.clone(),
            action: target_action::CREATE.to_string(),
        });
        // "FAIL: Stops provisioning resources": the first Hook that refuses the resource is
        // what the create fails with, and the Hooks after it are still invoked — each is a
        // record of its own about this resource, which is what makes the event stream say what
        // every Hook made of it.
        if !verdict.passed() && hook.failure_mode != failure_mode::WARN {
            refused = refused
                .or_else(|| Some(hook_refused_reason(&hook.type_name, verdict.reason.as_deref())));
        }
    }
    refused
}

/// Run every Hook of the Region that targets the stack OPERATION at `PRE_PROVISION`, answering
/// the record of each invocation it made and the reason the OPERATION failed where a
/// `FAIL`-mode Hook refused the stack.
///
/// A Hook whose `TargetOperations` names the STACK judges the operation as a whole rather than
/// one resource of it, so it is invoked ONCE per operation, before the walk creates anything:
/// a `FAIL`-mode refusal therefore leaves the whole deployment with nothing created, and a
/// `WARN` one lets it go ahead with the refusal recorded. Both halves of each invocation are
/// recorded on the STACK's own event stream by the operation that owns it
/// ([`crate::state::StoredStack::record_stack_hook_events`]), which is where a client reads
/// which Hook judged the operation and what it said.
///
/// `None` for the refusal is "the operation may go ahead"; the invocations are answered either
/// way, since a `WARN` Hook's refusal is reported by its event and by nothing else. Each one is
/// also appended to `invoked` as the RESULT record of its own that `ListHookResults` reports
/// ([`HookInvocationRecord`]).
pub(super) async fn ran_before_stack(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    stack: &StackProvenance,
    operation: &StackOperation,
    declared: &[StoredResource],
    invoked: &mut Vec<HookInvocationRecord>,
) -> (Vec<HookInvocation>, Option<String>) {
    let mut recorded: Vec<HookInvocation> = Vec::new();
    let mut refused: Option<String> = None;
    for hook in &stack.hooks {
        if !hook.targets_stack(&stack.stack_name)
            || !hook.targets_stack_operation(&operation.action, invocation_point::PRE_PROVISION)
        {
            continue;
        }
        let opened = HookInvocation {
            hook_type: hook.type_name.clone(),
            status: hook_status::IN_PROGRESS.to_string(),
            status_reason: None,
            invocation_point: invocation_point::PRE_PROVISION.to_string(),
            invocation_id: new_invocation_id(),
            failure_mode: hook.failure_mode.clone(),
        };
        recorded.push(opened.clone());
        let verdict = invoke(
            ctx,
            region,
            hook,
            stack,
            &HookTarget::Stack {
                template: operation.template.as_deref(),
                declared,
            },
            &operation.action,
            invocation_point::PRE_PROVISION,
        )
        .await;
        recorded.push(HookInvocation {
            status: verdict.status.to_string(),
            status_reason: verdict.event_reason.clone(),
            ..opened.clone()
        });
        invoked.push(HookInvocationRecord {
            invocation_id: opened.invocation_id,
            type_name: hook.type_name.clone(),
            type_arn: hook.type_arn.clone(),
            status: verdict.status.to_string(),
            status_reason: verdict.reason.clone(),
            failure_mode: hook.failure_mode.clone(),
            target_type: crate::state::hook_results::target_type::STACK.to_string(),
            // The target of an invocation against the operation is the STACK, which is
            // identified by its own id.
            target_id: stack.stack_id.clone(),
            target_type_name: crate::state::STACK_RESOURCE_TYPE.to_string(),
            action: operation.action.clone(),
        });
        // "FAIL: stops provisioning resources": the first Hook that refuses the operation is
        // what it fails with, and the Hooks after it are still invoked — each is a record of
        // its own about this operation.
        if !verdict.passed() && hook.failure_mode != failure_mode::WARN {
            refused = refused
                .or_else(|| Some(hook_refused_reason(&hook.type_name, verdict.reason.as_deref())));
        }
    }
    (recorded, refused)
}

/// ONE invocation this deployment made, as the RESULT record of it `ListHookResults` reports
/// and `GetHookResult` answers in detail ([`crate::state::hook_results`]).
///
/// Distinct from [`HookInvocation`], which is what the EVENT stream carries: an invocation
/// produces both — two events about the target it judged, and one record of its own about the
/// invocation. Collected by the walk and written by the operation that drove it
/// ([`crate::state::ComAmazonawsCloudformationCloudformationState::record_hook_invocations`]),
/// since the walk holds no lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookInvocationRecord {
    /// `HookInvocationId`, shared with the two events of the same invocation.
    pub invocation_id: String,
    /// `TypeName` / `TypeArn`: the Hook that was invoked.
    pub type_name: String,
    pub type_arn: String,
    /// `Status` and `HookStatusReason`: the verdict its handler produced.
    pub status: String,
    pub status_reason: Option<String>,
    /// `FailureMode`.
    pub failure_mode: String,
    /// `TargetType` / `TargetId`: the invocation target this record belongs to
    /// ([`crate::state::hook_results::target_type`]).
    pub target_type: String,
    pub target_id: String,
    /// `Target$TargetTypeName`: what KIND of thing the Hook judged — the resource type of a
    /// resource target, and the stack's own type for an invocation against the operation.
    pub target_type_name: String,
    /// `Target$Action`: the action that invoked the Hook ([`target_action`]).
    pub action: String,
}

/// What a stack OPERATION a Hook may judge is: the action it performs on the stack, the status
/// its events are recorded under, and the template it deploys.
///
/// Carried by the deployment ([`StackProvenance::stack_operation`]) rather than derived here,
/// because it is the OPERATION's: only the call that deploys a template a client submitted has
/// one, and a pass that resumes a withheld resource of that same operation does not — a
/// stack-target Hook is invoked once per operation, not once per pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackOperation {
    /// The action the operation performs on the stack ([`target_action`]), which is what a
    /// Hook's `TargetFilters$Actions` is matched against.
    pub action: String,
    /// The `ResourceStatus` the stack's own action is IN PROGRESS under, which an event of
    /// this operation's Hook invocations carries — the invocation happens while the operation
    /// is in flight.
    pub in_progress: String,
    /// The PROCESSED template this operation deploys ([`crate::state::StoredStack::processed_stage_body`]):
    /// the document CloudFormation deploys, which is what a Hook judging the operation is
    /// handed. `None` for an operation whose template could not be processed, and then a
    /// stack target is the declarations the deployment computed.
    pub template: Option<String>,
}

/// One record of one invocation, as the transition it is recorded on the resource's event
/// stream as.
///
/// It reports the resource's in-progress status and no instance: a Hook that runs at
/// `PRE_PROVISION` runs before anything is created, so there is no physical resource for the
/// event to name — exactly as the transition that OPENS a create reports none.
fn hook_event(
    resource: &StoredResource,
    in_progress: &str,
    invocation: HookInvocation,
) -> super::ResourceTransition {
    super::ResourceTransition {
        hook: Some(invocation),
        ..super::ResourceTransition::creating(resource, in_progress, None)
    }
}

/// WHAT one invocation is about: the target the Hook is to judge.
///
/// A Hook's `TargetOperations` decides which of these it is handed — one RESOURCE of the stack
/// operation, or the stack OPERATION itself — and each handler reads it its own way: a Lambda
/// Hook is handed the invocation document that carries it ([`request_document`]), a Guard Hook
/// has its rule set evaluated over it ([`guard::data_document`]).
pub(super) enum HookTarget<'a> {
    /// One resource of the stack operation: the record the deployment computed, and the
    /// properties the owning service would be asked for.
    Resource {
        resource: &'a StoredResource,
        properties: &'a Value,
    },
    /// The stack operation itself: the processed template it deploys, and the declarations the
    /// deployment computed for an operation whose template could not be processed.
    Stack {
        template: Option<&'a str>,
        declared: &'a [StoredResource],
    },
}

/// The request document a Hook's handler is invoked with: the Hook, the stack operation and
/// the TARGET it is to judge.
///
/// The members are the ones a Lambda Hook's handler reads — `actionInvocationPoint` (the
/// action and the point as one word, `CREATE_PRE_PROVISION`), and `requestData.targetModel`,
/// which is what the Hook is being asked about: `resourceProperties` for a RESOURCE target —
/// the properties the deployment would create the resource with, resolved exactly as the
/// owning service would be asked for them — and the `template` the operation deploys for a
/// STACK target, which is the document that operation provisions from.
fn request_document(
    hook: &ActivatedHook,
    stack: &StackProvenance,
    target: &HookTarget<'_>,
    action: &str,
    point: &str,
) -> Value {
    let mut target_model = Map::new();
    let mut request_data = Map::new();
    match target {
        HookTarget::Resource {
            resource,
            properties,
        } => {
            target_model.insert(
                "resourceProperties".to_string(),
                match properties {
                    Value::Null => Value::Object(Map::new()),
                    stated => (*stated).clone(),
                },
            );
            request_data.insert(
                "targetName".to_string(),
                Value::String(resource.resource_type.clone()),
            );
            request_data.insert(
                "targetType".to_string(),
                Value::String(crate::state::change_set_hooks::target_type::RESOURCE.to_string()),
            );
            request_data.insert(
                "targetLogicalId".to_string(),
                Value::String(resource.logical_id.clone()),
            );
        }
        HookTarget::Stack { .. } => {
            target_model.insert("template".to_string(), guard::data_document(target));
            request_data.insert(
                "targetName".to_string(),
                Value::String(crate::state::hook_results::target_type::STACK.to_string()),
            );
            request_data.insert(
                "targetType".to_string(),
                Value::String(crate::state::hook_results::target_type::STACK.to_string()),
            );
            // The stack a stack-target invocation judges is named by the stack itself.
            request_data.insert(
                "targetLogicalId".to_string(),
                Value::String(stack.stack_name.clone()),
            );
        }
    }
    request_data.insert("targetModel".to_string(), Value::Object(target_model));
    let mut document = Map::new();
    document.insert(
        "awsAccountId".to_string(),
        Value::String(::emulator_server::emulator_account_id().to_string()),
    );
    document.insert("stackId".to_string(), Value::String(stack.stack_id.clone()));
    // "changeSetId": the change set the operation is executing, for an operation that is one.
    // A Hook invoked against the resources of a stack operation that executes no change set
    // has none, which is the member reported as null rather than left out.
    document.insert("changeSetId".to_string(), Value::Null);
    document.insert(
        "hookTypeName".to_string(),
        Value::String(hook.type_name.clone()),
    );
    document.insert(
        "hookTypeVersion".to_string(),
        Value::String(crate::state::registry::AWS_PUBLISHED_VERSION_ID.to_string()),
    );
    document.insert(
        "actionInvocationPoint".to_string(),
        Value::String(format!("{action}_{point}")),
    );
    // "hookModel": the Hook's own configuration model, which a LAMBDA Hook has none of — its
    // configuration is the resource that activated it — so the member is reported as null.
    document.insert("hookModel".to_string(), Value::Null);
    document.insert("requestData".to_string(), Value::Object(request_data));
    // "requestContext: the invocation count" — the first invocation of this Hook for this
    // target, since a Hook that asks to be called again is a re-invocation this emulator does
    // not make.
    document.insert(
        "requestContext".to_string(),
        ::serde_json::json!({ "invocation": 1 }),
    );
    Value::Object(document)
}

/// Run one Hook's handler against `target` and read its verdict.
///
/// WHICH handler runs is the Hook's own ([`HookHandler`]): a Lambda Hook's function is invoked
/// with the invocation document, and a Guard Hook's rule set is evaluated over the target
/// ([`guard::verdict`]). Neither leaves this process.
///
/// An invocation that could not be made, one the handler failed in, and an answer that is not
/// a verdict are all [`hook_status::FAILED`]: "the Hook encountered an error during execution"
/// — never a success for a verdict nothing produced.
async fn invoke(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    hook: &ActivatedHook,
    stack: &StackProvenance,
    target: &HookTarget<'_>,
    action: &str,
    point: &str,
) -> Verdict {
    match &hook.handler {
        HookHandler::Lambda { function } => {
            invoke_function(
                ctx,
                region,
                function,
                &request_document(hook, stack, target, action, point),
            )
            .await
        }
        HookHandler::Guard { rules } => guard::verdict(ctx, region, rules, target).await,
    }
}

/// Invoke a Lambda Hook's function and read its verdict.
///
/// The function the declaration names is invoked SYNCHRONOUSLY — the Hook's answer is the
/// invocation's own response, not something it reports elsewhere later — in-process, over the
/// signed callback every other provisioning call rides. The invocation never leaves this
/// process: `LambdaFunction` is text the declaration supplied, and what it names is a function
/// OF THIS EMULATOR, reached at the endpoint this module fixes from AWS Lambda's own signing
/// name.
async fn invoke_function(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    function: &str,
    request: &Value,
) -> Verdict {
    let uri = format!(
        "/2015-03-31/functions/{}/invocations",
        percent_encoded(function)
    );
    let Ok(body) = ::serde_json::to_vec(request) else {
        return Verdict::reported(
            hook_status::FAILED,
            Some(UNREADABLE_REQUEST.to_string()),
        );
    };
    let answered = dispatch(
        ctx,
        LAMBDA_SIGNING_NAME,
        region,
        "POST",
        &uri,
        vec![("content-type", REST_JSON.to_string())],
        body,
        // "FunctionError: if present, indicates that an error occurred during function
        // execution": an invocation the function itself failed in produced no verdict.
        &[FUNCTION_ERROR_HEADER],
    )
    .await;
    let (status, reported, payload) = match answered {
        Ok(answered) => answered,
        Err(error) => return Verdict::reported(hook_status::FAILED, Some(bounded(&error))),
    };
    if !(200..300).contains(&status) {
        let answered: Value = ::serde_json::from_slice(&payload).unwrap_or(Value::Null);
        let refusal = super::refusal_of(LAMBDA_SIGNING_NAME, Some(&uri), status, &answered);
        return Verdict::reported(hook_status::FAILED, Some(bounded(&refusal.message)));
    }
    if let Some(function_error) = reported.get(FUNCTION_ERROR_HEADER) {
        let message = ::serde_json::from_slice::<Value>(&payload)
            .ok()
            .and_then(|answered| text_of(&answered, "errorMessage"))
            .unwrap_or_else(|| function_error.clone());
        return Verdict::reported(hook_status::FAILED, Some(bounded(&message)));
    }
    verdict_of(&payload)
}

/// The header AWS Lambda reports a failed function execution in
/// (`InvocationResponse$FunctionError`, `@httpHeader("X-Amz-Function-Error")`), matched
/// lower-case as the answer carries it.
const FUNCTION_ERROR_HEADER: &str = "x-amz-function-error";

/// What a Hook's failure reads when the request document could not be written at all: this
/// service's own diagnostic, carrying nothing of the declaration.
const UNREADABLE_REQUEST: &str = "The Hook invocation request could not be serialized";

/// What it reads when the handler answered something that is not a verdict: the member a
/// well-formed answer must carry, which is the handler's own contract.
const NO_HOOK_STATUS: &str = "The Hook's handler returned no hookStatus";

/// The verdict one handler's answer states.
///
/// "Your Lambda function must return `hookStatus`": `SUCCESS` passes the target and `FAILED`
/// refuses it, with `message` as the reason either way. An answer stating neither — an empty
/// payload, a document that is not an object, one past [`MAX_VERDICT_BYTES`] — is no verdict
/// at all, and a Hook that produced none FAILED.
fn verdict_of(payload: &[u8]) -> Verdict {
    if payload.len() > MAX_VERDICT_BYTES {
        return Verdict::reported(hook_status::FAILED, Some(NO_HOOK_STATUS.to_string()));
    }
    let answered: Value = ::serde_json::from_slice(payload).unwrap_or(Value::Null);
    let reported = text_of(&answered, "message")
        .map(|message| bounded(&message))
        .filter(|message| !message.is_empty());
    match text_of(&answered, "hookStatus").as_deref() {
        Some(HANDLER_SUCCESS) => Verdict::reported(hook_status::COMPLETE_SUCCEEDED, reported),
        // "HOOK_COMPLETE_FAILED: The Hook completed but failed validation": the handler ran
        // and refused the target, which is a different answer from a Hook that could not run.
        Some(HANDLER_FAILED) => Verdict::reported(hook_status::COMPLETE_FAILED, reported),
        _ => Verdict::reported(hook_status::FAILED, Some(NO_HOOK_STATUS.to_string())),
    }
}

/// `reported` cut to the modelled `HookStatusReason` length, on a character boundary: nothing a
/// handler answers sizes an event.
fn bounded(reported: &str) -> String {
    reported.chars().take(MAX_STATUS_REASON_CHARS).collect()
}

impl crate::state::ComAmazonawsCloudformationCloudformationState {
    /// Every Hook the live stacks of `region` have ACTIVATED, in the order those stacks
    /// declared them.
    ///
    /// A Hook is a record of the account and Region rather than part of the template being
    /// deployed, and what holds it here is the resource that created it: so this is read off
    /// the stacks that really hold one, which is why a Hook stops being invoked when the stack
    /// that activated it is deleted, and why a Hook whose own stack has not completed is not
    /// invoked yet.
    ///
    /// Read by the operations that DEPLOY a template, under the store lock, and passed into
    /// the deployment as part of the stack's provenance ([`StackProvenance::hooks`]): the walk
    /// that creates the resources holds no lock, so the Hooks it is held to are the ones
    /// activated when the deployment began.
    pub fn activated_hooks(&self, region: &str) -> Vec<ActivatedHook> {
        self.live_stacks(region)
            .flat_map(|stack| {
                stack
                    .resources
                    .iter()
                    .filter_map(|deployed| ActivatedHook::read(&deployed.resource))
            })
            .collect()
    }
}

mod guard;

#[cfg(test)]
mod tests;
