// SPDX-License-Identifier: CC0-1.0

//! The stage of this endpoint's front door that decides WHO is calling a content path,
//! and what it answers a caller it cannot place.
//!
//! A REST front door authorizes the route a request resolved to before any member-level
//! constraint is evaluated, and the resource it authorizes is the one the path LABELS
//! name. On the routes that address ONE content —
//! `/knowledgeBases/{knowledgeBaseId}/contents/{contentId}` and the summary one segment
//! deeper — each label is read as a resource's own identifier, so a segment that is no
//! identifier at all — of the content, or of the knowledge base holding it — names no
//! resource to authorize: the recorded wire answer for such a request is HTTP 401 with the
//! bare `{"message":"Unauthorized"}` body — not the 400 the modelled `UuidOrArn` pattern
//! would state, which the request never reaches.
//!
//! WHICH routes are served behind this stage is per route, in [`super::body_door`]'s table:
//! the ones above, which the recordings cover. A route that addresses the content
//! COLLECTION of a knowledge base (`/contents`, `/search`) is not one of them, and keeps
//! the service's modelled constraint refusal for a label outside its form until a recording
//! says otherwise — this stage is the answer for the routes whose recorded answer it is,
//! not a rule read onto the rest of the surface.
//!
//! The status, the body and the one fixed sentence are the shared ones
//! ([`::service_common::front_door::unauthorized_response`]), which is the fleet's one
//! home for that refusal; what is per operation is only WHICH segments decide it, which is
//! read off the operation's own input schema — every member the model binds to the path —
//! rather than from a list of member names.
//!
//! Wrapping is what makes this a front-DOOR rule rather than a per-handler one: the
//! wrapper goes around the layer that validates the body ([`super::body_door`]), so the
//! decision is made before the request is deserialized, before its input is validated and
//! before any handler runs — exactly where the recorded answer places it.
//!
//! The legacy Amazon Connect Wisdom view of this SAME endpoint
//! (`services/service-com-amazonaws-wisdom-wisdomservice/src/service/content_route.rs`)
//! takes the decision from its own copy of this stage, so a client cannot get a different
//! answer depending on which key it addressed.

use ::service_common::front_door::{unauthorized_response, violations_by_binding};
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, Operation, OperationContext, Service};
use ::std::marker::PhantomData;
use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::constraints::path;

/// Whether `violation_path` names a member `input_schema` binds to the request's PATH.
///
/// Read off the member's own `@httpLabel` trait, so the model decides which segments the
/// route is authorized by. A nested path is placed by its FIRST segment, as every other
/// reader of a violation path does; a label is a scalar, so for one the whole path is that
/// segment.
fn binds_to_path_label(input_schema: &Schema, violation_path: &str) -> bool {
    let member_name = violation_path.split('.').next().unwrap_or_default();
    input_schema.members().iter().any(|member| {
        member
            .member_name()
            .is_some_and(|name| path::member(name) == member_name)
            && member.http_label().is_some()
    })
}

/// One content operation, served behind the authorization stage ahead of everything it is
/// already served behind.
///
/// `Inner` is whatever layer this endpoint already serves the operation through — its front
/// door, or the wrapper that quotes a refused collection — so this stage is simply EARLIER
/// and nothing else about the request changes: a request whose path labels name no
/// authorizable resource is answered [`unauthorized_response`] and neither that layer nor
/// the operation runs. `O` is the operation itself, which is what the decision is read off:
/// the model's own declaration of its labels.
pub struct ContentRouteAuthorized<O, Inner> {
    inner: Inner,
    operation: PhantomData<fn() -> O>,
}

impl<O, Inner> ContentRouteAuthorized<O, Inner> {
    /// Serve `inner` behind this stage.
    pub fn new(inner: Inner) -> Self {
        Self {
            inner,
            operation: PhantomData,
        }
    }
}

impl<O: Operation, Inner> ContentRouteAuthorized<O, Inner> {
    /// Whether `req` addresses a resource this route cannot authorize: a segment of its
    /// path is no identifier of the resource it names.
    ///
    /// The question is asked of the MODEL — the violations are the shared collecting
    /// walk's over this operation's own input schema, and which of them is a path segment
    /// is read off that schema too ([`binds_to_path_label`]) — so what counts as an
    /// identifier is the `UuidOrArn` form the model declares for the label and not a form
    /// this file spells out. Only a value the request carries OUTSIDE its body can be a
    /// path label, which is the half this reads.
    ///
    /// The protocol is read, used and dropped inside this one function, so nothing
    /// borrowed from the service definition is held across the caller's await.
    fn unauthorized(&self, svc: &dyn Service, req: &RtRequest) -> bool {
        let protocol = svc
            .override_protocol()
            .unwrap_or_else(|| svc.definition().wire_protocol(req).protocol());
        let (_body, uri) = violations_by_binding::<O>(protocol, req);
        uri.iter()
            .any(|(violation, _)| binds_to_path_label(O::INPUT_SCHEMA, &violation.path))
    }
}

impl<O, Inner> ErasedOperation for ContentRouteAuthorized<O, Inner>
where
    O: Operation,
    Inner: ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            if self.unauthorized(svc, req) {
                return unauthorized_response();
            }
            self.inner.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not
    /// change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.inner.auth_schemes()
    }
}
