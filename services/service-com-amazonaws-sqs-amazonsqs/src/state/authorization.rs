// SPDX-License-Identifier: CC0-1.0

//! Whether the policies in force let a request act on the queue it addresses, and what a
//! queue's `Policy` attribute has to look like to be accepted at all.
//!
//! A queue's `Policy` is a RESOURCE-BASED policy, so every call that acts on a queue is
//! decided the way AWS decides one: against the calling principal's identity-based
//! policies and the queue's own document, at the instant of the call. A policy just
//! written grants immediately and one just cleared stops granting immediately, because
//! nothing is cached — the document is read out of the queue record the write left behind.
//!
//! The pieces, each held in exactly one place:
//!
//! 1. **who** — the principal the request's access key id speaks for, read from the SAME
//!    place `sts:GetCallerIdentity` answers from, so the principal a refusal blames is the
//!    one the caller reads back from STS for the credentials it signed with;
//! 2. **what it may do** — the identity-based documents the IAM store holds for that
//!    principal (its inline policies and the default version of each managed policy
//!    attached to it), read through IAM's own
//!    [`principal_policies`](iam_store::ComAmazonawsIamAwsidentitymanagementv20100508State::principal_policies)
//!    accessor so this service sees exactly what IAM's handlers wrote, plus the
//!    permissions boundary that caps them;
//! 3. **the decision** — [`::service_common::iam_authorization`], the tree's ONE
//!    evaluation of policy documents against `(action, resource, principal)`, so this
//!    service and every other one handed the same documents decide alike.
//!
//! ## The rule
//!
//! In IAM's own order: an explicit `Deny` about the request — in the queue's policy or in
//! an identity-based document — refuses, whatever any grant says. Otherwise the request
//! needs a grant: an `Allow` about it in the caller's identity-based policies, or one in
//! the queue's policy that names the CALLER, and (where the principal carries one) a
//! permissions boundary that also allows it. With neither grant the request is refused —
//! IAM's implicit deny, naming the document that withheld the grant: the boundary where the
//! identity-based policies did allow the call, and those policies where nothing allowed it
//! at all — and the operation has no effect.
//!
//! A call that acts on SEVERAL queues, or performs several actions on one, is decided once
//! per (action, queue) pair, each against that queue's own policy: a composite grant is
//! needed, so a caller holding part of it is refused, and the refusal names the action and
//! the queue whose grant was missing ([`denied`] and [`denied_under_all`]).
//!
//! A statement that names the ACCOUNT rather than the caller (the account's root ARN, or
//! the bare account id that stands for it) delegates to the account rather than granting:
//! "you must also attach an identity-based policy" to the principal. So the account
//! spellings decide a `Deny` — which covers every principal of the account — and never
//! make a grant on their own.
//!
//! ## Which resource a call is decided against
//!
//! A call that acts on a queue is decided against that queue's ARN, and its own `Policy` is
//! in force as the resource-based document. Two kinds of call have no such queue:
//!
//! * one that acts on the account's queue namespace rather than on a queue — the LISTING of
//!   the account's queues, which names none — is decided against the account-level resource
//!   [`account_resource`], so a grant naming a particular queue does not cover it and no
//!   queue's own policy can authorize it: there is no queue the call is about for a
//!   resource-based document to be attached to;
//! * one that CREATES a queue is decided against the ARN of the queue it names, with no
//!   resource-based document: the queue does not exist yet, so there is none to read, and
//!   the grant has to come from the caller's identity-based policies.
//!
//! Beside the action and the resource, a request publishes the TAGS it writes
//! (`aws:RequestTag/<key>` and `aws:TagKeys`, [`attached_tag_context`] and
//! [`removed_tag_context`]), so a grant conditioned on which tags a call may attach or
//! remove is decided from the call's own tag member.
//!
//! ## The two callers that are not IAM principals
//!
//! * **The account's own published credential**, which is the position AWS account root
//!   credentials are in: the IAM store holds no policies for it, and the queue's owner has
//!   full control of it, so such a request is allowed — while an explicit `Deny` in the
//!   queue's policy still refuses it.
//! * **A principal holding an attachment this emulator cannot read.** An AWS-managed
//!   policy is owned by AWS, not by the account, so the account's store holds no document
//!   for it. What it grants is unknown here and refusing on evidence this emulator does
//!   not have would deny access AWS permits, so such a principal is allowed where the
//!   readable documents neither grant nor deny; an explicit `Deny` in a document that IS
//!   held still refuses, because no grant overturns one.
//!
//! An expired session credential speaks for nobody: it carries no documents and no
//! principal spelling, so every action it asks for is refused.
//!
//! Resolving the caller goes through STS's own `resolve_request_caller`, which
//! materialises the session expiries the clock has already made due before it answers.
//! That write is owed at the same instant whether or not anybody called, which is why a
//! REPORTING operation (`GetQueueAttributes`, `ListQueueTags`) may make this decision:
//! what a later caller sees is unchanged by the read itself.

use std::time::SystemTime;

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;
use ::service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_store;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::service_common::iam_authorization::{self as iam, Decision};

/// This service's IAM action prefix: an action is `sqs:<ActionName>`, which is also this
/// service's `arnNamespace` and signing name ([`super::ARN_SERVICE`]).
pub const ACTION_PREFIX: &str = super::ARN_SERVICE;

/// Every action name an Amazon SQS policy may name: this service's own action names, which
/// is the one list the crate keeps ([`super::ACTION_NAMES`], the operations
/// `smithy_query(query="list_operations")` reports and the set `AddPermission`'s `Actions`
/// is taken from), MINUS the batch names.
///
/// A batch action is not a name a policy states: "specifying `SendMessage`,
/// `DeleteMessage`, or `ChangeMessageVisibility` for `ActionName.n` also grants
/// permissions for the corresponding batch versions of those actions"
/// (`AddPermissionRequest$Actions`), which is also how a batch call is AUTHORIZED here
/// ([`BATCH_ACTIONS`]) — so the batch names name no action a statement can grant or deny,
/// and a document naming one is refused the way an unknown action is.
///
/// A statement's `Action` is compared against this list, and nothing narrower: how far a
/// grant REACHES — whether a cross-account principal is served by it — is the evaluator's
/// question at call time, not a reason to refuse the document a caller stores.
pub fn policy_action_names() -> Vec<&'static str> {
    super::ACTION_NAMES
        .iter()
        .copied()
        .filter(|name| !BATCH_ACTIONS.iter().any(|(batch, _)| batch == name))
        .collect()
}

/// The batch operations and the action each of them is authorized under.
///
/// "Specifying `SendMessage`, `DeleteMessage`, or `ChangeMessageVisibility` for
/// `ActionName.n` also grants permissions for the corresponding batch versions of those
/// actions: `SendMessageBatch`, `DeleteMessageBatch`, and `ChangeMessageVisibilityBatch`"
/// (`smithy_query(query="doc",shape="AddPermissionRequest",member="Actions")`), so a batch
/// call is decided against the action its single-message sibling carries.
const BATCH_ACTIONS: &[(&str, &str)] = &[
    ("SendMessageBatch", "SendMessage"),
    ("DeleteMessageBatch", "DeleteMessage"),
    (
        "ChangeMessageVisibilityBatch",
        "ChangeMessageVisibility",
    ),
];

/// The actions a message move task performs on its SOURCE queue, in the order it performs
/// them: starting the task on that queue, then taking each message out of it — the receive
/// and the delete the task does on the caller's behalf. A move needs a grant for every one
/// of them on that queue ([`denied_under_all`]).
pub const MESSAGE_MOVE_SOURCE_ACTIONS: &[&str] =
    &["StartMessageMoveTask", "ReceiveMessage", "DeleteMessage"];

