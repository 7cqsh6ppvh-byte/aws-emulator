// SPDX-License-Identifier: CC0-1.0

//! Whether IAM lets a request to this service perform the action it names — the decision
//! taken BEFORE any handler of this service reads or writes anything, as AWS takes it.
//!
//! Every operation of this service documents the same rule: "You can use IAM policies to
//! control this action's access to Amazon SWF resources as follows: Use a `Resource` element
//! with the domain name to limit the action to only specified domains. Use an `Action`
//! element to allow or deny permission to call this action … If the caller doesn't have
//! sufficient permissions to invoke the action, or the parameter values fall outside the
//! specified constraints, the action fails"
//! (`smithy_query(query="doc",shape="<Operation>")`). So a call this account's IAM does not
//! allow is refused at the front door, whatever else is right or wrong about the request,
//! and nothing it asked for is read or written.
//!
//! The refusal is the AWS COMMON error `AccessDeniedException` at HTTP 400 — the
//! authorization layer's own answer rather than one of this model's faults, which declare no
//! shape for it ([`ACCESS_DENIED_CODE`], [`ACCESS_DENIED_STATUS`]) — so it is rendered here,
//! in this service's own `awsJson1_0` envelope, rather than returned by a handler.
//!
//! Three pieces, each held in exactly one place:
//!
//! 1. **who** — the principal the request's access key id speaks for: the session STS minted
//!    that key for (`sts_store::resolve_caller`, the same record `sts:GetCallerIdentity`
//!    answers from, so the principal a refusal blames is the one the caller reads back for
//!    the credentials it signed with), else the IAM user that owns the long-term key, else
//!    the account's own published credential;
//! 2. **what it may do** — the identity-based policy documents the IAM store holds for that
//!    principal and the permissions boundary that caps them, read through the IAM service's
//!    OWN accessors (`principal_policies`, `permissions_boundary_document`), where the
//!    collection rule lives — so a document `iam:PutRolePolicy` wrote takes effect on the
//!    next request to this service and deleting it lifts it again;
//! 3. **the decision** — [`::service_common::iam_authorization`], the tree's ONE evaluation
//!    of those documents against `(action, resource, condition context)`, so this service and
//!    every other one handed the same documents answer alike: an explicit `Deny` wins,
//!    otherwise an `Allow` about the request grants it, and with neither the request falls to
//!    IAM's default deny.
//!
//! Only the store LOOKUPS live here; neither the decision nor the wording of the refusal
//! does. That is the split every other gate in this tree makes, and the lookups stay in this
//! crate for the reason those keep theirs here: hoisting them into `service-common` would
//! make every service depending on that crate link the IAM and STS service crates.
//!
//! ## The action and the resource
//!
//! The action is `swf:<OperationName>` ([`ACTION_PREFIX`] is this service's `arnNamespace`
//! and its signing name alike), and the resource is the DOMAIN the request addresses — "use
//! a `Resource` element with the domain name" — spelled by this crate's own builder
//! ([`crate::state::domain_arn`]), so the resource a call is decided against is exactly the
//! one this service reports for that domain. Which member names the domain follows the model:
//! `domain` for the operations scoped to one, `name` for the domain-level ones, the
//! `resourceArn` the tagging surface already carries as an ARN, and — for the operations
//! addressed by a `taskToken` alone — the domain of the task that token is a handle on
//! ([`crate::state::task_by_token`]), which is the domain such a call acts in.
//!
//! `ListDomains` is the one operation whose resource the model spells itself: "the element
//! must be set to `arn:aws:swf::AccountID:domain/*`"
//! (`smithy_query(query="doc",shape="ListDomains")`), which is what
//! [`every_domain_resource`] builds. A request whose `taskToken` is a handle on no stored
//! task names no domain at all, and is judged against [`ANY_RESOURCE`], where the grant
//! question is the weaker one `iam_authorization` states for a gate that does not know the
//! resource ARN: whether any readable `Allow` covers the action at all. Refusing such a call
//! on the resource element would deny calls AWS permits; the DENY question is always decided
//! against the resource.
//!
//! ## The condition keys
//!
//! Each operation's own doc names the condition keys it publishes, and every one of them is
//! the request parameter's own path under this service's prefix — "Constrain the
//! `taskList.name` parameter by using a `Condition` element with the `swf:taskList.name` key"
//! (`PollForActivityTask`), `swf:workflowType.name` / `swf:workflowType.version` /
//! `swf:tagList.member.N` (`StartWorkflowExecution`), `swf:tagFilter.tag` /
//! `swf:typeFilter.name` / `swf:typeFilter.version` (`ListClosedWorkflowExecutions`),
//! `swf:defaultTaskList.name` / `swf:name` / `swf:version` (`RegisterActivityType`),
//! `swf:activityType.name` / `swf:activityType.version` (`DescribeActivityType`). So the
//! values are bound from the request's own body by that path ([`CONDITION_PATHS`]) rather
//! than per operation, and a statement whose condition falls outside them grants nothing.
//!
//! ## The decisions of a completed decision task
//!
//! "If an IAM policy grants permission to use `RespondDecisionTaskCompleted`, it can express
//! permissions for the list of decisions in the `decisions` parameter … you can express
//! permissions on decisions as if they were actual API calls, including applying conditions
//! to some parameters" (`RespondDecisionTaskCompleted`). Each decision is therefore
//! authorized on its own, under the pseudo-action `swf:<DecisionType>` and the condition keys
//! that decision's own attributes doc names ([`permits_decision`]), against the same domain.
//! What an unpermitted decision RECORDS is the operation's own
//! (`crate::ops::respond_decision_task_completed`): its `*Failed` event with
//! `cause=OPERATION_NOT_PERMITTED`.
//!
//! ## The callers this gate does not bound
//!
//! * **The account's own published credential.** A request whose access key id neither STS
//!   nor IAM holds a record for resolves to the account's own identity, which is not a
//!   principal the IAM store holds policies for — the position AWS account root credentials
//!   are in. Such a request is allowed.
//! * **A principal holding an attachment this emulator cannot read.** An AWS-managed policy
//!   belongs to AWS rather than to this account, so the account's store may hold no document
//!   for it; refusing on a grant this emulator cannot see would deny access AWS permits. An
//!   explicit `Deny` in a document that CAN be read still refuses.
//!
//! An expired session credential speaks for nobody: it carries no document, so every action
//! it asks for falls to the default deny, and the refusal names that state rather than
//! quoting the key it presented back.

