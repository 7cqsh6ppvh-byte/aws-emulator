// SPDX-License-Identifier: CC0-1.0

//! Where the AUTHORIZATION DETAIL of a refusal this service decided is filed, and the clause
//! that points a refused caller at it.
//!
//! A call this service refuses on the policies in force is a DECISION, stated in the sentence
//! naming the principal, the action, the resource and the rule that withheld the grant
//! ([`super::request_caller::not_authorized`]). ONE class of such a refusal
//! ([`points_at_its_detail`]) says it a second time, in the pointer at the record of that
//! decision — the console address it can be read at, and the API to read it from, naming the
//! authorization id it is filed under. "Supported services include an authorization ID in the
//! access denied error message. Pass that ID to this operation to retrieve the details"
//! (`GetRequestAuthorizationDetails`): the id is how a caller, or a support tool acting for
//! it, gets from a refusal to WHICH statement withheld the call, which is what that one class
//! leaves to be found out.
//!
//! Nothing of that record or of that clause is this service's own:
//!
//! * the record is filed through the IAM service's own seam
//!   (`state::authorization::details::record_denial`), into the store the service that SERVES
//!   `GetRequestAuthorizationDetails` owns — so the id this service hands out resolves
//!   through the operation the message names, and no second copy of the record exists;
//! * the clause is the tree's ONE wording of such a pointer
//!   ([`::service_common::iam_authorization::authorization_details_pointer`]), so this
//!   service's refusal reads exactly as the identity service's own does.
//!
//! What this service decides is the CONSOLE the clause names: this endpoint is regional, and
//! a call to it is decided in the Region it was addressed in, so the detail of that decision
//! is shown by that Region's console ([`super::authorization`] passes the Region the request
//! was signed for, read from its credential scope by `crate::state::request_region`, which
//! admits nothing but an AWS Region token).
//!
//! Only a refusal an evaluation of the policies in force explains HAS a decision to point at,
//! and of those only one class points at it ([`points_at_its_detail`]): a request refused
//! because the ARN it carries belongs to another account is decided from that ARN alone, and
//! is worded with the sentence that names the principal and nothing else
//! (`super::authorization::foreign_account_denial`).

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;

use super::request_caller::Caller;

/// Whether a refusal reached because nothing in force allowed `request` CLOSES with the
/// pointer at the detail of that decision, as against stating the decision in its sentence
/// alone.
///
/// No trait of this service's model governs the text of an `AccessDeniedException`, so which
/// refusals carry the pointer is recorded behaviour, and the recordings draw the line at the
/// refusal whose decision turned on WHICH RESOURCES OF A WORKFLOW a grant about the very
/// action asked for is scoped to: the pointer closes a refusal where a document in force
/// SPELLS that action, no statement of those documents is about this request at all, and the
/// decision was taken on a workflow resource of the account — because the sentence's reason,
/// that no identity-based policy allows the action, is then not the whole story and the record
/// of the decision is what says which resources the grant did cover. Four refusals state their
/// decision and stop there:
///
/// * one no document in force says anything about the action for, where there is no statement
///   about that action for a record to be read about;
/// * one a statement ABOUT this request withheld through a `Condition` over the request's own
///   values ([`::service_common::iam_authorization::identity_grant_covers_request`]) — the
///   grant covered the resource, so the decision turned on what the request carried, which the
///   request itself already says;
/// * one decided against an ARN this very call would MINT rather than a resource the account
///   holds ([`AuthorizedResource::Minted`]), a create being authorized against the resource it
///   is about to create;
/// * one decided against a RUN of a workflow rather than a workflow of the account
///   ([`decided_on_one_run`]) — an execution, a synchronous Express execution or a Map Run —
///   whichever action asked for it and whichever document was in force.
///
/// `documents` are the identity-based documents in force on the caller and `request` the access
/// request, both read once by the gate that decided the call. "A grant written about this very
/// action" is the tree's one reading of it
/// ([`::service_common::iam_authorization::identity_names_action_exactly`]), so a grant
/// reaching the action through a wildcard over the namespace is not one.
pub(crate) fn points_at_its_detail(
    documents: &[::service_common::iam_authorization::PreparedDocument],
    request: &::service_common::iam_authorization::Request<'_>,
    about: AuthorizedResource,
) -> bool {
    about == AuthorizedResource::Addressed
        && !decided_on_one_run(request.resource)
        && ::service_common::iam_authorization::identity_names_action_exactly(
            documents,
            request.action,
        )
        && !::service_common::iam_authorization::identity_grant_covers_request(documents, request)
}

