// SPDX-License-Identifier: CC0-1.0

//! Where the AUTHORIZATION DETAIL of a refusal this service decided is filed, and the clause
//! that points a refused caller at it.
//!
//! A call this service refuses on the policies in force is a DECISION, and the refusal says
//! so twice: in the sentence naming the principal, the action, the resource and the rule that
//! withheld the grant ([`super::request_caller::not_authorized`]), and then in the pointer at
//! the record of that decision — the console address it can be read at, and the API to read
//! it from, naming the authorization id it is filed under. "Supported services include an
//! authorization ID in the access denied error message. Pass that ID to this operation to
//! retrieve the details" (`GetRequestAuthorizationDetails`): the id is how a caller, or a
//! support tool acting for it, gets from a refusal to WHICH statement withheld the call, so a
//! refusal that states no id leaves it nothing to follow.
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
//! Only a refusal an evaluation of the policies in force explains carries the pointer, since
//! only such a refusal HAS a decision to point at: a request refused because the ARN it
//! carries belongs to another account is decided from that ARN alone, and is worded with the
//! sentence that names the principal and nothing else
//! (`super::authorization::foreign_account_denial`).

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;

use super::request_caller::Caller;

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
