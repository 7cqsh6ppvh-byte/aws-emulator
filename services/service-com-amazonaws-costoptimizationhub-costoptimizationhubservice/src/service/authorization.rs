// SPDX-License-Identifier: CC0-1.0

//! Whether IAM lets a request to this service perform the action it names — the decision taken
//! for EVERY call this front door serves, before the operation reads or writes anything.
//!
//! AWS decides authorization at the IAM layer, ahead of the service looking at what the
//! request named: a caller whose identity-based policies grant none of this service's actions
//! is told it is not authorized rather than told anything about the enrollment, the preferences
//! or the recommendations it asked about, and the call changes nothing. So the decision is
//! taken once, for every operation, where this service's operations are built ([`Authorized`])
//! — not per handler, where an operation nobody remembered to edit would serve an unauthorized
//! caller.
//!
//! The refusal is `AccessDeniedException` with HTTP 403 — the shape this service's own model
//! declares for it, `httpError` 403 (`smithy_query(query="shape",
//! shape="AccessDeniedException")`), which `common_errors` lists for every operation
//! (`smithy_query(query="service_info")`) — rendered in the same envelope every other error of
//! this endpoint is rendered in, through the service's own protocol.
//!
//! Three pieces, each held in exactly one place:
//!
//! 1. **who** — the principal the request's access key id speaks for: the session STS minted
//!    that key for ([`sts_store::resolve_caller`], the same place `sts:GetCallerIdentity`
//!    answers from, so the principal a refusal blames is the one the caller reads back for the
//!    credentials it signed with), else the IAM user that owns the long-term key, else the
//!    account's own published credential;
//! 2. **what it may do** — the identity-based policy documents the IAM store holds for that
//!    principal and the permissions boundary that caps them, read through the IAM service's
//!    OWN accessors (`principal_policies`, `permissions_boundary_document`), where the
//!    collection rule itself lives — so a policy `iam:PutRolePolicy` wrote takes effect on the
//!    next request and deleting it lifts it again;
//! 3. **the decision** — [`::service_common::iam_authorization`], the tree's ONE evaluation of
//!    those documents against `(action, resource)`, and every reason clause a refusal carries.
//!    The sentence's own skeleton for an action that addresses no resource is spelled in
//!    [`not_authorized`] here, as the ~25 other gates of this tree spell it, because the shared
//!    crate carries the resource-bearing forms only.
//!
//! Only the store LOOKUPS live here; neither the collection nor the decision does. That is the
//! split every other gate in this tree makes, and the lookups stay in the service crate because
//! the IAM crate depends on `service-common`, so the shared crate cannot read IAM's store
//! without a dependency cycle. WHICH IAM entity a principal ARN names carries no such
//! dependency, so it is read through the shared [`::service_common::iam_role`] rather than
//! parsed again here.
//!
//! ## Where the decision sits, and what that makes of the record
//!
//! The gate is the OUTERMOST layer of each audited row ([`super::management_events`]): a call
//! it refuses reaches neither the constraint walk nor the handler, exactly as IAM refuses a
//! call before the service reads the request. Such a call is still one this account's API
//! answered, so the gate records it itself
//! ([`super::management_events::record_refused_at_authorization`]) — with the authorization
//! layer's own code and no parameters. That is also what keeps the record of a refusal
//! TOLD APART from the record of a failure a handler answered: three readers of this service
//! raise the model's own `AccessDeniedException` at the same 403 for an organization-scoped
//! read, and those calls WERE dispatched, so the shared wrapper records them with that shape's
//! own name and the parameters they carried. The distinction is the LAYER that answered, which
//! is structural, and never the shape or the status.
//!
//! ## The action and the resource
//!
//! The action is `cost-optimization-hub:<OperationName>` ([`ACTION_PREFIX`] is this service's
//! `sigv4Name` and `endpointPrefix`, `smithy_query(query="service_info")`), so one statement
//! scoped to this service's actions covers every operation of it and nothing outside it.
//!
//! Every action of this service is judged against [`EVERY_RESOURCE`]: the model declares no
//! resource shape and no operation addresses a resource of this service by ARN — a call names
//! an enrollment status, a set of preferences or a recommendation of the account itself — which
//! is the resource IAM writes for a request that addresses none. The refusal of such a call
//! states no resource clause, because there is nothing to name in it.
//!
//! ## The callers this gate does not bound
//!
//! * **The account's own published credential.** A request whose access key id neither STS nor
//!   IAM holds a record for resolves to [`sts_store::ambient_identity`], which is not a
//!   principal the IAM store holds policies for — the position AWS account root credentials
//!   are in. Such a request is allowed.
//! * **A principal holding an attachment this emulator cannot read.** An AWS-managed policy
//!   belongs to AWS rather than to this account, so the IAM store holds no document for it;
//!   refusing on a grant this emulator cannot see would deny access AWS permits. An explicit
//!   `Deny` in a document that CAN be read still refuses, and a permissions boundary the store
//!   DOES hold still caps the grant.
//! * **An engine carrying no STS or IAM store**, where no session and no role can exist.
//!
//! An expired session credential speaks for nobody: it carries no document and no principal
//! spelling, so every action it asks for is refused — and the refusal names the credential's
//! STATE rather than the key id that was presented, which this module never quotes back. (In
//! the assembled emulator the layer that authenticates a request refuses an expired credential
//! before any handler runs.)

