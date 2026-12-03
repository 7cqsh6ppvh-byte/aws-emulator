// SPDX-License-Identifier: CC0-1.0

//! Whether IAM lets a request perform the action it asks for — the authorization step the
//! operations whose model declares `AccessDeniedException` run BEFORE they read or write a
//! record.
//!
//! AWS decides authorization at the IAM layer, ahead of the service looking at the
//! request's own input, so a caller whose identity-based policies do not permit the action
//! is told it is not authorized rather than told anything about the resource it named, and
//! the call changes nothing. `AccessDeniedException` (HTTP 403) is the modelled answer for
//! exactly that, and it is declared on every operation of this model that addresses a
//! portal, a portal product, one of a product's pages, or a custom domain name.
//!
//! Three pieces, each held in exactly one place:
//!
//! 1. **who** — the principal the request's access key id speaks for: the session STS
//!    minted that key for (`sts_store::resolve_caller`, the same record
//!    `sts:GetCallerIdentity` answers from, so the principal a refusal blames is the one
//!    the caller reads back for the credentials it signed with), else the IAM user that
//!    owns the long-term key, else the account's own published credential;
//! 2. **what it may do** — the identity-based policy documents the IAM store holds for
//!    that principal and the permissions boundary that caps them, read through the IAM
//!    service's OWN accessors (`principal_policies`,
//!    `permissions_boundary_document`), where the collection rule itself lives — so a
//!    document `iam:PutRolePolicy` wrote takes effect on the next request and deleting it
//!    lifts it again;
//! 3. **the decision** — [`::service_common::iam_authorization`], the ONE shared evaluation
//!    of those documents against `(action, resource)`, so this service and every other one
//!    handed the same documents answer alike: an explicit `Deny` wins, otherwise an `Allow`
//!    about the request grants it, and with neither the request falls to IAM's default
//!    deny.
//!
//! Only the store LOOKUPS live here; neither the decision nor the ARN readings do. The
//! lookups stay in this crate because hoisting them into `service-common` would make every
//! service that depends on that crate link the IAM and STS service crates. WHICH IAM entity
//! a principal ARN names carries no such dependency, so it is read through the shared
//! [`::service_common::iam_role`] rather than parsed again here.
//!
//! The resource a request is judged against is the one its OWN input addresses, named by
//! this service's ARN convention — the resource's REST path, which is what
//! [`crate::state::portal_arn`] and its siblings build — and, for a call that addresses the
//! COLLECTION rather than one member of it (a create, a list), that same builder handed
//! [`ANY_MEMBER`], which is how IAM writes the resource of such a call.
//!
//! The api-level operations of this model (apis, routes, integrations, stages, …) declare
//! no `AccessDeniedException` at all, so there is no modelled answer for them to refuse an
//! unauthorized caller with and this gate is not asked about them.
//!
//! ## The callers this gate does not bound
//!
//! * **The account's own published credential.** A request whose access key id neither STS
//!   nor IAM holds a record for resolves to the account's own identity, which is not a
//!   principal the IAM store holds policies for — the position AWS account root
//!   credentials are in. Such a request is allowed.
//! * **A principal holding an attachment this emulator cannot read.** An AWS-managed policy
//!   belongs to AWS rather than to this account, so the IAM store holds no document for it;
//!   refusing on a grant this emulator cannot see would deny access AWS permits. An explicit
//!   `Deny` in a document that CAN be read still refuses, and a permissions boundary the
//!   store DOES hold still caps the grant.
//! * **An engine carrying no STS or IAM store**, where no session and no role can exist.
//!
//! An expired session credential speaks for nobody: it carries no documents and no
//! principal spelling, so every action it asks for is refused. (A session the
//! authenticating layer has already refused never reaches a handler at all.)
//!
//! LOCK ORDER: the STS registry's lock and then the IAM store's, each taken and released in
//! turn BEFORE this service's own store lock is taken — every caller authorizes first and
//! reaches the store after. Neither of those services reads this one's state.

use std::time::SystemTime;

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::service_common::iam_authorization::{self as iam, Decision};

use crate::ops::types::AccessDeniedException;

/// This service's IAM action prefix: an action is `apigateway:<OperationName>` ("Actions
/// defined by Amazon API Gateway Management V2", IAM Service Authorization Reference),
/// which is this service's `arnNamespace` (`smithy_query(query="service_info")`) — the same
/// string every ARN this service mints spells ([`crate::state::ARN_SERVICE`]).
pub const ACTION_PREFIX: &str = crate::state::ARN_SERVICE;