use std::time::SystemTime;

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::service_common::iam_authorization::{self as iam, Decision};
use ::smithy_server_runtime::OperationContext;

/// This service's IAM action prefix: an action is `swf:<OperationName>`, which is this
/// service's `arnNamespace` and its `sigv4Name` alike
/// (`smithy_query(query="service_info")`).
pub const ACTION_PREFIX: &str = "swf";

/// The resource IAM writes for a request that addresses no domain of this service at all.
pub const ANY_RESOURCE: &str = "*";

/// The wire error code of an authorization refusal, as the AWS "Common Errors" table names
/// it — what a client branches on for "not permitted".
pub const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The HTTP status that refusal travels with: 400, the status the AWS "Common Errors" table
/// gives `AccessDeniedException` and the one every client error of this `awsJson1_0` service
/// carries, so a refusal worded here and a fault a handler returns agree.
pub const ACCESS_DENIED_STATUS: u16 = 400;

/// What a refusal names as the principal of a request whose session credential has already
/// expired: that credential speaks for nobody, and the key it presented is not quoted back.
const EXPIRED_CREDENTIAL_PRINCIPAL: &str = "an expired session credential";

/// The request parameters this service publishes a condition key for, each as its dotted
/// path in the operation's input and the key it is published under.
///
/// SOURCE, for adding a row: the operation's own "Access Control" doc, which names the
/// parameter and the key together ("Constrain the `taskList.name` parameter by using a
/// `Condition` element with the `swf:taskList.name` key" —
/// `smithy_query(query="doc",shape="PollForActivityTask")`, and the same form on
/// `StartWorkflowExecution`, `PollForDecisionTask`, `ListOpenWorkflowExecutions`,
/// `ListClosedWorkflowExecutions`, `CountOpenWorkflowExecutions`,
/// `CountClosedWorkflowExecutions`, `CountPendingActivityTasks`,
/// `CountPendingDecisionTasks`, `RegisterActivityType`, `RegisterWorkflowType`, the
/// `Describe*`/`Deprecate*`/`Undeprecate*`/`Delete*` type operations and the decision
/// attributes). Each path is read out of the request body, so one table serves every
/// operation that carries that parameter rather than being restated per operation.
const CONDITION_KEYS: &[(&str, &str)] = &[
    ("activityType.name", "swf:activityType.name"),
    ("activityType.version", "swf:activityType.version"),
    ("defaultTaskList.name", "swf:defaultTaskList.name"),
    ("tagFilter.tag", "swf:tagFilter.tag"),
    ("taskList.name", "swf:taskList.name"),
    ("typeFilter.name", "swf:typeFilter.name"),
    ("typeFilter.version", "swf:typeFilter.version"),
    ("workflowType.name", "swf:workflowType.name"),
    ("workflowType.version", "swf:workflowType.version"),
];