use std::sync::Arc;
use std::time::SystemTime;

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::service_common::audited_operation::CallKind;
use ::service_common::iam_authorization::{self as iam, Decision};
use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, OperationContext, ServerHttpProtocol, Service,
};

use crate::ops::types::shared_types::{AccessDeniedException, SCHEMA_ACCESS_DENIED_EXCEPTION};

/// The namespace this service's actions are published under, which is also its signing name
/// and its endpoint prefix: a policy statement spells one of them
/// `cost-optimization-hub:<OperationName>`.
pub const ACTION_PREFIX: &str = "cost-optimization-hub";

/// How IAM writes the resource of a request that addresses no single resource: every resource
/// the statement's own `Resource` element covers.
pub const EVERY_RESOURCE: &str = "*";

/// The wire error code this service refuses an unauthorized caller with: the shape
/// `com.amazonaws.costoptimizationhub#AccessDeniedException`, which `common_errors` lists for
/// every operation of this service.
pub const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The HTTP status that shape's `@httpError` declares.
pub const ACCESS_DENIED_STATUS: u16 = 403;

/// What a refusal names as the principal of a request whose session credential has already
/// expired: that credential speaks for nobody, and the key it presented is not quoted back.
const EXPIRED_CREDENTIAL_PRINCIPAL: &str = "an expired session credential";

/// The IAM action `operation` is performed under: `cost-optimization-hub:<OperationName>`.
#[must_use]
pub fn action_for(operation: &str) -> String {
    iam::iam_action(ACTION_PREFIX, operation)
}

/// `Some(message)` when IAM does not let the calling principal perform
/// `cost-optimization-hub:<operation>` — the sentence the refusal carries — and `None` when it
/// does.
///
/// Asked with NO store guard of this service held, and before anything the request named is
/// read, so a refused call tells an unauthorized caller nothing about the account's data.
///
/// Resolving the caller goes through STS's own resolution, which materialises the session
/// expiries the clock has already made due before it answers: that write is owed at the same
/// instant whether or not anybody called, which is why a REPORTING operation of this service
/// may take this decision too.
#[must_use]
pub fn refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    operation: &str,
) -> Option<String> {
    let action = action_for(operation);
    let caller = caller(engine, ctx);
    decided(&caller, &action)
}