/// The actions a message move task performs on its DESTINATION queue: the send that
/// delivers each moved message into it.
pub const MESSAGE_MOVE_DESTINATION_ACTIONS: &[&str] = &["SendMessage"];

/// The IAM action an operation of this service is authorized under: `sqs:<ActionName>`,
/// with a batch operation decided under its single-message sibling's action (see
/// [`BATCH_ACTIONS`]).
pub fn action_for(operation: &str) -> String {
    let name = BATCH_ACTIONS
        .iter()
        .find(|(batch, _)| *batch == operation)
        .map_or(operation, |(_, single)| *single);
    format!("{ACTION_PREFIX}:{name}")
}

/// The condition key family that carries one tag of the calling principal, which is the
/// only `aws:` key this emulator can answer for a direct caller ("aws:PrincipalTag/tag-key",
/// IAM's global condition keys).
const PRINCIPAL_TAG_PREFIX: &str = "aws:PrincipalTag/";

/// The global condition keys that name the calling PRINCIPAL itself, which this gate knows
/// exactly: "aws:PrincipalArn — the ARN of the principal that made the request" and
/// "aws:PrincipalAccount — the account the principal belongs to".
/// "For IAM roles, the request context returns the ARN of the role, not the ARN of the user
/// that assumed the role" (`aws:PrincipalArn`, IAM's global condition keys), so a request
/// signed by an assumed-role session answers that key with the ROLE's ARN — the identity
/// whose policies are in force — while the ARN a refusal names stays the session's, which is
/// what STS reports for that credential.
const PRINCIPAL_ARN_KEY: &str = "aws:PrincipalArn";
const PRINCIPAL_ACCOUNT_KEY: &str = "aws:PrincipalAccount";

/// "aws:SecureTransport — whether the request was sent using SSL": the emulator's data
/// plane is served over TLS, so every request that reaches a handler came that way.
const SECURE_TRANSPORT_KEY: &str = "aws:SecureTransport";

/// The keys that name the resource a call was made ON BEHALF OF: "aws:SourceArn — used to
/// compare the Amazon Resource Name (ARN) of the resource making a service-to-service
/// request" and the account that resource belongs to.
///
/// A client's OWN request is made for no other resource, so it carries neither — which is a
/// value this gate knows rather than one it cannot answer, and is why both are published. A
/// call another service of this emulator makes as its own service principal IS made for one
/// of that service's resources, and the credential it presents is recorded with that resource
/// ([`super::service_delivery::delivering_service`]), so for such a call both keys are
/// answered from that record: a grant to a service principal pinned by the resource it acts
/// for is exactly the shape a queue policy admits a notification fan-out with.
const SOURCE_ARN_KEY: &str = "aws:SourceArn";
const SOURCE_ACCOUNT_KEY: &str = "aws:SourceAccount";

/// The value that key carries, as IAM's boolean literals spell it.
const SECURE_TRANSPORT_VALUE: &str = "true";

/// The keys that say WHAT KIND of principal made the request: "aws:PrincipalIsAWSService —
/// indicates whether the call to your resource is being made directly by an AWS service
/// principal", and "aws:PrincipalServiceName — the service principal name" of that service.
///
/// Both are answered for every request this gate decides, from the one thing about a request
/// a client cannot choose for itself — the credential it presents: a call another service of
/// this emulator makes as its own service principal is recorded under that credential
/// ([`super::service_delivery::delivering_service`]), and every other call is a client's own
/// request to this service's API. So the first key always carries a value, and the second
/// carries one only where a service principal made the call, which is IAM's own reading of
/// it.
const PRINCIPAL_IS_AWS_SERVICE_KEY: &str = "aws:PrincipalIsAWSService";
const PRINCIPAL_SERVICE_NAME_KEY: &str = "aws:PrincipalServiceName";

/// "aws:ViaAWSService — whether an AWS service makes a request to another service on your
/// behalf", which is a different question from the one above: there the service is the
/// principal, here it is carrying a PRINCIPAL's identity forward into a second call.
///
/// Nothing of this emulator does that: a call another service makes is made as its own
/// service principal and under its own credential, never as the caller that asked it for
/// something. So every request this gate decides carries `false`.
const VIA_AWS_SERVICE_KEY: &str = "aws:ViaAWSService";

/// The boolean literals those keys carry.
const PRINCIPAL_IS_AWS_SERVICE_TRUE: &str = "true";
const PRINCIPAL_IS_AWS_SERVICE_FALSE: &str = "false";

/// "aws:RequestedRegion — the AWS Region that was called in the request", which for a call
/// that has arrived is the region its own credential scope names ([`super::request_region`]):
/// a fact about the request, so the gate answers it exactly.
const REQUESTED_REGION_KEY: &str = "aws:RequestedRegion";

/// The keys that describe the NETWORK PATH a request took to a VPC endpoint of this service:
/// the endpoint it came through, the VPC that endpoint belongs to, and the private address
/// inside it.
///
/// Nothing reaches this emulator through a VPC endpoint, so a request it decides carries no
/// value for any of them — a fact about this emulator rather than a key it cannot answer,
/// which is why all three are published with no value.
const SOURCE_VPC_ENDPOINT_KEY: &str = "aws:SourceVpce";
const SOURCE_VPC_KEY: &str = "aws:SourceVpc";
const VPC_SOURCE_IP_KEY: &str = "aws:VpcSourceIp";

/// The keys that name the ORGANIZATION the calling principal's account belongs to:
/// "aws:PrincipalOrgID — the identifier of the organization in AWS Organizations to which
/// the requesting principal belongs" and `aws:PrincipalOrgPaths`, the path to it.
///
/// Which organization an account belongs to is AWS Organizations' own answer, so the first
/// key is read from that service's store ([`organization_context`]): it carries that
/// organization's id, and no value at all while the account belongs to none — which is
/// published, so a clause over it is decided from its absence (a negated comparison and an
/// `IfExists` spelling hold, a plain comparison matches nothing) rather than left undecided.
///
/// `aws:PrincipalOrgPaths` carries the path through the organization's hierarchy to the
/// account, and only an organization's MANAGEMENT account can read that hierarchy, so for a
/// member account there is no path to answer with: the key is published with no value, like
/// the two `aws:Source…` keys.
const PRINCIPAL_ORG_ID_KEY: &str = "aws:PrincipalOrgID";
const PRINCIPAL_ORG_PATHS_KEY: &str = "aws:PrincipalOrgPaths";

/// The keys that name the OWNER of the resource a call ACTS ON, which are the keys the
/// principal ones above are compared against: "aws:ResourceAccount — the identifier of the
/// AWS account that owns the resource being accessed" and "aws:ResourceOrgID — the
/// identifier of the organization in AWS Organizations the resource being accessed belongs
/// to" (IAM's global condition keys).
///
/// This gate ANSWERS both, because it knows both: the queue a call acts on is named by its
/// own ARN, whose account segment is the account that owns it, and which organization THAT
/// account belongs to is the same answer AWS Organizations gives for it
/// ([`account_organization`]) — so the two sides of a perimeter comparison are read from one
/// source and cannot disagree. Answering them is what lets a statement write one side as a
/// literal and the other as the `${aws:ResourceOrgID}` POLICY VARIABLE and still be decided,
/// rather than left undecided, which withholds a grant and refuses on evidence nothing
/// established.
///
/// A resource whose owning account belongs to no organization carries no value for the
/// second key, which is published, so a clause over it is decided from its absence rather
/// than left undecided — the same reading [`PRINCIPAL_ORG_ID_KEY`] gets.
const RESOURCE_ACCOUNT_KEY: &str = "aws:ResourceAccount";
const RESOURCE_ORG_ID_KEY: &str = "aws:ResourceOrgID";