/// The parameters only a TYPE REGISTRATION publishes a key for: "`name`: String constraint.
/// The key is `swf:name`. `version`: String constraint. The key is `swf:version`"
/// (`smithy_query(query="doc",shape="RegisterActivityType")`, and the same on
/// `RegisterWorkflowType`). On every other operation those members name something else — a
/// domain, a tag key — and publish no key; the type's own name travels inside
/// `workflowType`/`activityType` there, which [`CONDITION_KEYS`] covers.
const TYPE_REGISTRATION_KEYS: &[(&str, &str)] = &[("name", "swf:name"), ("version", "swf:version")];

/// The two operations [`TYPE_REGISTRATION_KEYS`] applies to.
const TYPE_REGISTRATIONS: &[&str] = &["RegisterActivityType", "RegisterWorkflowType"];

/// How many tags of a `tagList` publish a condition key: "the key is
/// `swf:tagList.member.N` … where N is the tag number from 0 to 4, inclusive", which is the
/// modelled `TagList` maximum of 5 (`smithy_query(query="shape",shape="TagList")`).
const TAG_LIST_KEYS: usize = 5;

/// One refused request: the sentence IAM states the refusal with, and nothing else — the
/// status and the error code are this module's constants.
#[derive(Debug, Clone)]
pub struct Denial {
    /// What the caller is told: who was refused, which action, on which resource, and which
    /// of IAM's rules refused it.
    pub message: String,
}

/// The principal a request speaks for, and everything the decision is made from.
#[derive(Debug, Clone)]
pub struct Caller {
    /// The principal's ARN, as `sts:GetCallerIdentity` reports it — what a refusal names.
    pub arn: String,
    /// Every spelling of the principal: the session ARN STS reports, and the ARN of the IAM
    /// role behind an assumed-role session.
    principals: Vec<String>,
    /// The identity-based policy documents in force on the principal.
    documents: Vec<String>,
    /// The permissions boundary in force on the principal, when it carries one whose document
    /// this emulator holds.
    boundary: Option<String>,
    /// Set when this request presents the account's own published credential, which holds no
    /// IAM policies (see the module docs).
    account_credential: bool,
    /// Set when the principal has a policy attached whose document the IAM store does not
    /// hold — an AWS-managed policy (see the module docs).
    unreadable_attachment: bool,
}

impl Caller {
    /// Whether nothing the identity-based decision found can refuse this caller once no
    /// readable document DENIES the action: the account's own credential, which holds no IAM
    /// policies, or a principal carrying a grant this emulator cannot read.
    fn identity_is_unbounded(&self) -> bool {
        self.account_credential || self.unreadable_attachment
    }