/// Whether the ARN a decision was taken on names ONE RUN of a workflow of this service, as
/// against the workflow resources an account holds (a state machine, a version or alias of
/// one, an activity) and the resources of every other service.
///
/// The three run resources are the ones this service mints per invocation of a workflow: an
/// execution of a Standard workflow, the synchronous Express execution a sync start answers,
/// and a Map Run within an execution ([`crate::state::EXECUTION_RESOURCE`],
/// [`crate::state::EXPRESS_EXECUTION_RESOURCE`], [`crate::state::MAP_RUN_RESOURCE`]).
fn decided_on_one_run(resource: &str) -> bool {
    ::service_common::arn::parse(resource).is_some_and(|parsed| {
        parsed.vendor == crate::state::ARN_SERVICE
            && matches!(
                parsed.resource_type(),
                crate::state::EXECUTION_RESOURCE
                    | crate::state::EXPRESS_EXECUTION_RESOURCE
                    | crate::state::MAP_RUN_RESOURCE
            )
    })
}

/// What the ARN a decision of this gate was taken against IS.
///
/// A refusal points at the detail of its decision only where that decision was about a resource
/// the account HOLDS ([`points_at_its_detail`]), so the gate is told which of the two the ARN
/// it was handed is; every caller states it, because only the caller reading the request off the
/// wire knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthorizedResource {
    /// The ARN the request NAMED for what it is about — a resource of the account, or every
    /// resource of a kind for a call that names none of its own — and the role ARN an
    /// `iam:PassRole` check is taken on, which the caller hands over rather than mints.
    Addressed,
    /// The ARN this very call would MINT: a create is decided against the resource it is about
    /// to create, which the account does not hold at the instant of the decision.
    Minted,
}

/// What this gate decided about the call it is refusing, as the record of that decision is
/// built from it: the action and the resource it was decided on, the context it was decided
/// in, and whether a statement about the request said `Deny` as against nothing allowing it.
///
/// The CALLER is carried whole rather than copied member by member, so the principal the
/// record names, the identity whose documents were read and the ceiling that capped them are
/// the ones the decision itself was taken from ([`Caller`]).
pub(crate) struct Decided<'a> {
    /// The caller the decision was taken about.
    pub(crate) caller: &'a Caller,
    /// The IAM action the call was decided on.
    pub(crate) action: &'a str,
    /// The ARN the decision was made against.
    pub(crate) resource: &'a str,
    /// The condition context the decision was made in, as this gate assembled it.
    pub(crate) context: &'a [(String, String)],
    /// Whether a statement about the request explicitly denied it.
    pub(crate) explicit_deny: bool,
}

/// File the detail of `decided` and answer the clause the refusal closes with, or `None`
/// where there is no store to file it in — an engine this emulator's IAM records cannot be
/// reached through, where no detail exists for a caller to read and the refusal therefore
/// hands out no id for one.
///
/// `console_region` is the Region whose console shows the detail: the Region the refused
/// request was made for.
pub(crate) fn pointer_at_the_detail<Eng: Send + Sync + 'static>(
    engine: &Eng,
    console_region: &str,
    decided: &Decided<'_>,
) -> Option<String> {
    let store = iam_store::service_state(engine)?;
    let authorization_id = {
        let store = store.lock();
        iam_store::authorization::details::record_denial(
            &store,
            &iam_store::authorization::details::DecidedRequest {
                principal: &decided.caller.arn,
                identity: &decided.caller.identity,
                action: decided.action,
                resource: decided.resource,
                context: decided.context,
                explicit_deny: decided.explicit_deny,
                boundary: decided.caller.boundary_arn.as_deref(),
                // This gate reads the documents in force on the identity and the ceiling
                // that caps them, and no scope of the credential itself, so the decision it
                // files was made against no session policy.
                session_policies: 0,
            },
        )
    };
    Some(
        ::service_common::iam_authorization::authorization_details_pointer(
            console_region,
            &authorization_id,
        ),
    )
}