/// The condition key carrying every tag KEY a request WRITES ("aws:TagKeys — compares the
/// tag keys in a request with the keys that you specify in the policy"), multi-valued, so a
/// policy decides it under one of IAM's set qualifiers (`ForAllValues:`/`ForAnyValue:`). A
/// request publishes one value of it per key it writes ([`attached_tag_context`],
/// [`removed_tag_context`]).
const TAG_KEYS_KEY: &str = "aws:TagKeys";

/// The condition key FAMILY carrying the VALUE a request writes under one tag key
/// ("aws:RequestTag/tag-key — compares the tag key-value pair that was passed in the
/// request"), written up to and including the separator its members are named after it by,
/// which is how a whole family is published.
const REQUEST_TAG_PREFIX: &str = "aws:RequestTag/";

/// The condition keys this service MODELS, which is what makes a statement conditioned on
/// one of them decidable even where the request carries no value for it.
///
/// The families and keys are the ones the gate can answer exactly, each either from the
/// request, from the credential it presents or from the state that OWNS the answer: the
/// calling principal's tags (the gate reads every tag the principal carries, so a key of that
/// family the context does not carry is a tag the principal really does not have — which is
/// what IAM's `Null` operator asks), the principal's own ARN and account, what KIND of
/// principal made the call and whether a service made it on that principal's behalf
/// ([`PRINCIPAL_IS_AWS_SERVICE_KEY`], [`VIA_AWS_SERVICE_KEY`]), the organization it belongs
/// to ([`PRINCIPAL_ORG_ID_KEY`]), the account and the organization that OWN the resource the
/// call acts on ([`RESOURCE_ACCOUNT_KEY`]), the region the request addressed, whether it came
/// over TLS,
/// the network path it did not come through ([`SOURCE_VPC_ENDPOINT_KEY`]), the two
/// `aws:Source…` keys a caller's own request never carries, and the tags the request
/// WRITES — every operation of this service knows exactly which tags its request writes, and
/// an operation that writes none carries no value for either tag key, which is a fact about
/// the request rather than a key this emulator cannot answer. No other `aws:` key is
/// published: a key this emulator does not model leaves the statement that names it
/// undecided, which is the fail-closed reading the shared evaluator takes.
const PUBLISHED_CONDITION_KEYS: &[&str] = &[
    PRINCIPAL_TAG_PREFIX,
    PRINCIPAL_ARN_KEY,
    PRINCIPAL_ACCOUNT_KEY,
    PRINCIPAL_IS_AWS_SERVICE_KEY,
    PRINCIPAL_SERVICE_NAME_KEY,
    VIA_AWS_SERVICE_KEY,
    PRINCIPAL_ORG_ID_KEY,
    PRINCIPAL_ORG_PATHS_KEY,
    RESOURCE_ACCOUNT_KEY,
    RESOURCE_ORG_ID_KEY,
    REQUESTED_REGION_KEY,
    SECURE_TRANSPORT_KEY,
    SOURCE_VPC_ENDPOINT_KEY,
    SOURCE_VPC_KEY,
    VPC_SOURCE_IP_KEY,
    SOURCE_ARN_KEY,
    SOURCE_ACCOUNT_KEY,
    REQUEST_TAG_PREFIX,
    TAG_KEYS_KEY,
];

/// The condition values the tags a request ATTACHES publish about it: one
/// `aws:RequestTag/<key>` holding the value written under that key, and one [`TAG_KEYS_KEY`]
/// value per key written — a multi-valued key is passed as one pair per value, which is how
/// the shared evaluator reads one.
///
/// What a grant conditioned on the tags a create or a tagging call carries is decided
/// against, so a condition over them is read off the request's own tag member rather than
/// left undecided.
pub fn attached_tag_context<'a>(
    tags: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<(String, String)> {
    tags.into_iter()
        .flat_map(|(key, value)| {
            [
                (format!("{REQUEST_TAG_PREFIX}{key}"), value.to_string()),
                (TAG_KEYS_KEY.to_string(), key.to_string()),
            ]
        })
        .collect()
}

/// The condition values the tag KEYS a request REMOVES publish about it: one
/// [`TAG_KEYS_KEY`] value per key.
///
/// A removal names keys alone — "aws:TagKeys … the tag keys in a request" — so it publishes
/// no `aws:RequestTag/<key>`: there is no value being written under any of them.
pub fn removed_tag_context<'a>(
    keys: impl IntoIterator<Item = &'a str>,
) -> Vec<(String, String)> {
    keys.into_iter()
        .map(|key| (TAG_KEYS_KEY.to_string(), key.to_string()))
        .collect()
}

/// The ARN of an account's root user, the spelling that stands for the whole account in a
/// resource policy's `Principal` element — and the form a bare account id is stored as
/// ([`normalised_policy`]).
pub fn account_root_arn(account: &str) -> String {
    format!("arn:aws:iam::{account}:root")
}

/// The ACCOUNT-level resource of this service in `region`:
/// `arn:aws:sqs:<region>:<account>:`, the queue namespace itself with no queue named in it.
///
/// An action that acts on no queue of its own — a LISTING of the account's queues, which
/// names none — is taken on that namespace rather than on a queue, so a grant naming a
/// particular queue does not cover it while one over the namespace (`…:*`) does. It is the
/// queue ARN form with an empty queue part ([`super::queue_arn`]), so the account segment
/// comes from the one authority every ARN of this crate is built through.
pub fn account_resource(region: &str) -> String {
    super::queue_arn(region, "")
}

/// How many characters an AWS account id has, which is what makes a bare `Principal`
/// value one ("a 12-digit account ID").
const ACCOUNT_ID_LENGTH: usize = 12;

/// Whether `value` is a bare AWS account id: twelve digits and nothing else.
fn is_account_id(value: &str) -> bool {
    value.len() == ACCOUNT_ID_LENGTH && value.chars().all(|character| character.is_ascii_digit())
}

/// The principal a request speaks for, and everything the decision is made from.
#[derive(Debug, Clone, Default)]
pub struct Caller {
    /// The principal's ARN, as `sts:GetCallerIdentity` reports it — what a refusal names.
    pub arn: String,
    /// The principal's own ID, as `sts:GetCallerIdentity` reports it under `UserId`: an
    /// IAM user's `UserId`, or `<role id>:<session name>` for an assumed-role session.
    /// What identifies the CALLER rather than its account, which is what a message
    /// records about its sender.
    pub principal_id: String,
    /// The account the principal belongs to.
    pub account: String,
    /// Every spelling of the principal a resource policy may name IT by: the ARN STS
    /// reports, and the ARN of the IAM role behind an assumed-role session.
    pub principals: Vec<String>,
    /// The spellings that name the ACCOUNT the principal belongs to rather than the
    /// principal: they decide a deny and never grant (see the module docs).
    pub account_principals: Vec<String>,
    /// The identity-based policy documents in force on the principal.
    pub documents: Vec<String>,
    /// The permissions boundary document in force on the principal, when it carries one
    /// this emulator can read, as the IAM store resolves it
    /// ([`iam_store::ComAmazonawsIamAwsidentitymanagementv20100508State::permissions_boundary_document`]).
    pub boundary: Option<String>,
    /// The condition keys this call can answer for: the `aws:PrincipalTag/<key>` of every
    /// tag the calling principal carries, and the keys that name the principal itself (see
    /// [`condition_context`]).
    pub context: Vec<(String, String)>,
    /// Set when this request presents the account's own published credential, which holds
    /// no IAM policies (see the module docs).
    pub account_credential: bool,
    /// Set when the principal carries a policy whose document the IAM store does not hold
    /// — an AWS-managed policy (see the module docs).
    pub unreadable_attachment: bool,
}