    /// Read what the IAM identity `identity_arn` names may do, through the IAM service's own
    /// accessors: the documents in force on it, whether it carries an attachment whose
    /// document this emulator cannot read, and the permissions boundary that caps it.
    fn read_policies_of(
        &mut self,
        store: &::service_com_amazonaws_iam_awsidentitymanagementv20100508::ComAmazonawsIamAwsidentitymanagementv20100508State,
        identity_arn: &str,
    ) {
        if let Some(policies) = store.principal_policies(identity_arn) {
            self.documents = policies.documents;
            // An attachment the collection resolved no document for is an entry of AWS's own
            // catalog this emulator does not carry: a grant it cannot read.
            self.unreadable_attachment = !policies.uncarried.is_empty();
        }
        self.boundary = store.permissions_boundary_document(identity_arn);
    }
}

/// The resource `ListDomains` is judged against: every domain of the account, which that
/// operation's own doc spells "`arn:aws:swf::AccountID:domain/*`, where *AccountID* is the
/// account ID, with no dashes" — so it carries no Region and the unprefixed `domain/`
/// segment, unlike the ARN of one domain.
#[must_use]
pub fn every_domain_resource() -> String {
    ::engine::emulator_arn(ACTION_PREFIX, "", "domain/*")
}

/// IAM's decision about this request: `None` for one it permits, and the refusal otherwise.
///
/// This is the ONE entry point the gate in front of the handlers takes
/// ([`super::request_pipeline`]), and it is taken BEFORE the operation runs, so a refused
/// request reads and writes nothing. Resolving the caller goes through STS's own
/// `resolve_caller`, which first materialises the session expiries the clock has already
/// made due — a write owed at the same instant whether or not anybody called, which is why a
/// REPORTING operation of this service takes this decision too.
pub fn decide<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    operation: &str,
    body: &[u8],
) -> Option<Denial> {
    let submitted: Option<::serde_json::Value> = ::serde_json::from_slice(body).ok();
    let region = crate::state::request_region(ctx);
    let resource = judged_resource(engine, operation, submitted.as_ref(), &region);
    let context = condition_context(operation, submitted.as_ref());
    let published: Vec<&str> = published_keys();
    authorize(
        &caller(engine, ctx),
        &iam::iam_action(ACTION_PREFIX, operation),
        &resource,
        &context,
        &published,
    )
    .err()
}

/// Whether the caller may take `decision`'s own pseudo-action in the domain `resource` names.
///
/// The decisions of a completed decision task are authorized "as if they were actual API
/// calls" (see the module docs): the action is `swf:<decisionType>` and the condition keys are
/// the ones that decision's attributes doc names. A decision type outside the modelled
/// enumeration is nothing this can judge, and is left to the operation's own validation.
#[must_use]
pub fn permits_decision(
    caller: &Caller,
    resource: &str,
    decision: &crate::ops::types::Decision,
) -> bool {
    let action = iam::iam_action(ACTION_PREFIX, &decision.decision_type);
    let context = decision_context(decision);
    let published: Vec<&str> = published_keys();
    authorize(caller, &action, resource, &context, &published).is_ok()
}

/// Whether the policies in force on `caller` let it perform `action` on `resource` with the
/// condition keys `context` carries.
fn authorize(
    caller: &Caller,
    action: &str,
    resource: &str,
    context: &[(String, String)],
    published: &[&str],
) -> Result<(), Denial> {
    // The principal spellings travel with the request because that is what a statement's
    // `Principal` element would be matched against; an identity-based document states no such
    // element, so the decision below rests on the action, the resource and the conditions.
    let request = iam::Request::new(action, resource, &caller.principals)
        .with_context(context)
        .with_published_keys(published);
    let documents = iam::prepare_documents(&caller.documents);
    let identity_said = iam::identity_decision_prepared(&documents, &request);
    // The decision is taken FIRST, so an explicit `Deny` in a document that CAN be read
    // refuses the request whatever else the principal carries — including a grant this
    // emulator cannot read, which only lifts the DEFAULT deny of a request no readable
    // statement allows (see the module docs).
    if identity_said == Decision::Denied {
        return Err(not_authorized(
            &caller.arn,
            action,
            resource,
            iam::IDENTITY_POLICY_EXPLICIT_DENY,
        ));
    }
    let granted = iam::is_allowed(identity_said, Decision::NotStated)
        || may_allow(&documents, action, resource)
        || caller.identity_is_unbounded();
    if !granted {
        return Err(not_authorized(
            &caller.arn,
            action,
            resource,
            &iam::no_identity_policy_allows(action),
        ));
    }
    // "A permissions boundary sets the maximum permissions that an identity-based policy can
    // grant" (IAM, permissions boundaries): a grant the boundary does not also allow is not a
    // permission the principal has. The account's own credential carries none.
    if let Some(boundary) = &caller.boundary {
        let boundary = iam::prepare_documents(::std::slice::from_ref(boundary));
        let reason = match iam::identity_decision_prepared(&boundary, &request) {
            Decision::Allowed => return Ok(()),
            // An explicit deny is a fact about the boundary document, so the refusal names
            // it; a boundary that merely states nothing withheld the grant the identity-based
            // policies gave.
            Decision::Denied => iam::PERMISSIONS_BOUNDARY_EXPLICIT_DENY.to_string(),
            Decision::NotStated => {
                if may_allow(&boundary, action, resource) {
                    return Ok(());
                }
                iam::no_permissions_boundary_allows(action)
            }
        };
        return Err(not_authorized(&caller.arn, action, resource, &reason));
    }
    Ok(())
}