/// What a refusal names as the principal of a request whose session credential has already
/// expired: that credential speaks for nobody, and the key it presented is not quoted back.
const EXPIRED_CREDENTIAL_PRINCIPAL: &str = "an expired session credential";

/// The identifier a call that addresses a COLLECTION of this service's resources is judged
/// under, rather than one member of it: a create, whose resource does not exist yet, and a
/// list, whose resource is every member there is.
///
/// Handed to the SAME ARN builder a member ARN comes from
/// ([`crate::state::portal_arn`] and its siblings), so the collection's ARN is the member
/// ARNs' own prefix followed by IAM's any-run wildcard and a policy written about one covers
/// the other — and no second spelling of a resource path exists to drift from the first.
pub const ANY_MEMBER: &str = "*";

/// Authorize this request, where `operation` is the operation's own name
/// ([`smithy_server_runtime::Operation::NAME`]) and `resource` the ARN the request
/// ADDRESSES.
///
/// `Ok(())` for a request IAM permits (and for every caller this gate does not bound, see
/// the module docs); the modelled refusal otherwise, which each operation returns as its
/// own `AccessDeniedException`. Call it BEFORE the store is reached, and with an ARN built
/// from what the request carried rather than from a stored record, so the decision does not
/// depend on whether that resource exists — which is also what keeps a refused call from
/// telling an unauthorized caller whether it does.
///
/// Resolving the caller goes through STS's own `resolve_caller`, which first materialises
/// the session expiries the clock has already made due; that write is owed at the same
/// instant whether or not anybody called, which is why a REPORTING operation of this service
/// may take this decision too.
pub fn authorize<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    operation: &str,
    resource: &str,
) -> Result<(), AccessDeniedException> {
    let action = format!("{ACTION_PREFIX}:{operation}");
    let caller = caller(engine, ctx);
    // The principal spellings travel with the request because that is what a statement's
    // `Principal` element would be matched against; an identity-based document states no
    // such element, and this service publishes no resource-based policy over these
    // resources, so the decision below rests on the action and the resource.
    let request = iam::Request::new(&action, resource, &caller.principals);
    let identity_said = iam::identity_decision(&caller.documents, &request);
    // The decision is taken FIRST, so an explicit `Deny` in a document that CAN be read
    // refuses the request whatever else the principal carries — including a grant this
    // emulator cannot read, which only lifts the DEFAULT deny of a request no readable
    // statement allows (see the module docs).
    if identity_said == Decision::Denied {
        return Err(not_authorized(
            &caller.arn,
            &action,
            resource,
            "with an explicit deny in an identity-based policy",
        ));
    }
    let granted =
        iam::is_allowed(identity_said, Decision::NotStated) || caller.identity_is_unbounded();
    if !granted {
        return Err(not_authorized(
            &caller.arn,
            &action,
            resource,
            &format!("because no identity-based policy allows the {action} action"),
        ));
    }
    // "A permissions boundary sets the maximum permissions that an identity-based policy
    // can grant" (IAM, permissions boundaries): a grant the boundary does not also allow is
    // not a permission the principal has. The account's own credential carries none.
    if let Some(boundary) = &caller.boundary {
        let reason = match iam::identity_decision(::std::slice::from_ref(boundary), &request) {
            Decision::Allowed => return Ok(()),
            // An explicit deny is a fact about the boundary document, so the refusal names
            // it; a boundary that merely states nothing withheld the grant the
            // identity-based policies gave.
            Decision::Denied => "with an explicit deny in a permissions boundary".to_string(),
            Decision::NotStated => {
                format!("because no permissions boundary allows the {action} action")
            }
        };
        return Err(not_authorized(&caller.arn, &action, resource, &reason));
    }
    Ok(())
}

/// The refusal IAM states an authorization failure with: who was refused, which action, on
/// which resource, and which of IAM's two rules refused it. Every value in it comes from the
/// request and from the stored policies — the principal from the credential the request
/// presented, the action from the operation it named, the resource from the ARN it
/// addressed.
fn not_authorized(
    principal: &str,
    action: &str,
    resource: &str,
    reason: &str,
) -> AccessDeniedException {
    AccessDeniedException {
        message: Some(format!(
            "User: {principal} is not authorized to perform: {action} on resource: \
             {resource} {reason}"
        )),
    }
}