/// Why a request was refused, worded as IAM words that decision: who was refused, which
/// action, on which resource, and which document withheld the grant.
///
/// The reasons are the different facts about the policies in force, which AWS states
/// differently because they need different fixes ("Troubleshoot access denied error
/// messages", IAM User Guide): an explicit deny names the KIND of document it is in, and an
/// implicit one names the action no policy allows. Every value in the message comes from
/// the request, the caller's credential and the stored documents; the action is named in
/// the lower case Amazon SQS words a refusal in ([`reported_action`]).
fn not_authorized(principal: &str, action: &str, resource: &str, reason: &str) -> String {
    format!("User: {principal} is not authorized to perform: {action} on resource: {resource} {reason}")
}

/// The action as a refusal of this service NAMES it: lower case throughout.
///
/// IAM compares a policy's action names case-insensitively, so the case a refusal reports
/// is a wording choice rather than part of the decision — and the wording is the service's:
/// the recorded refusals of this service name the action case-folded (`sqs:sendmessage`),
/// whatever case the policy and the model spell it in.
///
/// The spelling is the workspace's one
/// ([`::service_common::iam_authorization::reported_action`], whose table of the namespaces
/// worded that way carries this service), so a call this gate refuses and the same call
/// CloudFormation reports as refused under a stack's service role name one action.
fn reported_action(action: &str) -> String {
    ::service_common::iam_authorization::reported_action(action)
}

/// The reason an IMPLICIT deny states: within one account the permission a principal is
/// missing is its own, so what the refusal names is the action no policy allows it.
fn implicit_deny(named_action: &str) -> String {
    format!("because no identity-based policy allows the {named_action} action")
}

/// The reason an implicit deny states when the identity-based policies DID allow the
/// call and the permissions boundary withheld it: the document that refused it is the
/// boundary, so that is the one the refusal names.
fn boundary_implicit_deny(named_action: &str) -> String {
    format!("because no permissions boundary allows the {named_action} action")
}

/// Whether the policies in force let this request perform its operation on `resource`.
///
/// `resource_policy` is the queue's own `Policy` attribute, when it carries one.
/// `Ok(())` when the request is allowed; `Err` is the message the operation answers with
/// through its error channel (HTTP 403, the Coral framework's `AccessDeniedException`).
pub fn authorize<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    operation: &str,
    resource: &str,
    resource_policy: Option<&str>,
) -> Result<(), String> {
    authorize_in_context(engine, ctx, operation, resource, resource_policy, &[])
}

/// The same decision, with the condition values the REQUEST ITSELF publishes beside the ones
/// the caller's credential answers for.
///
/// `request_context` carries the keys read off the request rather than off the principal —
/// the tags it writes ([`attached_tag_context`], [`removed_tag_context`]) — so a statement
/// conditioned on them is decided from what the call actually asks for. Every key named here
/// is one of [`PUBLISHED_CONDITION_KEYS`], which is what makes a clause over a key this
/// request carries no value for decidable too.
pub fn authorize_in_context<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    operation: &str,
    resource: &str,
    resource_policy: Option<&str>,
    request_context: &[(String, String)],
) -> Result<(), String> {
    let action = action_for(operation);
    let named_action = reported_action(&action);
    let caller = caller(engine, ctx);
    let refusal = |reason: &str| not_authorized(&caller.arn, &named_action, resource, reason);
    // What the credential answers for, and what the request itself does: one context, so a
    // statement scoped to the principal AND to the tags the call writes is decided whole.
    let mut context = caller.context.clone();
    context.extend(principal_kind_context(engine, ctx));
    context.extend(addressed_region_context(ctx));
    context.extend(organization_context(engine));
    context.extend(resource_owner_context(engine, resource));
    context.extend(request_context.iter().cloned());

    // Every spelling of the caller, the account ones included: this is the comparison a
    // DENY is decided under, because a statement denying the account denies each of its
    // principals.
    let mut named = caller.principals.clone();
    named.extend(caller.account_principals.iter().cloned());
    let denying = iam::Request::new(&action, resource, &named)
        .with_context(&context)
        .with_published_keys(PUBLISHED_CONDITION_KEYS);
    // The caller's own spellings only: this is the comparison a GRANT is decided under,
    // because naming the account delegates rather than grants.
    let granting = iam::Request::new(&action, resource, &caller.principals)
        .with_context(&context)
        .with_published_keys(PUBLISHED_CONDITION_KEYS);

    let denied_by_resource = resource_policy
        .map(|document| iam::resource_decision(document, &denying))
        .unwrap_or(Decision::NotStated);
    // An explicit deny wins over every grant, including the account's own credential.
    if denied_by_resource == Decision::Denied {
        return Err(refusal("with an explicit deny in a resource-based policy"));
    }
    if caller.account_credential {
        return Ok(());
    }

    let identity_said = iam::identity_decision(&caller.documents, &granting);
    if identity_said == Decision::Denied {
        return Err(refusal("with an explicit deny in an identity-based policy"));
    }
    let resource_said = resource_policy
        .map(|document| iam::resource_decision(document, &granting))
        .unwrap_or(Decision::NotStated);
    // A grant in the QUEUE's own policy names this principal directly, and "a permissions
    // boundary does not limit the permissions granted to the entity by a resource-based
    // policy that names it as a principal": such a grant stands whatever the boundary says.
    if resource_said == Decision::Allowed {
        return Ok(());
    }
    let granted_by_identity = identity_said == Decision::Allowed
        // A grant this emulator cannot read is not evidence of a refusal (see the module
        // docs), so a principal carrying one is allowed where the readable documents
        // neither grant nor deny.
        || caller.unreadable_attachment;
    if !granted_by_identity {
        return Err(refusal(&implicit_deny(&named_action)));
    }
    // "A permissions boundary … sets the maximum permissions that an identity-based policy
    // can grant": a grant the boundary does not also allow is not a permission the
    // principal has.
    if let Some(boundary) = &caller.boundary {
        match iam::identity_decision(::std::slice::from_ref(boundary), &granting) {
            Decision::Allowed => {}
            // An explicit deny is a fact about the boundary document, so the refusal names
            // it; a boundary that merely states nothing withheld the grant the
            // identity-based policies gave, so the refusal names the boundary as the
            // document that allows nothing here.
            Decision::Denied => {
                return Err(refusal("with an explicit deny in a permissions boundary"))
            }
            Decision::NotStated => return Err(refusal(&boundary_implicit_deny(&named_action))),
        }
    }
    Ok(())
}

/// The condition values that say WHAT KIND of principal made this request, and — where a
/// service made it — WHICH RESOURCE it made it for: the keys
/// [`PRINCIPAL_IS_AWS_SERVICE_KEY`], [`PRINCIPAL_SERVICE_NAME_KEY`], [`VIA_AWS_SERVICE_KEY`],
/// [`SOURCE_ARN_KEY`] and [`SOURCE_ACCOUNT_KEY`] carry.
///
/// A call another service of this emulator makes as its own service principal is recorded
/// under the credential it mints for that one call, together with the resource it is calling
/// for, so this gate can say which of the two a request is and what it is for; every other
/// call is a client's own request to this service's API, made by a principal that is not an
/// AWS service and for no resource of another service. Nothing here is a call a service makes
/// while carrying a caller's identity forward, so [`VIA_AWS_SERVICE_KEY`] is `false` either
/// way. The network-path keys contribute no value at all: they are published precisely so that
/// their ABSENCE decides a clause over them (see [`SOURCE_VPC_ENDPOINT_KEY`]).
fn principal_kind_context<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> Vec<(String, String)> {
    let delivering = super::service_delivery::delivering_service(engine, ctx);
    let by_a_service = match delivering.is_some() {
        true => PRINCIPAL_IS_AWS_SERVICE_TRUE,
        false => PRINCIPAL_IS_AWS_SERVICE_FALSE,
    };
    let mut context = vec![
        (
            PRINCIPAL_IS_AWS_SERVICE_KEY.to_string(),
            by_a_service.to_string(),
        ),
        (
            VIA_AWS_SERVICE_KEY.to_string(),
            PRINCIPAL_IS_AWS_SERVICE_FALSE.to_string(),
        ),
    ];
    if let Some(delivery) = delivering {
        context.push((PRINCIPAL_SERVICE_NAME_KEY.to_string(), delivery.principal));
        context.push((SOURCE_ARN_KEY.to_string(), delivery.source_arn));
        context.push((SOURCE_ACCOUNT_KEY.to_string(), delivery.source_account));
    }
    context
}