/// Whether `documents` could allow `action` at all, asked only for a request judged against
/// [`ANY_RESOURCE`] — one that names no domain of this service, and so may still be about a
/// domain a statement is scoped to (see the module docs).
fn may_allow(documents: &[iam::PreparedDocument], action: &str, resource: &str) -> bool {
    resource == ANY_RESOURCE && iam::identity_may_allow_action(documents, action)
}

/// The refusal IAM states an authorization failure with: who was refused, which action, on
/// which resource, and which of IAM's rules refused it — the one sentence every authorizing
/// service in this tree words it as ([`iam::not_authorized_by_identity_policy`]). Every value
/// in it comes from the request and from the stored policies.
///
/// A request that names no domain of this service is judged against [`ANY_RESOURCE`], and the
/// sentence states no resource clause for it: there is nothing to name.
fn not_authorized(principal: &str, action: &str, resource: &str, reason: &str) -> Denial {
    let message = if resource == ANY_RESOURCE {
        format!("User: {principal} is not authorized to perform: {action} {reason}")
    } else {
        iam::not_authorized_by_identity_policy(principal, action, resource, reason)
    };
    Denial { message }
}

/// The ARN of the domain a request to `operation` addresses, which is what IAM judges the
/// call against (see the module docs).
fn judged_resource<Eng: Send + Sync + 'static>(
    engine: &Eng,
    operation: &str,
    submitted: Option<&::serde_json::Value>,
    region: &str,
) -> String {
    let member = |name: &str| {
        submitted
            .and_then(|body| body.get(name))
            .and_then(::serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
    };
    // A listing of the account's domains is judged against every domain of the account, the
    // resource that operation's own doc spells.
    if operation == "ListDomains" {
        return every_domain_resource();
    }
    // The tagging surface carries the domain as an ARN already, so the value IS the resource.
    if let Some(resource_arn) = member("resourceArn") {
        return resource_arn.to_string();
    }
    // Every domain-scoped operation names it in `domain`; the domain-level ones name it in
    // `name`.
    if let Some(domain) = member("domain").or_else(|| member("name")) {
        return crate::state::domain_arn(region, domain);
    }
    // A worker's or a decider's response carries only the `taskToken`, which is a handle on
    // one task of one run: the domain that task lives in is the domain the call acts in, and
    // it is read out of this service's own store rather than out of the request.
    if let Some(token) = member("taskToken") {
        if let Some(state) = crate::state::service_state(engine) {
            let held = crate::state::task_by_token(&state.lock(), token);
            if let Some(handle) = held {
                return crate::state::domain_arn(region, &handle.domain);
            }
        }
    }
    ANY_RESOURCE.to_string()
}

/// Every condition key this service publishes, whether or not this request carries a value
/// for each: the keys whose absence from the context means "the caller passed none" rather
/// than "this emulator does not model the key", which is what gives IAM's set qualifiers
/// their empty-set reading.
fn published_keys() -> Vec<&'static str> {
    CONDITION_KEYS
        .iter()
        .chain(TYPE_REGISTRATION_KEYS)
        .map(|(_, key)| *key)
        .collect()
}

