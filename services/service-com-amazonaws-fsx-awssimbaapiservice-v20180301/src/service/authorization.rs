// SPDX-License-Identifier: CC0-1.0

//! Whether IAM lets the CALLER of a request to this service perform the action it asks for —
//! the decision every operation takes BEFORE it reads or writes a file system, a volume, a
//! snapshot or a backup.
//!
//! Every request to an AWS service is signed, and the credential it is signed with speaks
//! for a principal: an IAM user's long-term access key, or a temporary session the token
//! service minted for a ROLE — which is what a call made from inside a compute environment
//! running under an execution role presents. AWS decides such a request at the IAM layer,
//! ahead of the service looking at the resource the request named: a principal whose
//! policies do not allow the action is told it is not authorized and nothing about that
//! resource, and the call has NO effect — a refused `CreateSnapshot` stores no snapshot and
//! a refused `DeleteFileSystem` leaves the file system where it was.
//!
//! Three pieces, each held in exactly one place:
//!
//! 1. **who** — the principal the request's access key id speaks for: the session the token
//!    service minted that key for ([`sts_store::resolve_caller`], the same place
//!    `sts:GetCallerIdentity` answers from, so the principal a refusal blames is the one the
//!    caller reads back for the credentials it signed with), else the IAM user that holds
//!    the long-term key, else the account's own published credential;
//! 2. **what it may do** — the identity-based policy documents the IAM store holds for that
//!    principal and the permissions boundary that caps them, read through the IAM service's
//!    OWN accessors (`principal_policies`, `permissions_boundary_document`), where the
//!    collection rule itself lives — so a document `iam:PutRolePolicy` wrote takes effect on
//!    the next request and deleting it lifts it again;
//! 3. **the decision** — [`::service_common::iam_authorization`], the tree's ONE evaluation
//!    of those documents against `(action, resource)`, and the SENTENCE a refusal carries,
//!    which is that module's `not_authorized_by_identity_policy` and the reason clauses
//!    beside it, so nothing of IAM's wording is spelled here.
//!
//! Only the store LOOKUPS live here; neither the collection nor the decision does. The
//! lookups stay in this service crate because the IAM service crate depends on
//! `service-common`, so the shared crate cannot read IAM's store without a dependency
//! cycle.
//!
//! ## The action and the resource
//!
//! The action is `fsx:<OperationName>` ([`ACTION_PREFIX`]): `fsx` is this service's
//! `arnNamespace` and its `sigv4Name` alike (`smithy_query(query="service_info")`), which is
//! the namespace its actions are published under.
//!
//! The resource is what the request's OWN input addresses ([`addressed_resource`]), by the
//! ARN forms this namespace publishes — built from the identifiers the request carried and
//! the Region it was signed for rather than resolved out of the store, so the decision is
//! the same whether or not that resource exists here and a refusal tells an unauthorized
//! caller nothing about what the emulator holds. A create addresses the resource it is about
//! to mint, whose own id does not exist yet, so the id is IAM's wildcard; a request that
//! addresses no resource of its own (a listing, an account-level read) is judged against
//! [`ANY_RESOURCE`].
//!
//! ## How the refusal reaches the wire
//!
//! `AccessDeniedException` is one of the AWS COMMON errors, and this service's model
//! declares no shape for it (`smithy_query(query="service_info")` reports
//! `common_errors: ["BadRequest", "InternalServerError"]`): the refusal belongs to the
//! authorization layer in FRONT of the service rather than to any one of its operations. So
//! it is rendered here, in this service's own `awsJson1_1` envelope and under that code, by
//! the wrapper every modelled operation is served through ([`IamAuthorized`]) — which is
//! also what makes the decision ONE decision taken in one place, so no handler can forget
//! it and none of them takes it twice.
//!
//! ## The callers this gate does not bound
//!
//! * **The account's own published credential.** A request whose access key id neither the
//!   token service nor IAM holds a record for resolves to [`sts_store::ambient_identity`],
//!   which is not a principal the IAM store holds policies for — the position AWS account
//!   root credentials are in. Such a request is allowed.
//! * **A principal holding an attachment this emulator cannot read.** An AWS-managed policy
//!   belongs to AWS rather than to this account, so the IAM store holds no document for it;
//!   refusing on a grant this emulator cannot see would deny access AWS permits. An explicit
//!   `Deny` in a document that CAN be read still refuses, and a permissions boundary the
//!   store DOES hold still caps the grant.
//! * **An engine carrying no STS or IAM store**, where no session and no role can exist.
//! * **An operation the model marks `@optionalAuth`**, which is not a call IAM policies are
//!   evaluated for; this model marks none.
//!
//! An expired session credential speaks for nobody: it carries no document, so every action
//! it asks for is refused, and the refusal names that state rather than the key it
//! presented, which this module never quotes back.

