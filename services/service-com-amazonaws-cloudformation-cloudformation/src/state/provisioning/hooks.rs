// SPDX-License-Identifier: CC0-1.0

//! HOOKS: the Hooks this account and Region has ACTIVATED, and what running one against a
//! resource of a stack operation does.
//!
//! ## The rule this module implements
//!
//! A Hook is not part of the template being deployed: it is a record of the account and
//! Region, and CloudFormation consults it on every stack operation. A Hook that is ENABLED is
//! INVOKED at the invocation point its own filters target, for every resource action of a
//! stack its stack filters admit — and the Hook's verdict decides what becomes of that
//! action: a Hook whose `FailureMode` is `FAIL` and whose handler refuses the target FAILS the
//! action, so a resource vetoed at `PRE_PROVISION` is never created at all, while a `WARN`
//! Hook lets the operation continue.
//!
//! Both halves of each invocation are recorded on the targeted resource's own event stream:
//! `HOOK_IN_PROGRESS` as the Hook is invoked and `HOOK_COMPLETE_SUCCEEDED` /
//! `HOOK_COMPLETE_FAILED` / `HOOK_FAILED` when it has answered, each `StackEvent` carrying
//! `HookType` (the Hook's own type name), `HookStatus`, `HookStatusReason` (what the handler
//! reported), `HookInvocationPoint`, `HookInvocationId` and `HookFailureMode`
//! ([`HookInvocation`] is those members). That is what tells a client — and an auditing or
//! compliance workflow reading `DescribeStackEvents` — WHICH Hook ran against which resource
//! and why it passed or failed.
//!
//! ## What is here, and what is not
//!
//! Here: the activated Hooks of a Region ([`ActivatedHook`], read off the stacks that
//! declared them), which resource action of which stack each one targets
//! ([`ActivatedHook::targets_stack`], [`ActivatedHook::targets_resource`]), the invocation
//! itself ([`ran_before_create`]) and the event members it records.
//!
//! An `AWS::CloudFormation::LambdaHook`'s handler is an AWS LAMBDA FUNCTION, and it is really
//! invoked: the function the declaration names is called in-process, synchronously, over the
//! same signed callback every other provisioning call rides ([`super::dispatch`]), with the
//! invocation request as its event — so the verdict this module acts on is the one that
//! function's own code produced. Nothing here interprets the Hook's intent, and no status is
//! recorded for work nothing ran: a function that cannot be invoked, or that answers something
//! that is not a verdict, is the model's `HOOK_FAILED` ([`hook_status::FAILED`]).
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

/// The resource type a template activates a Lambda Hook with — the one Hook type this module
/// invokes, because its handler is a function this emulator can really run
/// ([`crate::state::template::CLOUDFORMATION_LAMBDA_HOOK`]).
const LAMBDA_HOOK: &str = crate::state::template::CLOUDFORMATION_LAMBDA_HOOK;

/// The properties of that type this module reads: the Hook's type-name `Alias`, the function
/// its verdict comes from, the role CloudFormation invokes that function under, what a refusal
/// does to the operation, whether the Hook runs at all, which operations it targets, and the
/// two filter documents.
const ALIAS: &str = "Alias";
const LAMBDA_FUNCTION: &str = "LambdaFunction";
const EXECUTION_ROLE: &str = "ExecutionRole";
const FAILURE_MODE: &str = "FailureMode";
const HOOK_STATUS: &str = "HookStatus";
const TARGET_OPERATIONS: &str = "TargetOperations";
const TARGET_FILTERS: &str = "TargetFilters";
const STACK_FILTERS: &str = "StackFilters";

/// The `HookStatus` property's value for a Hook that RUNS: "ENABLED | DISABLED" — only an
/// enabled Hook is invoked, and a declaration stating nothing states no Hook to run.
const ENABLED: &str = "ENABLED";