/// The condition value [`REQUESTED_REGION_KEY`] carries: the region this call addressed, as
/// its own credential scope names it ([`super::request_region`]) — the same reading every
/// operation of this service resolves a queue in.
fn addressed_region_context(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> Vec<(String, String)> {
    vec![(
        REQUESTED_REGION_KEY.to_string(),
        super::request_region(ctx.parts()),
    )]
}

/// The condition value [`PRINCIPAL_ORG_ID_KEY`] carries: the id of the organization the
/// calling account belongs to, and nothing at all while it belongs to none.
///
/// Which organization that is belongs to AWS Organizations, so it is read from that
/// service's own store — the same answer `organizations:DescribeOrganization` gives, and the
/// same reading of "is this account in an organization, and which one"
/// ([`organizations_store::ComAmazonawsOrganizationsAwsorganizationsv20161128State::caller_organization`]).
/// A principal of this account belongs to the account's organization, which is what the key
/// says: it "does not apply to service principals".
///
/// LOCKING: this takes that store's lock and no other, so a handler may ask it while holding
/// this service's own store guard.
fn organization_context<Eng: Send + Sync + 'static>(engine: &Eng) -> Vec<(String, String)> {
    account_organization(engine)
        .map(|organization| vec![(PRINCIPAL_ORG_ID_KEY.to_string(), organization)])
        .unwrap_or_default()
}

/// The condition values [`RESOURCE_ACCOUNT_KEY`] and [`RESOURCE_ORG_ID_KEY`] carry: the
/// account that OWNS the resource this call acts on, and the organization THAT account
/// belongs to.
///
/// The owner is read off the resource the call is decided against — an ARN's account segment
/// is the account that owns it — and falls back to the account this emulator serves for the
/// account-level namespace, which carries no resource of its own ([`account_resource`]) and
/// is that account's. Which organization the owner belongs to is read through the same
/// accessor the calling principal's organization is ([`account_organization`]), so the two
/// sides of a perimeter comparison come from one source: a principal of the account that owns
/// the queue is in the queue's own organization, which is what makes such a `Deny` inert for
/// it and keeps it matching a principal of any other organization.
///
/// An owner that belongs to no organization contributes no value for the second key, which is
/// published: a clause over it is then decided from its absence.
fn resource_owner_context<Eng: Send + Sync + 'static>(
    engine: &Eng,
    resource: &str,
) -> Vec<(String, String)> {
    let owner = ::service_common::arn::parse(resource)
        .map(|arn| arn.account)
        .filter(|account| !account.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| ::engine::emulator_account_id().to_string());
    let mut context = vec![(RESOURCE_ACCOUNT_KEY.to_string(), owner.clone())];
    // Which organization an account belongs to is an answer this emulator holds for the ONE
    // account it serves; for any other owner there is no membership to read, and the key
    // carries no value rather than one taken from another account's.
    if owner == ::engine::emulator_account_id() {
        if let Some(organization) = account_organization(engine) {
            context.push((RESOURCE_ORG_ID_KEY.to_string(), organization));
        }
    }
    context
}

/// The id of the organization the account this emulator serves belongs to, or `None` while it
/// belongs to none: the ONE read behind every organization key this gate answers, so the
/// principal's and the resource's sides of a comparison cannot disagree.
///
/// Which organization that is belongs to AWS Organizations, so it is read from that service's
/// own store — the same answer `organizations:DescribeOrganization` gives, and the same
/// reading of "is this account in an organization, and which one"
/// ([`organizations_store::ComAmazonawsOrganizationsAwsorganizationsv20161128State::caller_organization`]).
///
/// LOCKING: this takes that store's lock and no other, so a handler may ask it while holding
/// this service's own store guard.
fn account_organization<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<String> {
    let store = organizations_store::service_state(engine)?;
    let held = store.lock();
    held.caller_organization()
        .map(|organization| organization.id.clone())
}

/// The refusal an operation returns for a request the policies in force do not permit, or
/// `None` when they do: the one call an implemented handler makes.
///
/// Generic over the operation's own modelled error enum because the refusal is NOT one of
/// them — Amazon SQS's model declares no shape for an authorization denial — so it is carried
/// by the error channel's own variant.
pub fn denied<Eng: Send + Sync + 'static, E>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    operation: &str,
    resource: &str,
    resource_policy: Option<&str>,
) -> Option<crate::scaffolded::Scaffolded<E>> {
    authorize(engine, ctx, operation, resource, resource_policy)
        .err()
        .map(crate::scaffolded::Scaffolded::access_denied)
}

/// The same refusal for a request that publishes condition values of its OWN — the tags it
/// writes — which is the one call a handler carrying a tag member makes
/// ([`authorize_in_context`]).
pub fn denied_in_context<Eng: Send + Sync + 'static, E>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    operation: &str,
    resource: &str,
    resource_policy: Option<&str>,
    request_context: &[(String, String)],
) -> Option<crate::scaffolded::Scaffolded<E>> {
    authorize_in_context(
        engine,
        ctx,
        operation,
        resource,
        resource_policy,
        request_context,
    )
    .err()
    .map(crate::scaffolded::Scaffolded::access_denied)
}

/// The refusal an operation returns for a queue its call acts on under SEVERAL actions, or
/// `None` when the policies in force permit every one of them.
///
/// A call that performs more than one action on a queue needs a grant for each of them, so
/// the actions are charged in the order the call performs them and the refusal names the
/// FIRST one the policies in force withhold — the permission the caller has to add.
///
/// An empty `operations` states no permission to decide, so there is nothing to refuse.
pub fn denied_under_all<Eng: Send + Sync + 'static, E>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    operations: &[&str],
    resource: &str,
    resource_policy: Option<&str>,
) -> Option<crate::scaffolded::Scaffolded<E>> {
    operations
        .iter()
        .find_map(|operation| authorize(engine, ctx, operation, resource, resource_policy).err())
        .map(crate::scaffolded::Scaffolded::access_denied)
}

/// Who a message this request sends is FROM, as `ReceiveMessage` reports it under
/// `SenderId`: the id of the principal the request speaks for ([`Caller::principal_id`]).
///
/// Stamped on the message when it is enqueued, so what a consumer reads is the sender of
/// the send that really arrived rather than anything a later reader recomputes — and two
/// sends by one principal carry the identical value, because the id is that principal's.
pub fn sender_id<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> String {
    caller(engine, ctx).principal_id
}