use std::sync::Arc;
use std::time::SystemTime;

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::service_common::iam_authorization::{self as iam, Decision};
use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use aws_smithy_schema::{Schema, ShapeId, ShapeType};
use smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

/// This service's IAM action prefix: an action is `fsx:<OperationName>`, `fsx` being this
/// service's `arnNamespace` and SigV4 signing name alike
/// (`smithy_query(query="service_info")`) — the same string every ARN this service mints
/// spells.
pub const ACTION_PREFIX: &str = "fsx";

/// The resource an action that addresses nothing of its own is judged against, as IAM writes
/// it for such a request.
pub const ANY_RESOURCE: &str = "*";

/// The id of a resource a create has not minted yet, as IAM writes it: a create is judged
/// against the resources it could mint, not against one that exists.
const ANY_ID: &str = "*";

/// The wire error code of an identity-based authorization refusal, as the AWS "Common
/// Errors" table names it — what a client branches on for "not permitted". See the module
/// docs for why no shape of this model carries it.
pub const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The status AWS answers that common error under.
pub const ACCESS_DENIED_STATUS: u16 = 403;

/// What a refusal names as the principal of a request whose session credential has already
/// expired: that credential speaks for nobody, and the key it presented is not quoted back.
const EXPIRED_CREDENTIAL_PRINCIPAL: &str = "an expired session credential";

/// The `Message` member of the synthetic `AccessDeniedException` error shape.
static ACCESS_DENIED_MESSAGE: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#AccessDeniedException$Message",
        "smithy.framework",
        "Message",
    ),
    ShapeType::String,
    "Message",
    0,
)
.with_xml_name("Message");

/// Schema for the synthetic `AccessDeniedException` error shape.
///
/// Deliberately in the `smithy.framework` namespace, so it cannot collide with a modelled
/// shape: this service's model declares none for this code (see the module docs). The prose
/// member is spelled `Message`, as every error shape of this service's model spells it, and
/// the wire code comes from [`ACCESS_DENIED_CODE`] rather than from this schema.
static ACCESS_DENIED_SCHEMA: Schema = Schema::new_struct(
    ShapeId::from_static(
        "smithy.framework#AccessDeniedException",
        "smithy.framework",
        "AccessDeniedException",
    ),
    ShapeType::Structure,
    &[&ACCESS_DENIED_MESSAGE],
);

/// The payload of an `AccessDeniedException`: which principal was refused which action on
/// which resource, and why no grant was found.
#[derive(Debug, Clone)]
struct AccessDeniedException {
    message: String,
}

impl SerializableStruct for AccessDeniedException {
    fn serialize_members(&self, serializer: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        serializer.write_string(&ACCESS_DENIED_MESSAGE, self.message.as_str())?;
        Ok(())
    }
}

/// One modelled operation, served only to a caller IAM allows to perform it.
pub struct IamAuthorized<Eng> {
    /// The operation shape name, which is both this entry's routing key and the name of the
    /// IAM action the request is judged under.
    name: &'static str,
    /// The shared engine, so the principal's policies are read from the one store every
    /// service of this emulator shares.
    engine: Arc<Eng>,
    /// The operation this one wraps, served for every request IAM allows.
    operation: Box<dyn ErasedOperation>,
}

impl<Eng> IamAuthorized<Eng> {
    /// Put `operation`, already constructed from the shared engine, behind the IAM decision.
    pub fn new(name: &'static str, engine: Arc<Eng>, operation: Box<dyn ErasedOperation>) -> Self {
        Self {
            name,
            engine,
            operation,
        }
    }