/// The principal a request speaks for, and everything the decision is made from.
///
/// `pub(super)` for the sibling gate that judges a request against the action of ANOTHER
/// service this one performs on the caller's behalf
/// ([`super::log_delivery_authorization`]): one request must not be read as speaking for two
/// principals, so there is one reading of who it is and what it may do.
#[derive(Debug, Clone)]
pub(super) struct Caller {
    /// The principal's ARN, as `sts:GetCallerIdentity` reports it — what a refusal names.
    pub(super) arn: String,
    /// Every spelling of the principal: the session ARN STS reports, and the ARN of the IAM
    /// role behind an assumed-role session.
    pub(super) principals: Vec<String>,
    /// The identity-based policy documents in force on the principal.
    pub(super) documents: Vec<String>,
    /// The permissions boundary in force on the principal, when it carries one whose
    /// document this emulator holds.
    pub(super) boundary: Option<String>,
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
    pub(super) fn identity_is_unbounded(&self) -> bool {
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

/// The two stores the PRINCIPAL an access key id speaks for is resolved in: the SESSION it
/// was minted for lives in STS's store, and the IAM user that owns a long-term key lives in
/// IAM's.
///
/// Resolved from the engine once ([`PrincipalStores::of`]) and then held, so a surface the
/// core hands a BYTE STREAM rather than a request — the socket a WEBSOCKET api's data plane
/// is served on, which has no engine handle of its own — asks the same question through the
/// same stores as an operation does
/// ([`crate::service::websocket::transport`]).
#[derive(Clone, Default)]
pub(super) struct PrincipalStores {
    sts: Option<::engine::ServiceState<sts_store::StsState>>,
    iam: Option<
        ::engine::ServiceState<
            ::service_com_amazonaws_iam_awsidentitymanagementv20100508::ComAmazonawsIamAwsidentitymanagementv20100508State,
        >,
    >,
}

impl PrincipalStores {
    /// The two stores as `engine` carries them; either is `None` on an engine that does not
    /// carry that service at all.
    pub(super) fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Self {
        Self {
            sts: sts_store::service_state(engine),
            iam: iam_store::service_state(engine),
        }
    }

    /// Who the credential `access_key_id` speaks for: the identity of the SESSION STS minted
    /// that key for (the same record `sts:GetCallerIdentity` answers from), else the IAM user
    /// that owns the long-term key, else the account's own published credential — and `None`
    /// for a session credential that has EXPIRED, which speaks for nobody.
    ///
    /// The ONE reading of that question in this crate, so a request's principal is the same
    /// whichever surface asked: the authorization gate below, and the identity a WebSocket
    /// connection's calls report.
    ///
    /// Resolving goes through STS's own `resolve_caller`, which first materialises the session
    /// expiries the clock has already made due; that write is owed at the same instant whether
    /// or not anybody called.
    pub(super) fn identity(
        &self,
        access_key_id: &str,
        credential_store: &::emulator_server::CredentialStore,
    ) -> Option<sts_store::Identity> {
        let resolved = match &self.sts {
            Some(sts) => sts_store::resolve_caller(
                &mut sts.lock(),
                access_key_id,
                SystemTime::now(),
                credential_store,
            )
            .ok()?,
            // No STS store on this engine: the only identity a request can present is the
            // account's own published credential.
            None => sts_store::ambient_identity(),
        };
        if resolved.arn != sts_store::ambient_identity().arn {
            return Some(resolved);
        }
        // A LONG-TERM access key: STS's store holds SESSIONS, so its answer for a key it never
        // minted is the account's ambient identity — but IAM's store maps an access key id to
        // the user that owns it (`access_keys`, the map IAM's own `GetUser` resolves a caller
        // through), so a request signed with one speaks for THAT user. A key the IAM store
        // does not hold either really is the account's own published credential.
        let Some(iam) = &self.iam else {
            return Some(resolved);
        };
        let store = iam.lock();
        let held = store
            .access_keys
            .get(access_key_id)
            .and_then(|record| store.users.get(&record.user_key));
        Some(match held {
            Some(user) => sts_store::Identity {
                user_id: user.user_id.clone(),
                account: resolved.account,
                arn: user.arn.clone(),
            },
            None => resolved,
        })
    }
}

/// The principal this request speaks for, with the identity-based policies in force on it.
pub(super) fn caller<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> Caller {
    let access_key_id = ::engine::extract_akid(&ctx.parts().headers);
    let resolved = PrincipalStores::of(engine).identity(&access_key_id, ctx.credential_store());
    let Some(identity) = resolved else {
        // The session credential has expired, so it speaks for nobody: no documents, no
        // principal spelling, and every action it asks for falls to the default deny. The
        // key id it presented is NOT quoted back — this module echoes no value of the
        // request — and in the assembled emulator the layer that authenticates a request
        // refuses an expired credential before any handler runs.
        return Caller {
            arn: EXPIRED_CREDENTIAL_PRINCIPAL.to_string(),
            principals: Vec::new(),
            documents: Vec::new(),
            boundary: None,
            account_credential: false,
            unreadable_attachment: false,
        };
    };

    let mut caller = Caller {
        // Set when the resolution above landed on the account's own published credential,
        // which holds no IAM policies: a key STS minted no session for and IAM holds no user
        // for is that credential.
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

    /// The decision one stored document reaches about an action on a resource, through the
    /// shared evaluator this gate consults.
    fn decision(document: &str, action: &str, resource: &str) -> Decision {
        iam::identity_decision(
            &[document.to_string()],
            &iam::Request::new(action, resource, &[]),
        )
    }

    /// RULE: the action this gate asks about is `apigateway:<OperationName>`, so a policy
    /// scoped to this service's actions covers every operation of it and nothing outside it.
    #[test]
    fn the_action_asked_about_carries_this_services_prefix() {
        let document =
            r#"{"Statement":[{"Effect":"Allow","Action":"apigateway:*","Resource":"*"}]}"#;
        // Every operation of this model that declares `AccessDeniedException`, which is the
        // set this gate is asked about.
        for operation in [
            "CreatePortal",
            "GetPortal",
            "UpdatePortal",
            "DeletePortal",
            "ListPortals",
            "PublishPortal",
            "DisablePortal",
            "PreviewPortal",
            "CreatePortalProduct",
            "GetPortalProduct",
            "UpdatePortalProduct",
            "DeletePortalProduct",
            "ListPortalProducts",
            "CreateDomainName",
        ] {
            let action = format!("{ACTION_PREFIX}:{operation}");
            let reached = decision(document, &action, "*");
            assert_eq!(
                reached,
                Decision::Allowed,
                "case {operation:?}: expected apigateway:* to allow {action}, got {reached:?}"
            );
        }
        let outside = decision(document, "execute-api:Invoke", "*");
        assert_eq!(
            outside,
            Decision::NotStated,
            "case \"another service\": expected apigateway:* to grant nothing outside this \
             service, got {outside:?}"
        );
    }

    /// RULE: a collection's ARN is the member ARNs' own prefix followed by the wildcard, so
    /// a policy written about one covers the other.
    #[test]
    fn a_collections_arn_shares_the_prefix_of_its_members() {
        // (case, the collection's ARN, a member ARN of that collection)
        let region = "us-west-2";
        let rows: &[(&str, String, String)] = &[
            (
                "portals",
                crate::state::portal_arn(region, ANY_MEMBER),
                crate::state::portal_arn(region, "abcdefghij"),
            ),
            (
                "portal products",
                crate::state::portal_product_arn(region, ANY_MEMBER),
                crate::state::portal_product_arn(region, "klmnopqrst"),
            ),
            (
                "a product's pages",
                crate::state::product_page_arn(region, "klmnopqrst", ANY_MEMBER),
                crate::state::product_page_arn(region, "klmnopqrst", "uvwxyz0123"),
            ),
            (
                "custom domain names",
                crate::state::domain_name_arn(ANY_MEMBER, region),
                crate::state::domain_name_arn("api.example.com", region),
            ),
        ];
        for (case, collection, member) in rows {
            let shared = collection.trim_end_matches(ANY_MEMBER);
            assert!(
                member.starts_with(shared),
                "case {case:?}: expected the member ARN {member:?} to sit under the \
                 collection {collection:?}"
            );
            let document = format!(
                r#"{{"Statement":[{{"Effect":"Deny","Action":"apigateway:*","Resource":"{collection}"}}]}}"#
            );
            let reached = decision(&document, "apigateway:GetPortal", member);
            assert_eq!(
                reached,
                Decision::Denied,
                "case {case:?}: expected a deny written about {collection:?} to cover \
                 {member:?}, got {reached:?}"
            );
        }
    }

    /// RULE: the refusal names the principal, the action, the resource the request addressed
    /// and which of IAM's rules refused — every part taken from the request and the stored
    /// policies.
    #[test]
    fn the_refusal_names_the_principal_the_action_and_the_resource() {
        let principal = "arn:aws:sts::000000000000:assumed-role/portal-author/session-1";
        let resource = crate::state::portal_arn("us-west-2", ANY_MEMBER);
        let action = format!("{ACTION_PREFIX}:CreatePortal");
        let reason = "with an explicit deny in an identity-based policy";
        let refusal = not_authorized(principal, &action, &resource, reason);
        let message = refusal.message.unwrap_or_default();
        assert_eq!(
            message,
            format!(
                "User: {principal} is not authorized to perform: {action} on resource: \
                 {resource} {reason}"
            ),
            "case \"an explicit deny\": expected IAM's wording, got {message:?}"
        );
    }
}