/// The principal this request speaks for, with the documents in force on it.
pub fn caller<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> Caller {
    let access_key_id = ::engine::extract_akid(&ctx.parts().headers);
    let iam = iam_store::service_state(engine);
    // A long-term access key speaks for the IAM user that holds it, which is the identity
    // STS itself reports for it; a key no store holds is the account's own published
    // credential.
    let long_term = match &iam {
        Some(iam) => sts_store::long_term_identity(Some(&iam.lock()), &access_key_id),
        None => sts_store::ambient_identity(),
    };
    let resolved = match sts_store::service_state(engine) {
        Some(sts) => sts_store::resolve_request_caller(
            &mut sts.lock(),
            &access_key_id,
            SystemTime::now(),
            ctx.credential_store(),
            long_term.clone(),
        )
        .map(|caller| {
            (
                caller.identity.arn,
                caller.identity.account,
                caller.identity.user_id,
                caller.role_arn,
                caller.tags,
            )
        }),
        // No STS store on this engine: the credential names no session, so it speaks for
        // the long-term identity it was resolved to.
        None => Ok((
            long_term.arn.clone(),
            long_term.account.clone(),
            long_term.user_id.clone(),
            None,
            Vec::new(),
        )),
    };
    // The session credential has expired, so it speaks for nobody: it carries no documents
    // and no principal spelling. The refusal still names what was presented, so a caller
    // reading it can tell an expired credential from an unauthorized one.
    let Ok((arn, account, principal_id, role_arn, tags)) = resolved else {
        return Caller {
            arn: format!("an expired session credential ({access_key_id})"),
            ..Caller::default()
        };
    };

    let mut caller = Caller {
        account_credential: arn == sts_store::ambient_identity().arn,
        principals: vec![arn.clone()],
        account_principals: vec![account_root_arn(&account), account.clone()],
        account: account.clone(),
        arn,
        principal_id,
        ..Caller::default()
    };
    let session_tags = tags;
    // An assumed-role session is also named by the ARN of the role it is a session of,
    // which is the spelling a resource policy uses to name the role itself.
    if let Some(role_arn) = &role_arn {
        if !caller.principals.contains(role_arn) {
            caller.principals.push(role_arn.clone());
        }
    }
    let Some(iam) = iam else {
        caller.context = condition_context(
            role_arn.as_deref().unwrap_or(&caller.arn),
            &account,
            &[],
            &session_tags,
        );
        return caller;
    };
    let store = iam.lock();
    // The identity whose policies are in force: an assumed-role session's are the ROLE's,
    // every other principal's are its own.
    let Some(identity_arn) = caller
        .principals
        .iter()
        .find(|named| iam_store::parse_entity_arn(named).is_some())
        .cloned()
        .or_else(|| role_arn_of_session(&store, &caller.arn))
    else {
        caller.context = condition_context(
            role_arn.as_deref().unwrap_or(&caller.arn),
            &account,
            &[],
            &session_tags,
        );
        return caller;
    };
    if let Some(policies) = store.principal_policies(&identity_arn) {
        caller.documents = policies.documents;
        caller.unreadable_attachment = !policies.uncarried.is_empty();
    }
    if !caller.principals.contains(&identity_arn) {
        caller.principals.push(identity_arn.clone());
    }
    caller.context = condition_context(
        &identity_arn,
        &account,
        &entity_tags(&store, &identity_arn),
        &session_tags,
    );
    caller.boundary = store.permissions_boundary_document(&identity_arn);
    caller
}

/// The condition keys the decision is made under: the `aws:PrincipalTag/<key>` of every tag
/// the calling principal carries — "the tags attached to the principal making the request",
/// which for an assumed-role session are the role's tags with the SESSION's over them, since
/// a session tag with the same key as one of the identity's "takes precedence" over it — plus
/// the keys that name the principal itself and the transport it came over.
///
/// Nothing else is published: a key this emulator cannot answer for leaves the statement
/// that names it undecided, which is the fail-closed reading the shared evaluator takes.
///
/// `principal_arn` is the ARN `aws:PrincipalArn` answers with: the IDENTITY whose policies
/// are in force, which for an assumed-role session is the role rather than the session (see
/// [`PRINCIPAL_ARN_KEY`]).
fn condition_context(
    principal_arn: &str,
    account: &str,
    identity_tags: &[(String, String)],
    session_tags: &[(String, String)],
) -> Vec<(String, String)> {
    // Session tags come last, so a key both carry keeps the SESSION's value.
    let named: ::std::collections::BTreeMap<String, String> = identity_tags
        .iter()
        .chain(session_tags.iter())
        .map(|(key, value)| (format!("{PRINCIPAL_TAG_PREFIX}{key}"), value.clone()))
        .collect();
    named
        .into_iter()
        .chain([
            (PRINCIPAL_ARN_KEY.to_string(), principal_arn.to_string()),
            (PRINCIPAL_ACCOUNT_KEY.to_string(), account.to_string()),
            (
                SECURE_TRANSPORT_KEY.to_string(),
                SECURE_TRANSPORT_VALUE.to_string(),
            ),
        ])
        .collect()
}

/// The tags the IAM identity `arn` names carries, as key/value pairs.
fn entity_tags(
    store: &iam_store::ComAmazonawsIamAwsidentitymanagementv20100508State,
    arn: &str,
) -> Vec<(String, String)> {
    let Some(entity) = iam_store::parse_entity_arn(arn) else {
        return Vec::new();
    };
    let key = iam_store::name_key(&entity.name);
    let held = match entity.kind {
        iam_store::EntityKind::Role => store.roles.get(&key).and_then(|role| role.tags.clone()),
        iam_store::EntityKind::User => store.users.get(&key).and_then(|user| user.tags.clone()),
        iam_store::EntityKind::Group => None,
    };
    held.unwrap_or_default()
        .into_iter()
        .map(|tag| (tag.key, tag.value))
        .collect()
}

/// The ARN of the IAM role an STS assumed-role session ARN names, as the IAM store holds
/// it.
///
/// `sts:AssumeRole` reports the session as
/// `arn:<partition>:sts::<account>:assumed-role/<role name>/<session name>`, so the role
/// is the first segment after `assumed-role/`; the role's own ARN is read from IAM rather
/// than rebuilt here, because only IAM knows the path the role was created under.
fn role_arn_of_session(
    store: &iam_store::ComAmazonawsIamAwsidentitymanagementv20100508State,
    session_arn: &str,
) -> Option<String> {
    let mut fields = session_arn.splitn(6, ':');
    let (Some("arn"), Some(_partition), Some("sts"), Some(_region), Some(_account), Some(resource)) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return None;
    };
    let name = resource.strip_prefix("assumed-role/")?.split('/').next()?;
    store
        .roles
        .get(&iam_store::name_key(name))
        .map(|role| role.arn.clone())
}

/// Why a `Policy` attribute value cannot be stored, or `None` when it is one Amazon SQS
/// accepts.
///
/// A queue policy is validated when it is WRITTEN, not only when it is evaluated: a
/// statement this service can never act on cannot ever grant anything, so the document is
/// refused and the attribute is left as it was. A statement is one it can act on when
///
/// * its `Effect` is `Allow` or `Deny` — the only two effects the grammar has;
/// * it states an `Action` or a `NotAction`, each of whose values NAMES an action of this
///   service ([`names_an_action`]) — a statement about no action of this service is about
///   nothing this queue does;
/// * every principal its `Principal`/`NotPrincipal` names in the `AWS` form exists, where
///   this account is the authority on that ([`names_a_principal`]).
///
/// Everything a document can state that this service cannot judge — the `Resource` element,
/// a condition key, a principal of another account — is accepted, because a resource policy
/// may name resources and principals that do not exist yet. So is a statement that is
/// INEFFECTIVE: one stating no effect, or no action, grants nothing and refuses nothing. A
/// document that states no statement at all is accepted too, for the same reason.
pub fn policy_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    document: &str,
) -> Option<PolicyRefusal> {
    let parsed: ::serde_json::Value = ::serde_json::from_str(document).ok()?;
    // A policy document is a JSON OBJECT — `{"Version": …, "Statement": …}`; a value that
    // is some other JSON is not a document at all, so there is nothing for this service to
    // act on in it.
    if !parsed.is_object() {
        return Some(PolicyRefusal::Document(super::invalid_attribute_value(
            super::POLICY,
        )));
    }
    // An action element is judged first, and its own way: an action name outside the set a
    // policy may state is a VALUE supplied for this service's action-name parameter, which
    // is the fault Amazon SQS reports for it — the same refusal `AddPermission` answers
    // the same name with.
    for statement in statements(&parsed) {
        if let Some(named) = unacceptable_action(statement) {
            return Some(PolicyRefusal::ActionName(super::unknown_action_message(
                &named,
            )));
        }
    }
    let acceptable = statements(&parsed)
        .into_iter()
        .all(|statement| statement_is_acceptable(engine, statement));
    // The refusal names the attribute whose value was not accepted, which is the one
    // wording this service refuses every unacceptable attribute value with.
    (!acceptable).then(|| PolicyRefusal::Document(super::invalid_attribute_value(super::POLICY)))
}