/// The condition keys a request to `operation` carries values for, as `(key, value)` pairs.
///
/// The values come out of the request's own body at the path the key is named after, which on
/// this protocol is the operation's input as JSON; a body that is not a JSON document at all
/// carries no parameter this can bind.
fn condition_context(
    operation: &str,
    submitted: Option<&::serde_json::Value>,
) -> Vec<(String, String)> {
    let Some(body) = submitted else {
        return Vec::new();
    };
    let mut context: Vec<(String, String)> = Vec::new();
    for (path, key) in CONDITION_KEYS {
        if let Some(value) = at_path(body, path) {
            context.push(((*key).to_string(), value));
        }
    }
    // The type registrations publish their own `name` and `version` (see
    // [`TYPE_REGISTRATION_KEYS`]).
    if TYPE_REGISTRATIONS.contains(&operation) {
        for (path, key) in TYPE_REGISTRATION_KEYS {
            if let Some(value) = at_path(body, path) {
                context.push(((*key).to_string(), value));
            }
        }
    }
    context.extend(tag_list_context(body.get("tagList")));
    context
}

/// The condition keys one `decision` of a completed decision task carries values for.
///
/// Each decision's own attributes doc names them, and they are the same paths the operations
/// publish: the activity type and task list of a `ScheduleActivityTask`, the workflow type,
/// task list and tags of a `StartChildWorkflowExecution`, and the version, task list and tags
/// of a `ContinueAsNewWorkflowExecution`, whose `workflowTypeVersion` member is published as
/// `swf:workflowType.version` ("`workflowType.version`: String constraint. The key is
/// `swf:workflowType.version`" — `smithy_query(query="doc",
/// shape="ContinueAsNewWorkflowExecutionDecisionAttributes")`). The decisions whose doc says
/// "You cannot use an IAM policy to constrain this action's parameters" carry none.
fn decision_context(decision: &crate::ops::types::Decision) -> Vec<(String, String)> {
    let mut context: Vec<(String, String)> = Vec::new();
    if let Some(attributes) = &decision.schedule_activity_task_decision_attributes {
        bind(
            &mut context,
            "swf:activityType.name",
            Some(&attributes.activity_type.name),
        );
        bind(
            &mut context,
            "swf:activityType.version",
            Some(&attributes.activity_type.version),
        );
        bind(
            &mut context,
            "swf:taskList.name",
            attributes.task_list.as_ref().map(|list| &list.name),
        );
    }
    if let Some(attributes) = &decision.start_child_workflow_execution_decision_attributes {
        bind(
            &mut context,
            "swf:workflowType.name",
            Some(&attributes.workflow_type.name),
        );
        bind(
            &mut context,
            "swf:workflowType.version",
            Some(&attributes.workflow_type.version),
        );
        bind(
            &mut context,
            "swf:taskList.name",
            attributes.task_list.as_ref().map(|list| &list.name),
        );
        context.extend(tags_context(attributes.tag_list.as_deref()));
    }
    if let Some(attributes) = &decision.continue_as_new_workflow_execution_decision_attributes {
        bind(
            &mut context,
            "swf:workflowType.version",
            attributes.workflow_type_version.as_ref(),
        );
        bind(
            &mut context,
            "swf:taskList.name",
            attributes.task_list.as_ref().map(|list| &list.name),
        );
        context.extend(tags_context(attributes.tag_list.as_deref()));
    }
    context
}

/// Bind `value` to `key` in `context`, unless the decision carries no value for it: an
/// absent or empty parameter is not a value a condition can be decided against.
fn bind(context: &mut Vec<(String, String)>, key: &str, value: Option<&String>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        context.push((key.to_string(), value.clone()));
    }
}

