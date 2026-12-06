// SPDX-License-Identifier: CC0-1.0

//! The refusal a request earns for the CREDENTIAL it presents, before anything asks what
//! that credential may do.
//!
//! Two conditions are refused here, and each is about what the credential IS rather than
//! about what any document says about the identity behind it:
//!
//! * an access key the account holds whose stored `Status` is not `Active`:
//!   `UpdateAccessKey$Status` documents that "Active means that the key can be used for
//!   programmatic calls to Amazon Web Services, while Inactive means that the key cannot be
//!   used", so moving a key off `Active` cuts the credential off while leaving the key listed
//!   — the reversible way to withdraw a leaked one, and the account's own records are what
//!   answer it
//!   (`IamState::access_key_is_usable`, the accessor every service in this workspace asks);
//! * a temporary credential whose PRINCIPAL is gone, below.
//!
//! A session credential speaks for the principal it was minted for, and a temporary
//! credential's principal can cease to exist while the credential is still inside its
//! validity window: a role session's principal is the role it was assumed from, and a role is
//! identified by its id rather than by its name ("the stable and unique string identifying
//! the role", `Role$RoleId`), so deleting the role withdraws every session of it and creating
//! a role again under the same name — a new id behind the same ARN — does not revive one.
//!
//! The access key id of such a session resolves to NO principal, so this service refuses the
//! request at credential resolution rather than at authorization:
//! [`crate::state::INVALID_ACCESS_KEY_ID_CODE`] at HTTP 403 with that code's fixed sentence,
//! and no policy is read. The two codes mean opposite things to a client — this one is
//! terminal and tells an SDK's credential provider to stop using the credential, while
//! `AccessDenied` says the credential is still believed valid and only the grant is missing —
//! so answering the authorization verdict here would keep a dead session in rotation and send
//! an operator looking for a permissions bug.
//!
//! WHETHER the principal is gone is STS's own answer for the credential
//! (`sts_store::Caller::principal_is_withdrawn`), so every service that resolves a credential
//! there refuses the same dead sessions; what this service ANSWERS such a request with is its
//! own published refusal, which is what lives here.
//!
//! Every operation of this service is refused the same way, so the rule lives in ONE place:
//! this operation, which [`super::EmulatedService::override_operation`] routes such a request
//! to instead of the operation its address names — the same way the bucket-name refusal
//! stands in front of every operation that addresses a bucket
//! ([`super::invalid_bucket_name`]).

use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema_server::protocol::ServerProtocol;
use smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

use super::wire::UnwrappedXmlRestXml;

/// The routing key this operation is held in the service's own table under — a key the
/// model's protocol never resolves, so no modelled request can reach it by name.
pub const REFUSE_WITHDRAWN_CREDENTIAL: &str = "@refuse-withdrawn-credential";

/// Whether `access_key_id` names a credential this account will NOT accept: a long-term key
/// the account holds and has DEACTIVATED, or a session of this engine whose PRINCIPAL is gone
/// (see the module docs).
///
/// Neither question is this service's to answer: whether the account accepts a long-term key
/// is the identity service's own record of it (`access_key_is_usable`, read through the
/// token service's view of that store, [`sts_store::iam_state`]), and whether a session's
/// principal still stands is the token service's
/// ([`sts_store::credential_principal_is_withdrawn`]) — so every service that resolves a
/// credential refuses the same keys and the same dead sessions. What is this service's own is
/// the refusal below that answers one.
///
/// A key id the account holds NO record of is accepted here: such a credential is not an IAM
/// user's at all — the key pair this emulator publishes at start, or a session another service
/// minted — so the account's `AccessKey$Status` says nothing about it. Read-only in both
/// stores, and the two guards are taken one after the other and never at once.
#[must_use]
pub fn presents_a_withdrawn_credential<Eng: Send + Sync + 'static>(
    engine: &Eng,
    access_key_id: &str,
) -> bool {
    let account_accepts = sts_store::iam_state(engine)
        .is_none_or(|iam| iam.lock().access_key_is_usable(access_key_id));
    !account_accepts || sts_store::credential_principal_is_withdrawn(engine, access_key_id)
}

/// The operation that answers the refusal, holding the codec it renders the envelope with.
pub struct RefuseWithdrawnCredential {
    /// This service's own protocol, built ONCE (the service's constructor builds this
    /// operation): the envelope a refusal of this service goes out in — the bare `<Error>`
    /// root, and the `x-amz-request-id` / `x-amz-id-2` pair S3 names every answer by.
    protocol: UnwrappedXmlRestXml,
}

impl RefuseWithdrawnCredential {
    /// Build the refusal operation. INFALLIBLE, and it holds no state: what it answers is
    /// fixed text.
    #[must_use]
    pub fn new() -> Self {
        Self {
            protocol: UnwrappedXmlRestXml::new(),
        }
    }

    /// The envelope: the code S3 answers an access key id that resolves to nothing with, at
    /// that code's status, carrying its published sentence.
    fn refusal(&self) -> Option<RtResponse> {
        let refusal = crate::scaffolded::Unmodeled {
            code: crate::state::INVALID_ACCESS_KEY_ID_CODE,
            status: crate::state::INVALID_ACCESS_KEY_ID_STATUS,
            message: crate::state::INVALID_ACCESS_KEY_ID_MESSAGE.to_string(),
        };
        self.protocol
            .serialize_error(
                &refusal,
                &crate::scaffolded::UNMODELED_SCHEMA,
                refusal.code,
                refusal.status,
            )
            .ok()
    }
}

impl Default for RefuseWithdrawnCredential {
    fn default() -> Self {
        Self::new()
    }
}

impl ErasedOperation for RefuseWithdrawnCredential {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let _ = ctx;
            // Nothing of the request is read: the sentence this code carries is fixed text in
            // full, and the key id it refused is deliberately not echoed back.
            match self.refusal() {
                Some(response) => response,
                // The serializer cannot fail on a fixed code and a fixed sentence; if it ever
                // did, the request keeps the framework's own answer rather than panicking in
                // the request path.
                None => svc.definition().routing_error_response(req),
            }
        })
    }
}