    /// Whether the model requires a SigV4 signature for the wrapped operation, which is what
    /// makes it a call IAM policies are evaluated for (see the module docs). The schemes are
    /// the operation's OWN modelled ones, empty for `@optionalAuth`.
    fn signed(&self) -> bool {
        self.operation
            .auth_schemes()
            .is_some_and(|schemes| !schemes.is_empty())
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for IamAuthorized<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let refused = match self.signed() {
                true => refusal_message(&*self.engine, ctx, self.name, req),
                false => None,
            };
            if let Some(message) = refused {
                // Rendered and returned here, with nothing awaited after the protocol is
                // borrowed, exactly as this service's constraint refusal is.
                return denied_response(svc, message);
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// The MESSAGE of the refusal a request IAM does not allow is answered with, or `None` when
/// the caller may perform the action — which includes every caller this gate does not bound
/// (see the module docs).
///
/// Resolving the caller goes through the token service's own `resolve_caller`, which first
/// materialises the session expiries the clock has already made due; that write is owed at
/// the same instant whether or not anybody called, which is why a REPORTING operation of
/// this service takes this decision too.
fn refusal_message<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    operation: &str,
    req: &RtRequest,
) -> Option<String> {
    let action = iam::iam_action(ACTION_PREFIX, operation);
    let region = crate::state::request_region(&ctx.parts().headers);
    let resource = addressed_resource(operation, &region, req);
    let caller = caller(engine, ctx);
    // The principal spellings travel with the request because that is what a statement's
    // `Principal` element would be matched against; an identity-based document states no such
    // element, and this service publishes no resource-based policy — its model declares no
    // policy operation and no policy member — so the decision below rests on the action and
    // the resource.
    let request = iam::Request::new(&action, &resource, &caller.principals);
    let identity_said = iam::identity_decision(&caller.documents, &request);
    // The decision is taken FIRST, so an explicit `Deny` in a document that CAN be read
    // refuses the request whatever else the principal carries — including a grant this
    // emulator cannot read, which only lifts the DEFAULT deny of a request no readable
    // statement allows (see the module docs).
    if identity_said == Decision::Denied {
        return Some(iam::not_authorized_by_identity_policy(
            &caller.arn,
            &action,
            &resource,
            iam::IDENTITY_POLICY_EXPLICIT_DENY,
        ));
    }
    if !(iam::is_allowed(identity_said, Decision::NotStated) || caller.unbounded()) {
        return Some(iam::not_authorized_by_identity_policy(
            &caller.arn,
            &action,
            &resource,
            &iam::no_identity_policy_allows(&action),
        ));
    }
    // "A permissions boundary sets the maximum permissions that an identity-based policy can
    // grant" (IAM, permissions boundaries): a grant the boundary does not also allow is not a
    // permission the principal has. The account's own credential carries none.
    let boundary = caller.boundary.as_ref()?;
    let reason = match iam::identity_decision(::std::slice::from_ref(boundary), &request) {
        Decision::Allowed => return None,
        // An explicit deny is a fact about the boundary document, so the refusal names it; a
        // boundary that merely states nothing withheld the grant the identity-based policies
        // gave.
        Decision::Denied => iam::PERMISSIONS_BOUNDARY_EXPLICIT_DENY.to_string(),
        Decision::NotStated => iam::no_permissions_boundary_allows(&action),
    };
    Some(iam::not_authorized_by_identity_policy(
        &caller.arn,
        &action,
        &resource,
        &reason,
    ))
}

/// The refusal as this service puts it on the wire: the AWS-common `AccessDeniedException`,
/// rendered in the same envelope every other error of this service is rendered in and under
/// the code an AWS client resolves the error class from.
fn denied_response(svc: &dyn Service, message: String) -> RtResponse {
    let refused = AccessDeniedException {
        message: message.clone(),
    };
    let rendered = svc.definition().protocol().serialize_error(
        &refused,
        &ACCESS_DENIED_SCHEMA,
        ACCESS_DENIED_CODE,
        ACCESS_DENIED_STATUS,
    );
    match rendered {
        Ok(response) => response,
        // The envelope is built from this module's own schema and a message of its own, so it
        // cannot fail to render; a failure is still answered rather than letting the caller
        // wait on nothing, and it is answered as a REFUSAL, never as a success.
        Err(failed) => {
            tracing::warn!(
                error = %failed,
                "the authorization refusal could not be rendered in this service's envelope"
            );
            ::aws_smithy_runtime_api::http::Response::new(
                ::aws_smithy_runtime_api::http::StatusCode::try_from(ACCESS_DENIED_STATUS)
                    .expect("403 is a status"),
                ::aws_smithy_types::body::SdkBody::from(
                    format!("{{\"__type\":\"{ACCESS_DENIED_CODE}\"}}").as_bytes(),
                ),
            )
        }
    }
}

/// The resource ARN this request ADDRESSES, read off the request itself.
///
/// The identifiers of this service's resources are the members below, each named after the
/// resource type whose ARN carries it, and the ARN is built through this service's own
/// builder (`crate::state::fsx_arn`) so a policy written against the ARNs this emulator
/// reports is the policy this decision reads. A tagging call addresses the `ResourceARN` it
/// carries, which already IS such an ARN. A request naming no identifier at all — a listing,
/// an account-level read, a create made on nothing — is judged against [`ANY_RESOURCE`].
///
/// WHICH resource a CREATE addresses follows from the ARN form of what it mints, and for this
/// service that singles out the snapshot creates. A snapshot's ARN is the only one here whose
/// resource portion carries its PARENT's id beside its own
/// (`snapshot/<volume id>/<snapshot id>`, `crate::state::snapshot_arn`), so a request to mint
/// one already carries everything that ARN needs but the id nothing has minted yet: it is
/// judged against the snapshots OF the volume it names, with IAM's wildcard ([`ANY_ID`]) in
/// place of that id. Every other create of this service mints a resource whose ARN is
/// `<type>/<its own id>` alone, so the ARN of what it is about to mint would be `<type>/*` —
/// nothing narrower than [`ANY_RESOURCE`] already is, and strictly weaker than the resource
/// those requests DO name: the file system a backup, an association or an SVM is created on,
/// which is what the parent-id table below answers with.
///
/// The body is read as the document the `awsJson1_1` wire carries it as, which is how the
/// members a request named are reached before any handler runs. A body this cannot read names
/// no resource, so such a request is judged against [`ANY_RESOURCE`] — and it is also a
/// request the envelope layer in front of the handler refuses for being unreadable
/// (`super::validation`), so nothing is performed for it either way.
fn addressed_resource(operation: &str, region: &str, req: &RtRequest) -> String {
    let submitted: Option<::serde_json::Value> = req
        .body()
        .bytes()
        .and_then(|body| ::serde_json::from_slice(body).ok());
    let member = |name: &str| {
        submitted
            .as_ref()
            .and_then(|body| body.get(name))
            .and_then(::serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    // The snapshot a snapshot create is about to mint, within the volume it is of (see this
    // function's own documentation for why the creates of this service divide here).
    if operation == CREATE_SNAPSHOT {
        if let Some(volume_id) = member(VOLUME_ID_MEMBER) {
            return crate::state::snapshot_arn(region, &volume_id, ANY_ID);
        }
    }
    // A snapshot an operation names by its own id alone: the volume it belongs to is not in
    // the request, so that segment of its ARN is IAM's wildcard.
    if let Some(snapshot_id) = member(SNAPSHOT_ID_MEMBER) {
        return crate::state::snapshot_arn(region, ANY_ID, &snapshot_id);
    }
    if let Some(resource_arn) = member(RESOURCE_ARN_MEMBER) {
        return resource_arn;
    }
    for (name, resource_type) in ADDRESSED_BY {
        if let Some(id) = member(name) {
            return crate::state::fsx_arn(region, resource_type, &id);
        }
    }
    ANY_RESOURCE.to_string()
}

/// The operation whose resource is the snapshot it mints.
const CREATE_SNAPSHOT: &str = "CreateSnapshot";

/// The member a request names the volume it is about by.
const VOLUME_ID_MEMBER: &str = "VolumeId";

/// The member a request names a snapshot by.
const SNAPSHOT_ID_MEMBER: &str = "SnapshotId";

/// The member a tagging call addresses its resource by, which already is an FSx ARN.
const RESOURCE_ARN_MEMBER: &str = "ResourceARN";

/// Which identifier of a request names which resource type, most specific first.
///
/// One entry per id shape of this model that an operation is addressed by, paired with the
/// resource type whose ARN carries it (`crate::state::FSX_RESOURCE_TYPES`): a request
/// carrying a volume id is about that volume, one carrying only a file-system id is about
/// that file system, and so on.
const ADDRESSED_BY: &[(&str, &str)] = &[
    (VOLUME_ID_MEMBER, crate::state::VOLUME_RESOURCE_TYPE),
    ("BackupId", crate::state::BACKUP_RESOURCE_TYPE),
    ("AssociationId", crate::state::ASSOCIATION_RESOURCE_TYPE),
    ("ClusterPeerId", crate::state::CLUSTER_PEER_RESOURCE_TYPE),
    (
        "SnapmirrorPolicyId",
        crate::state::SNAPMIRROR_POLICY_RESOURCE_TYPE,
    ),
    (
        "SnapshotPolicyId",
        crate::state::SNAPSHOT_POLICY_RESOURCE_TYPE,
    ),
    (
        "FileSystemId",
        crate::state::FILE_SYSTEM_RESOURCE_TYPE,
    ),
];

/// The principal a request speaks for, and everything the decision is made from.
#[derive(Debug, Clone)]
struct Caller {
    /// The principal's ARN, as `sts:GetCallerIdentity` reports it — what a refusal names.
    arn: String,
    /// Every spelling of the principal: the session ARN the token service reports, and the
    /// ARN of the IAM role behind an assumed-role session.
    principals: Vec<String>,
    /// The identity-based policy documents in force on the principal.
    documents: Vec<String>,
    /// The permissions boundary in force on the principal, when it carries one whose
    /// document this emulator holds.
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
    fn unbounded(&self) -> bool {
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
        // No token store on this engine: the only identity a request can present is the
        // account's own published credential.
        None => Ok(sts_store::ambient_identity()),
    };
    let identity = match identity {
        Ok(identity) => identity,
        // The session credential has expired, so it speaks for nobody: no documents, no
        // principal spelling, and every action it asks for falls to the default deny. The key
        // id it presented is NOT quoted back — this module echoes no value of the request —
        // and in the assembled emulator the layer that authenticates a request refuses an
        // expired credential before any handler runs.
        Err(expired) => {
            let _ = expired;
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
    // A LONG-TERM access key: the token store holds SESSIONS, so its answer for a key it
    // never minted is the account's ambient identity — but IAM's store maps an access key id
    // to the user that owns it (`access_keys`, the map IAM's own `GetUser` resolves a caller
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
            caller.principals.push(held.arn.clone());
            caller.read_policies_of(&store, &held.arn.clone());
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

    /// The Region a row's request is signed for, which the ARNs below are built in.
    const REGION: &str = "us-east-1";

    /// One request body, as the `awsJson1_1` wire carries it.
    fn request(body: &str) -> RtRequest {
        RtRequest::new(::aws_smithy_types::body::SdkBody::from(body.as_bytes()))
    }

    /// The decision one stored document reaches about an action on a resource, through the
    /// shared evaluator this gate consults.
    fn decision(document: &str, action: &str, resource: &str) -> Decision {
        iam::identity_decision(
            &[document.to_string()],
            &iam::Request::new(action, resource, &[]),
        )
    }

    /// RULE: the action this gate asks about is `fsx:<OperationName>`, so a policy scoped to
    /// this service's actions covers every operation of it and nothing outside it.
    #[test]
    fn the_action_asked_about_carries_this_services_prefix() {
        let document = r#"{"Statement":[{"Effect":"Allow","Action":"fsx:*","Resource":"*"}]}"#;
        for operation in [
            "CreateSnapshot",
            "CreateBackup",
            "CreateFileSystem",
            "DeleteSnapshot",
            "DescribeSnapshots",
            "TagResource",
        ] {
            let action = iam::iam_action(ACTION_PREFIX, operation);
            let reached = decision(document, &action, ANY_RESOURCE);
            assert_eq!(
                reached,
                Decision::Allowed,
                "case {operation:?}: expected fsx:* to allow {action}, got {reached:?}"
            );
        }
        let outside = decision(document, "ec2:DescribeSubnets", ANY_RESOURCE);
        assert_eq!(
            outside,
            Decision::NotStated,
            "case \"another service\": expected fsx:* to grant nothing outside this service, \
             got {outside:?}"
        );
    }

    /// RULE: the resource a request is judged against is the ARN its OWN input addresses, by
    /// the forms this namespace publishes — over a TABLE whose rows differ along WHICH
    /// identifier the request carries, including the create whose resource does not exist
    /// yet and the request that names no resource at all.
    #[test]
    fn the_resource_is_the_arn_the_request_addresses() {
        let volume = "fsvol-00000000000000001";
        let snapshot = "fsvolsnap-00000000000000002";
        let file_system = "fs-00000000000000003";
        let backup = "backup-00000000000000004";
        let tagged = "arn:aws:fsx:us-east-1:000000000000:file-system/fs-0000000000000000a";
        // (case, the operation, its body, the ARN it addresses)
        let rows: &[(&str, &str, String, String)] = &[
            (
                "the snapshot a create mints, within the volume it is of",
                "CreateSnapshot",
                format!(r#"{{"Name":"nightly","VolumeId":"{volume}"}}"#),
                format!("arn:aws:fsx:{REGION}:{}:snapshot/{volume}/*", account()),
            ),
            (
                "a snapshot named by its own id",
                "DeleteSnapshot",
                format!(r#"{{"SnapshotId":"{snapshot}"}}"#),
                format!("arn:aws:fsx:{REGION}:{}:snapshot/*/{snapshot}", account()),
            ),
            (
                "the file system a backup is taken of",
                "CreateBackup",
                format!(r#"{{"FileSystemId":"{file_system}"}}"#),
                format!(
                    "arn:aws:fsx:{REGION}:{}:file-system/{file_system}",
                    account()
                ),
            ),
            (
                "the volume a backup is taken of",
                "CreateBackup",
                format!(r#"{{"VolumeId":"{volume}"}}"#),
                format!("arn:aws:fsx:{REGION}:{}:volume/{volume}", account()),
            ),
            (
                "a backup named by its own id",
                "DeleteBackup",
                format!(r#"{{"BackupId":"{backup}"}}"#),
                format!("arn:aws:fsx:{REGION}:{}:backup/{backup}", account()),
            ),
            (
                "the resource a tagging call carries the ARN of",
                "TagResource",
                format!(r#"{{"ResourceARN":"{tagged}","Tags":[]}}"#),
                tagged.to_string(),
            ),
            (
                "a listing, which addresses no resource of its own",
                "DescribeFileSystems",
                "{}".to_string(),
                ANY_RESOURCE.to_string(),
            ),
            (
                "a body that is not a document at all",
                "DescribeFileSystems",
                "not a document".to_string(),
                ANY_RESOURCE.to_string(),
            ),
        ];
        for (case, operation, body, expected) in rows {
            let actual = addressed_resource(operation, REGION, &request(body));
            assert_eq!(
                &actual, expected,
                "case {case:?}: expected {operation} to be judged against {expected:?}, got \
                 {actual:?}"
            );
        }
    }

    /// The account every ARN of this emulator names, which the rows above are built with.
    fn account() -> String {
        ::emulator_server::emulator_account_id().to_string()
    }

    /// RULE: the refusal carries IAM's own sentence — the principal that signed, the action
    /// it asked for, the resource it addressed and which of IAM's rules withheld the grant —
    /// so it is the shared wording and not a second spelling of it.
    #[test]
    fn the_refusal_carries_iams_own_sentence() {
        let principal = "arn:aws:sts::000000000000:assumed-role/snapshot-writer/taker";
        let action = iam::iam_action(ACTION_PREFIX, CREATE_SNAPSHOT);
        let resource =
            "arn:aws:fsx:us-east-1:000000000000:snapshot/fsvol-00000000000000001/*".to_string();
        let reason = iam::no_identity_policy_allows(&action);
        let message =
            iam::not_authorized_by_identity_policy(principal, &action, &resource, &reason);
        assert_eq!(
            message,
            format!(
                "User: {principal} is not authorized to perform: {action} on resource: \
                 {resource} {reason}"
            ),
            "case \"a create no document allows\": expected IAM's wording, got {message:?}"
        );
    }
}