/// The string at a dotted `path` of the submitted body, and `None` for a member that is
/// absent, is not a string, or is empty — none of which is a value a condition can be
/// decided against.
fn at_path(body: &::serde_json::Value, path: &str) -> Option<String> {
    let mut current = body;
    for segment in path.split('.') {
        current = current.get(segment)?;
    }
    current
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// The tag keys a submitted `tagList` publishes, read off the JSON body.
fn tag_list_context(tag_list: Option<&::serde_json::Value>) -> Vec<(String, String)> {
    let tags: Vec<String> = tag_list
        .and_then(::serde_json::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(::serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    tags_context(Some(&tags))
}

/// One `(key, value)` pair per tag of a run's `tagList`, under both spellings the model's own
/// docs give that key: `swf:tagList.member.<N>` ("the key is `swf:tagList.member.0`" —
/// `StartWorkflowExecution`) and `swf:tagList.<N>` ("the key is `swf:tagList.N` where N is
/// the tag number from 0 to 4, inclusive" — `StartChildWorkflowExecution`). Only the first
/// [`TAG_LIST_KEYS`] tags publish a key, which is every tag the modelled `TagList` admits.
fn tags_context(tags: Option<&[String]>) -> Vec<(String, String)> {
    let mut context: Vec<(String, String)> = Vec::new();
    for (index, tag) in tags.unwrap_or_default().iter().take(TAG_LIST_KEYS).enumerate() {
        if tag.is_empty() {
            continue;
        }
        context.push((format!("swf:tagList.member.{index}"), tag.clone()));
        context.push((format!("swf:tagList.{index}"), tag.clone()));
    }
    context
}

/// The principal this request speaks for, with the identity-based policies in force on it.
///
/// `pub` because the decisions of a completed decision task are authorized against the same
/// principal as the call that carried them ([`permits_decision`]), so that operation resolves
/// the caller once and asks about each decision.
pub fn caller<Eng: Send + Sync + 'static>(engine: &Eng, ctx: &OperationContext<'_>) -> Caller {
    let access_key_id = ::engine::extract_akid(&ctx.parts().headers);
    let identity = match sts_store::service_state(engine) {
        Some(sts) => sts_store::resolve_caller(
            &mut sts.lock(),
            &access_key_id,
            SystemTime::now(),
            ctx.credential_store(),
        ),
        // No STS store on this engine: the only identity a request can present is the
        // account's own published credential.
        None => Ok(sts_store::ambient_identity()),
    };
    let identity = match identity {
        Ok(identity) => identity,
        // The session credential has expired, so it speaks for nobody: no documents, no
        // principal spelling, and every action it asks for falls to the default deny. The key
        // id it presented is NOT quoted back — this module echoes no value of the request.
        Err(_expired) => {
            return Caller {
                arn: EXPIRED_CREDENTIAL_PRINCIPAL.to_string(),
                principals: Vec::new(),
                documents: Vec::new(),
                boundary: None,
                account_credential: false,
                unreadable_attachment: false,
            };
        }
    };

    let mut caller = Caller {
        account_credential: identity.arn == sts_store::ambient_identity().arn,
        principals: vec![identity.arn.clone()],
        arn: identity.arn,
        documents: Vec::new(),
        boundary: None,
        unreadable_attachment: false,
    };
    let Some(iam) = iam_store::service_state(engine) else {
        return caller;
    };
    let store = iam.lock();
    // A LONG-TERM access key: STS's store holds SESSIONS, so its answer for a key it never
    // minted is the account's ambient identity — but IAM's store maps an access key id to the
    // user that owns it (`access_keys`, the map IAM's own `GetUser` resolves a caller
    // through), so a request signed with one speaks for THAT user and is judged on the user's
    // policies rather than served as the account. A key the IAM store does not hold either
    // really is the account's own published credential.
    if caller.account_credential {
        if let Some(user) = store
            .access_keys
            .get(&access_key_id)
            .and_then(|record| store.users.get(&record.user_key))
        {
            caller.account_credential = false;
            caller.arn = user.arn.clone();
            caller.principals = vec![user.arn.clone()];
        }
    }
    if let Some(role_name) = ::service_common::iam_role::assumed_role_session_role_name(&caller.arn)
    {
        // An assumed-role session's permissions are the ROLE's, and the role is addressed by
        // the ARN the account holds it under — which carries its PATH, where the session ARN
        // does not.
        if let Some(held) = store.roles.get(&iam_store::name_key(role_name)) {
            let role_arn = held.arn.clone();
            caller.principals.push(role_arn.clone());
            caller.read_policies_of(&store, &role_arn);
        }
    } else if ::service_common::iam_role::user_name(&caller.arn).is_some() {
        // An IAM user's permissions are its own, under the ARN it was resolved by.
        let user_arn = caller.arn.clone();
        caller.read_policies_of(&store, &user_arn);
    }
    caller
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the refusal names the principal, the action, the resource the request addressed
    /// and which of IAM's rules refused — every part taken from the request and the stored
    /// policies — and it names no resource for a request that addresses none.
    #[test]
    fn the_refusal_names_the_principal_the_action_and_the_resource() {
        let principal = format!(
            "arn:aws:sts::{}:assumed-role/reader/probe",
            ::engine::emulator_account_id()
        );
        let domain = crate::state::domain_arn("us-east-1", "probed");
        // (case, the operation, the resource it addressed, the clause the sentence carries)
        let rows: &[(&str, &str, &str, String)] = &[
            (
                "a call that names no domain of this service",
                "RespondActivityTaskFailed",
                ANY_RESOURCE,
                String::new(),
            ),
            (
                "a call addressed to one domain",
                "DescribeWorkflowExecution",
                &domain,
                format!(" on resource: {domain}"),
            ),
        ];
        for (case, operation, resource, clause) in rows {
            let action = iam::iam_action(ACTION_PREFIX, operation);
            for reason in [
                iam::IDENTITY_POLICY_EXPLICIT_DENY.to_string(),
                iam::no_identity_policy_allows(&action),
            ] {
                let refused = not_authorized(&principal, &action, resource, &reason);
                assert_eq!(
                    refused.message,
                    format!(
                        "User: {principal} is not authorized to perform: {action}{clause} {reason}"
                    ),
                    "case {case:?}: expected IAM's wording, got {:?}",
                    refused.message
                );
            }
        }
    }

    /// RULE: a request's own parameters are bound as the condition keys their paths name,
    /// whichever operation carries them, and a parameter the request does not carry binds
    /// nothing.
    #[test]
    fn the_request_parameters_are_bound_as_condition_keys() {
        let body = ::serde_json::json!({
            "domain": "probed",
            "taskList": { "name": "deciders" },
            "workflowType": { "name": "order", "version": "2.0" },
            "tagFilter": { "tag": "blue" },
            "tagList": ["one", ""],
        });
        let context = condition_context("StartWorkflowExecution", Some(&body));
        for (key, value) in [
            ("swf:taskList.name", "deciders"),
            ("swf:workflowType.name", "order"),
            ("swf:workflowType.version", "2.0"),
            ("swf:tagFilter.tag", "blue"),
            ("swf:tagList.member.0", "one"),
            ("swf:tagList.0", "one"),
        ] {
            assert!(
                context.contains(&(key.to_string(), value.to_string())),
                "case {key:?}: expected the parameter bound as {value:?}, got {context:?}"
            );
        }
        for key in [
            "swf:activityType.name",
            "swf:name",
            "swf:tagList.member.1",
            "swf:typeFilter.name",
        ] {
            assert!(
                !context.iter().any(|(bound, _)| bound == key),
                "case {key:?}: a parameter the request does not carry binds nothing, got \
                 {context:?}"
            );
        }
        // The two type registrations publish their own `name` and `version`; no other
        // operation does.
        let registration = ::serde_json::json!({
            "domain": "probed",
            "name": "ship",
            "version": "1.1",
        });
        let registered = condition_context("RegisterActivityType", Some(&registration));
        assert!(
            registered.contains(&("swf:name".to_string(), "ship".to_string()))
                && registered.contains(&("swf:version".to_string(), "1.1".to_string())),
            "a type registration publishes its own name and version, got {registered:?}"
        );
        let described = condition_context("DescribeDomain", Some(&registration));
        assert!(
            !described.iter().any(|(key, _)| key == "swf:name"),
            "only a type registration publishes swf:name, got {described:?}"
        );
    }
}