/// Why a `Policy` value is not one this service stores. The two kinds answer under
/// different error codes, which is why they are told apart here rather than in a handler.
#[derive(Debug)]
pub enum PolicyRefusal {
    /// The document states something this service cannot act on at all, so the value
    /// supplied for the attribute is not one it accepts.
    Document(super::InvalidAttributeValue),
    /// One `Action`/`NotAction` value is not an action name a queue policy may state: a
    /// PARAMETER fault, carrying the message that names it.
    ActionName(String),
}

/// The first `Action`/`NotAction` value of `statement` that is no action name a queue
/// policy may state, or `None` when every one of them is.
///
/// An element that is STATED and names nothing at all — an empty list, or a value the
/// grammar does not admit — is not an action fault: there is no value to name back, so
/// that statement is refused as a document ([`statement_is_acceptable`]).
fn unacceptable_action(statement: &::serde_json::Value) -> Option<String> {
    ["Action", "NotAction"]
        .into_iter()
        .filter_map(|element| statement.get(element))
        .flat_map(|named| string_or_list(Some(named)))
        .find(|named| !names_an_action(named))
}

/// Whether ONE statement is one this service can act on. See [`policy_refusal`].
fn statement_is_acceptable<Eng: Send + Sync + 'static>(
    engine: &Eng,
    statement: &::serde_json::Value,
) -> bool {
    if !statement.is_object() {
        return false;
    }
    // Only the elements this service is the authority on are judged. A statement that
    // states no effect, no action or no resource is INEFFECTIVE rather than unacceptable —
    // it grants nothing and refuses nothing — which is a document a caller may store.
    for element in ["Action", "NotAction"] {
        let Some(named) = statement.get(element) else {
            continue;
        };
        // An element that IS stated has to name an action: one naming none — an empty list,
        // or a value the grammar does not admit — is about nothing this queue does.
        let actions = string_or_list(Some(named));
        if actions.is_empty() || !actions.iter().all(|named| names_an_action(named)) {
            return false;
        }
    }
    ["Principal", "NotPrincipal"]
        .into_iter()
        .flat_map(|element| principals(statement.get(element)))
        .all(|named| names_a_principal(engine, &named))
}

/// The statements of a policy document, which "can be a single statement or an array of
/// statements" — and nothing at all for a document that states none, which is a document
/// this service accepts and that grants nothing.
fn statements(document: &::serde_json::Value) -> Vec<&::serde_json::Value> {
    match document.get("Statement") {
        Some(::serde_json::Value::Array(statements)) => statements.iter().collect(),
        Some(statement) => vec![statement],
        None => Vec::new(),
    }
}