/// The sentence refusing `action` for `caller`, or `None` when IAM allows it.
///
/// IAM's order: an explicit `Deny` in a document that CAN be read refuses the request whatever
/// else the principal carries; otherwise a grant is needed, which a caller this gate does not
/// bound has by definition (see the module docs); and a grant is capped by the permissions
/// boundary, since "a permissions boundary sets the maximum permissions that an identity-based
/// policy can grant" (IAM, permissions boundaries) — a cap takes permissions away and grants
/// none of its own, so a call only the cap allows is refused as if the cap had allowed nothing.
fn decided(caller: &Caller, action: &str) -> Option<String> {
    // An identity-based document states no `Principal` element, and this service publishes no
    // resource-based policy of its own (its model declares no policy operation and no policy
    // member), so the decision rests on the action and the resource.
    let request = iam::Request::new(action, EVERY_RESOURCE, &caller.principals);
    let said = iam::identity_decision(&caller.documents, &request);
    // Whether anything the principal carries grants the call at all. A caller this gate does
    // not bound is granted by definition, but an explicit `Deny` in a document that CAN be read
    // still wins over every grant.
    let granted = iam::is_allowed(said, Decision::NotStated)
        || (said != Decision::Denied && caller.identity_is_unbounded());
    // The ceiling in force on the principal. A call an identity-based policy explicitly DENIES
    // is already refused on that deny, so no ceiling is read for it.
    let capped = match (said == Decision::Denied, &caller.boundary) {
        (false, Some(boundary)) => {
            iam::identity_decision(::std::slice::from_ref(boundary), &request)
        }
        _ => Decision::Allowed,
    };
    if granted && capped == Decision::Allowed {
        return None;
    }
    // An explicit deny is a fact about the document that carries it, so the refusal names that
    // document; otherwise the refusal names the document that WITHHELD the grant — the
    // principal's own policies where nothing granted the call, and the boundary where they
    // granted it and the ceiling did not.
    let reason = if said == Decision::Denied {
        iam::IDENTITY_POLICY_EXPLICIT_DENY.to_string()
    } else if capped == Decision::Denied {
        iam::PERMISSIONS_BOUNDARY_EXPLICIT_DENY.to_string()
    } else if !granted {
        iam::no_identity_policy_allows(action)
    } else {
        iam::no_permissions_boundary_allows(action)
    };
    Some(not_authorized(&caller.arn, action, &reason))
}

/// The refusal IAM states an authorization failure with: who was refused, which action, and
/// which of IAM's rules refused it.
///
/// Every action of this service is judged against [`EVERY_RESOURCE`] (see the module docs), so
/// the sentence names no resource: there is nothing to name in it, which is why the shared
/// crate's resource-bearing forms do not word it. Every value comes from the request and from
/// the stored policies, and the reason clause is the shared crate's own.
fn not_authorized(principal: &str, action: &str, reason: &str) -> String {
    format!("User: {principal} is not authorized to perform: {action} {reason}")
}

/// The principal a request speaks for, and everything the decision is made from.
#[derive(Debug, Clone, Default)]
struct Caller {
    /// The principal's ARN, as `sts:GetCallerIdentity` reports it — what a refusal names.
    arn: String,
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