/// The `TargetOperations` entry that selects a Hook invoked against a stack operation's
/// RESOURCES, which is the one this module runs: the other values target the stack, the change
/// set and Cloud Control operations.
const RESOURCE_OPERATION: &str = "RESOURCE";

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
    /// `LambdaFunction`: the function whose answer IS this Hook's verdict.
    pub lambda_function: String,
    /// `ExecutionRole`: the role CloudFormation invokes that function under, recorded because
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
    /// invoked — and one that names no function, which has no verdict to give.
    pub fn read(resource: &StoredResource) -> Option<Self> {
        if resource.resource_type != LAMBDA_HOOK {
            return None;
        }
        let properties = &resource.properties;
        if !text_of(properties, HOOK_STATUS).is_some_and(|status| status == ENABLED) {
            return None;
        }
        let lambda_function = text_of(properties, LAMBDA_FUNCTION)?;
        // The Hook's own type name is the `Alias` its declaration states; a declaration
        // stating none leaves it on the name CloudFormation generated for the resource, which
        // is the last segment of the registry ARN the resource publishes
        // ([`crate::state::template`]'s return values put it there).
        let type_name = text_of(properties, ALIAS).unwrap_or_else(|| generated_name(resource));
        if type_name.is_empty() {
            return None;
        }
        let filters = properties.get(TARGET_FILTERS);
        let stack_filters = properties.get(STACK_FILTERS);
        let stack_names = stack_filters.and_then(|filters| filters.get(STACK_NAMES));
        Some(Self {
            type_name,
            lambda_function,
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

/// What a Hook's handler answered: the `HookStatus` the invocation reached, and the reason it
/// reported.
struct Verdict {
    status: &'static str,
    reason: Option<String>,
}

impl Verdict {
    /// Whether this verdict lets the targeted action go ahead: only a Hook that COMPLETED
    /// SUCCEEDED passes its target.
    fn passed(&self) -> bool {
        self.status == hook_status::COMPLETE_SUCCEEDED
    }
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
pub(super) async fn ran_before_create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    stack: &StackProvenance,
    resource: &StoredResource,
    properties: &Value,
    in_progress: &str,
    transitions: &mut Vec<super::ResourceTransition>,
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
            &request_document(
                hook,
                stack,
                resource,
                properties,
                target_action::CREATE,
                invocation_point::PRE_PROVISION,
            ),
        )
        .await;
        transitions.push(hook_event(
            resource,
            in_progress,
            HookInvocation {
                status: verdict.status.to_string(),
                status_reason: verdict.reason.clone(),
                ..opened
            },
        ));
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

/// The request document a Hook's handler is invoked with: the Hook, the stack operation and
/// the TARGET it is to judge.
///
/// The members are the ones a Lambda Hook's handler reads — `actionInvocationPoint` (the
/// action and the point as one word, `CREATE_PRE_PROVISION`), and `requestData.targetModel.
/// resourceProperties`, which is the declaration the Hook is being asked about: the properties
/// the deployment would create the resource with, resolved exactly as the owning service would
/// be asked for them.
fn request_document(
    hook: &ActivatedHook,
    stack: &StackProvenance,
    resource: &StoredResource,
    properties: &Value,
    action: &str,
    point: &str,
) -> Value {
    let mut target_model = Map::new();
    target_model.insert(
        "resourceProperties".to_string(),
        match properties {
            Value::Null => Value::Object(Map::new()),
            stated => stated.clone(),
        },
    );
    let mut request_data = Map::new();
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

/// Invoke one Hook's handler and read its verdict.
///
/// The function the declaration names is invoked SYNCHRONOUSLY — the Hook's answer is the
/// invocation's own response, not something it reports elsewhere later — in-process, over the
/// signed callback every other provisioning call rides. The invocation never leaves this
/// process: `LambdaFunction` is text the declaration supplied, and what it names is a function
/// OF THIS EMULATOR, reached at the endpoint this module fixes from AWS Lambda's own signing
/// name.
///
/// An invocation that could not be made, one the function failed in, and an answer that is not
/// a verdict are all [`hook_status::FAILED`]: "the Hook encountered an error during execution"
/// — never a success for a verdict nothing produced.
async fn invoke(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    hook: &ActivatedHook,
    request: &Value,
) -> Verdict {
    let uri = format!(
        "/2015-03-31/functions/{}/invocations",
        percent_encoded(&hook.lambda_function)
    );
    let Ok(body) = ::serde_json::to_vec(request) else {
        return Verdict {
            status: hook_status::FAILED,
            reason: Some(UNREADABLE_REQUEST.to_string()),
        };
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
        Err(error) => {
            return Verdict {
                status: hook_status::FAILED,
                reason: Some(bounded(&error)),
            }
        }
    };
    if !(200..300).contains(&status) {
        let answered: Value = ::serde_json::from_slice(&payload).unwrap_or(Value::Null);
        let refusal = super::refusal_of(LAMBDA_SIGNING_NAME, Some(&uri), status, &answered);
        return Verdict {
            status: hook_status::FAILED,
            reason: Some(bounded(&refusal.message)),
        };
    }
    if let Some(function_error) = reported.get(FUNCTION_ERROR_HEADER) {
        let message = ::serde_json::from_slice::<Value>(&payload)
            .ok()
            .and_then(|answered| text_of(&answered, "errorMessage"))
            .unwrap_or_else(|| function_error.clone());
        return Verdict {
            status: hook_status::FAILED,
            reason: Some(bounded(&message)),
        };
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
        return Verdict {
            status: hook_status::FAILED,
            reason: Some(NO_HOOK_STATUS.to_string()),
        };
    }
    let answered: Value = ::serde_json::from_slice(payload).unwrap_or(Value::Null);
    let reported = text_of(&answered, "message")
        .map(|message| bounded(&message))
        .filter(|message| !message.is_empty());
    match text_of(&answered, "hookStatus").as_deref() {
        Some(HANDLER_SUCCESS) => Verdict {
            status: hook_status::COMPLETE_SUCCEEDED,
            reason: reported,
        },
        // "HOOK_COMPLETE_FAILED: The Hook completed but failed validation": the handler ran
        // and refused the target, which is a different answer from a Hook that could not run.
        Some(HANDLER_FAILED) => Verdict {
            status: hook_status::COMPLETE_FAILED,
            reason: reported,
        },
        _ => Verdict {
            status: hook_status::FAILED,
            reason: Some(NO_HOOK_STATUS.to_string()),
        },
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

#[cfg(test)]
mod tests;