/// One policy element's values: each of `Action`/`Resource`/`Principal` is "either one
/// string or a list of them".
fn string_or_list(element: Option<&::serde_json::Value>) -> Vec<String> {
    match element {
        Some(::serde_json::Value::String(value)) => vec![value.clone()],
        Some(::serde_json::Value::Array(values)) => values
            .iter()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

/// The `AWS` principals a `Principal` element names — the only kind whose existence this
/// account is the authority on.
///
/// The element is either the whole-element wildcard `"*"`, which names every principal, or
/// a map keyed by principal TYPE (`AWS`, `Service`, `Federated`, `CanonicalUser`); a
/// `Service` or `Federated` principal is owned by AWS or by an external provider, so
/// nothing here judges one.
fn principals(element: Option<&::serde_json::Value>) -> Vec<String> {
    match element {
        Some(::serde_json::Value::Object(map)) => map
            .get("AWS")
            .map(|aws| string_or_list(Some(aws)))
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Whether `named` names an action of this service, as the WRITE of a queue policy reads one:
/// `sqs:*`, the whole-service wildcard, or `sqs:<name>` where the name is one of
/// [`policy_action_names`] spelled exactly, compared case-insensitively the way IAM compares
/// action names.
///
/// A queue policy's `Action` is validated against the service's published action list before
/// the document is stored, and a value that is not one of those names is refused — so the
/// reading here is by NAME, not by pattern: a partial wildcard (`sqs:Send*`, `sqs:*Message`)
/// names no published action, and neither does the bare `*` of IAM's grammar, however many
/// actions an evaluator would later match them against. Only the whole-service wildcard is a
/// pattern a statement may state, because it is the one value that names this service's
/// actions as a set rather than by matching their spellings.
///
/// Nothing else is a name a queue policy may state: a value under another service's prefix,
/// an unknown name, and a batch action, which no statement grants or denies because its
/// single-message sibling carries it ([`policy_action_names`]).
fn names_an_action(named: &str) -> bool {
    let Some((prefix, name)) = named.split_once(':') else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case(ACTION_PREFIX) {
        return false;
    }
    name == super::ANY_ACTION
        || policy_action_names()
            .iter()
            .any(|action| action.eq_ignore_ascii_case(name))
}

/// Whether `named` names a principal that exists — or one this account cannot be the
/// authority on, which is accepted.
///
/// This account IS the authority on its own identities, so an ARN naming an identity of
/// this account that the IAM store does not hold names a principal that does not exist.
/// Everything else — the wildcard, another account, an account's root user — is accepted:
/// a resource policy may name a principal this emulator holds no record of.
fn names_a_principal<Eng: Send + Sync + 'static>(engine: &Eng, named: &str) -> bool {
    if named == "*" || is_account_id(named) {
        return true;
    }
    if !named.starts_with("arn:") {
        return false;
    }
    let account = ::engine::emulator_account_id();
    if named == account_root_arn(account) {
        return true;
    }
    // An identity of THIS account: the store is the authority, so the identity has to be
    // one it holds.
    if let Some(entity) = iam_store::parse_entity_arn(named) {
        if entity.account != account {
            return true;
        }
        let Some(store) = iam_store::service_state(engine) else {
            return true;
        };
        let store = store.lock();
        let key = iam_store::name_key(&entity.name);
        return match entity.kind {
            iam_store::EntityKind::Role => store.roles.contains_key(&key),
            iam_store::EntityKind::User => store.users.contains_key(&key),
            iam_store::EntityKind::Group => store.groups.contains_key(&key),
        };
    }
    // An assumed-role session of this account names the role it is a session of.
    if let Some(role) = assumed_role_of(named) {
        let Some(store) = iam_store::service_state(engine) else {
            return true;
        };
        let store = store.lock();
        if role.0 == account {
            return store.roles.contains_key(&iam_store::name_key(role.1));
        }
    }
    // Every other ARN form — another service's resource, another account's root — is one
    // this account cannot judge.
    true
}

/// The `(account, role name)` an STS assumed-role session ARN names, or `None` for any
/// other ARN.
fn assumed_role_of(arn: &str) -> Option<(&str, &str)> {
    let mut fields = arn.splitn(6, ':');
    let (Some("arn"), Some(_partition), Some("sts"), Some(_region), Some(account), Some(resource)) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) else {
        return None;
    };
    let name = resource.strip_prefix("assumed-role/")?.split('/').next()?;
    (!name.is_empty()).then_some((account, name))
}

/// The policy document as this service STORES it: a `Principal` naming a bare account id
/// is held as that account's root user ARN, which is the spelling AWS normalizes it to and
/// therefore the one every later read reports, and a principal one statement names SEVERAL
/// times is held once — a statement naming a principal twice names that one principal, so
/// the stored document carries the principals it names and no repetition of them. A list
/// left holding a single principal is held as that value alone, which is how a policy member
/// states one.
///
/// A document that needs no such rewrite is stored exactly as it was supplied, so a client
/// that wrote a canonical document reads its own bytes back.
pub fn normalised_policy(document: &str) -> String {
    let Ok(mut parsed) = ::serde_json::from_str::<::serde_json::Value>(document) else {
        return document.to_string();
    };
    if !normalise_statements(&mut parsed) {
        return document.to_string();
    }
    ::serde_json::to_string(&parsed).unwrap_or_else(|_| document.to_string())
}

/// The spelling `named` is STORED as where a policy names a principal: an account's root
/// user ARN for a bare account id, and the value itself for everything else.
///
/// The one reading of what two principal entries have to agree in to name one principal,
/// shared by the document this service stores and the count of distinct principals one
/// statement may name ([`super::policy_limits`]).
pub fn stored_principal(named: &str) -> String {
    match is_account_id(named) {
        true => account_root_arn(named),
        false => named.to_string(),
    }
}

/// Rewrite every bare-account-id principal of `document` into that account's root ARN and
/// collapse the repetitions each statement names, answering whether anything changed.
fn normalise_statements(document: &mut ::serde_json::Value) -> bool {
    let Some(element) = document.get_mut("Statement") else {
        return false;
    };
    match element {
        ::serde_json::Value::Array(statements) => {
            let mut rewritten = false;
            for statement in statements.iter_mut() {
                rewritten |= normalise_statement(statement);
            }
            rewritten
        }
        statement => normalise_statement(statement),
    }
}

/// Rewrite the bare-account-id principals of ONE statement, and hold each of them once.
fn normalise_statement(statement: &mut ::serde_json::Value) -> bool {
    let mut rewritten = false;
    for element in ["Principal", "NotPrincipal"] {
        if let Some(::serde_json::Value::Object(map)) = statement.get_mut(element) {
            if let Some(aws) = map.get_mut("AWS") {
                rewritten |= normalise_account_ids(aws);
                rewritten |= collapse_repeated_principals(aws);
            }
        }
    }
    rewritten
}

/// Rewrite the bare account ids in one `AWS` principal value — a string or a list of them.
fn normalise_account_ids(value: &mut ::serde_json::Value) -> bool {
    match value {
        ::serde_json::Value::String(named) if is_account_id(named) => {
            *named = account_root_arn(named);
            true
        }
        ::serde_json::Value::Array(values) => {
            let mut rewritten = false;
            for value in values.iter_mut() {
                rewritten |= normalise_account_ids(value);
            }
            rewritten
        }
        _ => false,
    }
}

/// Hold each principal one `AWS` element names ONCE, in the order the document first names
/// it, and hold a list left with a single principal as that value alone.
///
/// Called after the account ids are rewritten ([`normalise_account_ids`]), so two entries
/// naming one account in its two spellings are the one principal they both name by the time
/// the repetitions are collapsed.
fn collapse_repeated_principals(value: &mut ::serde_json::Value) -> bool {
    let ::serde_json::Value::Array(values) = value else {
        return false;
    };
    let mut held: Vec<::serde_json::Value> = Vec::new();
    for named in values.iter() {
        if !held.contains(named) {
            held.push(named.clone());
        }
    }
    if held.len() == values.len() {
        return false;
    }
    *value = match held.len() {
        1 => held.remove(0),
        _ => ::serde_json::Value::Array(held),
    };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_call_is_authorized_under_its_single_message_action() {
        // (the operation, the action it is decided under)
        let rows: &[(&str, &str)] = &[
            ("SendMessage", "sqs:SendMessage"),
            ("SendMessageBatch", "sqs:SendMessage"),
            ("DeleteMessageBatch", "sqs:DeleteMessage"),
            ("ChangeMessageVisibilityBatch", "sqs:ChangeMessageVisibility"),
            ("DeleteQueue", "sqs:DeleteQueue"),
        ];
        for (operation, expected) in rows {
            let actual = action_for(operation);
            assert_eq!(
                actual, *expected,
                "case {operation:?}: expected {expected}, got {actual}"
            );
        }
    }

    #[test]
    fn an_action_element_names_an_action_of_this_service_or_nothing() {
        // (the Action value, whether it names an action of this service)
        let rows: &[(&str, bool)] = &[
            ("sqs:*", true),
            ("sqs:SendMessage", true),
            // IAM compares action names case-insensitively.
            ("sqs:sendmessage", true),
            ("sqs:SENDMESSAGE", true),
            ("sqs:ListQueueTags", true),
            // Every non-batch action name of this service is one a policy may name: how
            // far a grant reaches is decided at call time, not when the document is
            // stored.
            ("sqs:CreateQueue", true),
            // A batch action is granted by its single-message sibling, so it is not a
            // name a policy states.
            ("sqs:SendMessageBatch", false),
            ("sqs:DeleteMessageBatch", false),
            ("sqs:ChangeMessageVisibilityBatch", false),
            // A PARTIAL wildcard is no published action name, however many names it would
            // match: the write is validated against the action LIST.
            ("sqs:Get*", false),
            ("sqs:Send*", false),
            ("sqs:*Message", false),
            ("sqs:Send?essage", false),
            ("sqs:Zz*", false),
            // Neither is the bare wildcard of IAM's grammar: only the whole-SERVICE
            // wildcard names this service's actions as a set.
            ("*", false),
            ("sqs:NotARealAction", false),
            ("sqs:", false),
            ("s3:GetObject", false),
            ("SendMessage", false),
        ];
        for (named, expected) in rows {
            let actual = names_an_action(named);
            assert_eq!(
                actual, *expected,
                "case {named:?}: expected {expected}, got {actual}"
            );
        }
    }

    #[test]
    fn a_bare_account_id_principal_is_stored_as_that_accounts_root_arn() {
        let root = account_root_arn("210987654321");
        let other = account_root_arn("123456789012");
        // (case, the document, the document as it is stored)
        let rows: &[(&str, String, String)] = &[
            (
                "a bare account id",
                r#"{"Statement":[{"Principal":{"AWS":"210987654321"}}]}"#.to_string(),
                format!(r#"{{"Statement":[{{"Principal":{{"AWS":"{root}"}}}}]}}"#),
            ),
            (
                "a root ARN, already canonical",
                format!(r#"{{"Statement":[{{"Principal":{{"AWS":"{root}"}}}}]}}"#),
                format!(r#"{{"Statement":[{{"Principal":{{"AWS":"{root}"}}}}]}}"#),
            ),
            (
                "a document with no principal at all",
                r#"{"Pad":"pp"}"#.to_string(),
                r#"{"Pad":"pp"}"#.to_string(),
            ),
            (
                "a value that is not a policy",
                "not a policy".to_string(),
                "not a policy".to_string(),
            ),
            (
                "one account named in both spellings, which is one principal",
                format!(r#"{{"Statement":[{{"Principal":{{"AWS":["210987654321","{root}"]}}}}]}}"#),
                format!(r#"{{"Statement":[{{"Principal":{{"AWS":"{root}"}}}}]}}"#),
            ),
            (
                "two principals, one of them repeated",
                format!(
                    r#"{{"Statement":[{{"Principal":{{"AWS":["{root}","{root}","{other}"]}}}}]}}"#
                ),
                format!(r#"{{"Statement":[{{"Principal":{{"AWS":["{root}","{other}"]}}}}]}}"#),
            ),
        ];
        for (case, document, expected) in rows {
            let actual = normalised_policy(document);
            assert_eq!(
                &actual, expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }
}