    /// Read what the IAM identity `identity_arn` names may do, through the IAM service's OWN
    /// accessors: the documents in force on it, whether it carries an attachment whose document
    /// this emulator cannot read, and the permissions boundary that caps it.
    fn read_policies_of(
        &mut self,
        store: &iam_store::ComAmazonawsIamAwsidentitymanagementv20100508State,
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

/// The principal this request speaks for, with the identity-based policies in force on it.
fn caller<Eng: Send + Sync + 'static>(engine: &Eng, ctx: &OperationContext<'_>) -> Caller {
    let access_key_id = ::engine::extract_akid(&ctx.parts().headers);
    let identity = match sts_store::service_state(engine) {
        Some(sts) => sts_store::resolve_caller(
            &mut sts.lock(),
            &access_key_id,
            SystemTime::now(),
            ctx.credential_store(),
        ),
        // No STS store on this engine: the only identity a request can present is the account's
        // own published credential.
        None => Ok(sts_store::ambient_identity()),
    };
    let identity = match identity {
        // The session credential has expired, so it speaks for nobody: no documents, no
        // principal spelling, and every action it asks for falls to the default deny.
        Err(_) => {
            return Caller {
                arn: EXPIRED_CREDENTIAL_PRINCIPAL.to_string(),
                ..Caller::default()
            };
        }
        Ok(identity) => identity,
    };

    let mut caller = Caller {
        account_credential: identity.arn == sts_store::ambient_identity().arn,
        principals: vec![identity.arn.clone()],
        arn: identity.arn,
        ..Caller::default()
    };
    let Some(iam) = iam_store::service_state(engine) else {
        return caller;
    };
    let store = iam.lock();
    // A LONG-TERM access key: STS's store holds SESSIONS, so its answer for a key it never
    // minted is the account's ambient identity — but IAM's store maps an access key id to the
    // user that owns it (`access_keys`, the map IAM's own `GetUser` resolves a caller through),
    // so a request signed with one speaks for THAT user and is judged on the user's policies
    // rather than served as the account. A key the IAM store does not hold either really is the
    // account's own published credential.
    if caller.account_credential {
        if let Some(user_arn) = store
            .access_keys
            .get(&access_key_id)
            .and_then(|record| store.users.get(&record.user_key))
            .map(|user| user.arn.clone())
        {
            caller.account_credential = false;
            caller.arn = user_arn.clone();
            caller.principals = vec![user_arn];
        }
    }
    if let Some(role_name) = ::service_common::iam_role::assumed_role_session_role_name(&caller.arn)
    {
        // An assumed-role session's permissions are the ROLE's, and the role is addressed by the
        // ARN the account holds it under — which carries its PATH, where the session ARN does
        // not.
        if let Some(role_arn) = store
            .roles
            .get(&iam_store::name_key(role_name))
            .map(|held| held.arn.clone())
        {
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

/// One row of this service's routing table served behind the IAM decision: only a call IAM
/// permits reaches what this wrapper serves.
///
/// It holds no operation of its own beyond the dispatch it wraps: the one it serves a permitted
/// request through is the row the audited table built — this service's structured-refusal
/// envelope around the audited operation — so the framework still owns the whole
/// deserialize -> validate -> handle -> serialize sequence and every status, code and message it
/// answers with.
pub struct Authorized<Eng> {
    /// The operation shape name, which is both this row's routing key and the name of the IAM
    /// action the request is judged under — and the `eventName` the record of a refused call
    /// carries.
    name: &'static str,
    /// The shared engine, so the principal's policies are read from the one store every service
    /// of this emulator shares.
    engine: Arc<Eng>,
    /// What the wrapped operation's own semantics make of a call to it, for the record of a call
    /// this gate REFUSES: the kind is the event's `readOnly`, so a refused write is recorded as
    /// a write exactly as the write itself would have been.
    kind: CallKind,
    /// Serves the request the decision admitted.
    served: Box<dyn ErasedOperation>,
}

impl<Eng> Authorized<Eng> {
    /// Put `served`, already constructed from the shared engine, behind the IAM decision,
    /// recording a refused call as a management event of `kind`.
    pub fn new(
        name: &'static str,
        engine: Arc<Eng>,
        kind: CallKind,
        served: Box<dyn ErasedOperation>,
    ) -> Self {
        Self {
            name,
            engine,
            kind,
            served,
        }
    }
}

/// The refusal as this endpoint puts it on the wire: this service's own modelled
/// `AccessDeniedException`, rendered through the service's own protocol, so it is the envelope
/// every other error of this endpoint is rendered in.
fn denied_response(protocol: &dyn ServerHttpProtocol, message: &str) -> RtResponse {
    let refused = AccessDeniedException {
        message: message.to_string(),
    };
    match protocol.serialize_error(
        &refused,
        &SCHEMA_ACCESS_DENIED_EXCEPTION,
        ACCESS_DENIED_CODE,
        ACCESS_DENIED_STATUS,
    ) {
        Ok(response) => response,
        // The envelope is built from this crate's own schema and a message of its own, so it
        // cannot fail to render; a failure is still answered rather than leaving the caller
        // waiting, and it is answered as a REFUSAL, never as a success.
        Err(failed) => {
            ::tracing::warn!(
                error = %failed,
                "the authorization refusal could not be rendered in this service's envelope"
            );
            RtResponse::new(
                ::aws_smithy_runtime_api::http::StatusCode::try_from(ACCESS_DENIED_STATUS)
                    .expect("403 is a status code"),
                ::aws_smithy_types::body::SdkBody::from(
                    format!("{{\"__type\":\"{ACCESS_DENIED_CODE}\"}}").as_bytes(),
                ),
            )
        }
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for Authorized<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // Read the protocol out before anything is awaited: `&dyn ErasedServiceDefinition`
            // is not `Sync` and this future is. The protocol itself is.
            let protocol: &dyn ServerHttpProtocol = svc.definition().protocol();
            // WHICH operation this is: the name this row serves, which is the routing key the
            // protocol resolves for it, so the action asked about cannot drift from the
            // operation served.
            if let Some(message) = refusal(&*self.engine, ctx, self.name) {
                ::tracing::info!(
                    operation = %self.name,
                    "iam does not allow this caller to perform this action"
                );
                let response = denied_response(protocol, &message);
                // The refused call is a management event of this service too: event history
                // holds the calls this account's API answered, and a client alarming on denied
                // attempts reads exactly these. Recorded here because the call reaches no
                // handler, so the shared wrapper around the operation never sees it (see
                // [`super::management_events`]), and as the LAST thing before the answer is
                // returned, with nothing awaited in between.
                super::management_events::record_refused_at_authorization(
                    &*self.engine,
                    ctx,
                    self.name,
                    self.kind,
                    &message,
                );
                return response;
            }
            self.served.run(svc, req, ctx).await
        })
    }

    /// The wrapped dispatch's own answer: `None` is "defer to the modelled operation the routing
    /// key names", so wrapping must not change which schemes sign an operation.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.served.auth_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one stored document says about `action`, through the shared evaluator this gate
    /// consults.
    fn decision(document: &str, action: &str) -> Decision {
        iam::identity_decision(
            &[document.to_string()],
            &iam::Request::new(action, EVERY_RESOURCE, &[]),
        )
    }

    /// RULE: the action this gate asks about is `cost-optimization-hub:<OperationName>`, so a
    /// policy scoped to this service's actions covers every operation of it and nothing outside
    /// it. The operation list is this service's whole surface
    /// (`smithy_query(query="digest")`).
    #[test]
    fn the_action_asked_about_carries_this_services_prefix() {
        let document = r#"{"Statement":[{"Effect":"Allow","Action":"cost-optimization-hub:*",
             "Resource":"*"}]}"#;
        for operation in [
            "GetPreferences",
            "GetRecommendation",
            "ListEfficiencyMetrics",
            "ListEnrollmentStatuses",
            "ListRecommendationSummaries",
            "ListRecommendations",
            "UpdateEnrollmentStatus",
            "UpdatePreferences",
        ] {
            let action = action_for(operation);
            let reached = decision(document, &action);
            assert_eq!(
                reached,
                Decision::Allowed,
                "case {operation:?}: expected cost-optimization-hub:* to allow {action}, got \
                 {reached:?}"
            );
        }
        let outside = decision(document, "ce:GetCostAndUsage");
        assert_eq!(
            outside,
            Decision::NotStated,
            "case \"another service\": expected cost-optimization-hub:* to grant nothing \
             outside this service, got {outside:?}"
        );
    }

    /// RULE: a policy that names ONE action of this service grants that action and withholds
    /// every other one, which is what makes a call the caller may not perform refusable.
    #[test]
    fn a_policy_naming_one_action_grants_only_that_action() {
        let document = r#"{"Statement":[{"Effect":"Allow",
             "Action":"cost-optimization-hub:ListEnrollmentStatuses","Resource":"*"}]}"#;
        // (case, the operation asked for, what the document says about it)
        let rows: [(&str, &str, Decision); 3] = [
            (
                "the granted action",
                "ListEnrollmentStatuses",
                Decision::Allowed,
            ),
            (
                "a write of the same service",
                "UpdateEnrollmentStatus",
                Decision::NotStated,
            ),
            (
                "another read of the same service",
                "GetPreferences",
                Decision::NotStated,
            ),
        ];
        for (case, operation, expected) in rows {
            let reached = decision(document, &action_for(operation));
            assert_eq!(
                reached, expected,
                "case {case:?}: expected {expected:?} for {operation}, got {reached:?}"
            );
        }
    }

    /// RULE: the refusal names the principal, the action and which of IAM's rules refused it,
    /// every part taken from the request and the stored policies — and it names no resource,
    /// because every action of this service is judged against every resource.
    #[test]
    fn the_refusal_names_the_principal_the_action_and_the_rule() {
        let principal = "arn:aws:sts::000000000000:assumed-role/hub-reader/session-1";
        let action = action_for("UpdateEnrollmentStatus");
        // (case, the clause IAM's rule states)
        let rows: [(&str, String); 2] = [
            (
                "no policy allows it",
                iam::no_identity_policy_allows(&action),
            ),
            (
                "an explicit deny",
                iam::IDENTITY_POLICY_EXPLICIT_DENY.to_string(),
            ),
        ];
        for (case, reason) in rows {
            let message = not_authorized(principal, &action, &reason);
            assert_eq!(
                message,
                format!("User: {principal} is not authorized to perform: {action} {reason}"),
                "case {case:?}: expected IAM's wording, got {message:?}"
            );
            assert!(
                !message.contains("on resource:"),
                "case {case:?}: expected no resource clause, got {message:?}"
            );
        }
    }
}
