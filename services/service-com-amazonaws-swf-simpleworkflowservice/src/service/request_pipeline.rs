// SPDX-License-Identifier: CC0-1.0

//! What this service does with a request BEFORE a handler runs: the IAM authorization
//! decision, and then the modelled operation the routing key names.
//!
//! The order is the one AWS keeps. A request is authorized at the IAM layer first
//! ([`super::authorization`]) — a caller whose identity-based policies do not allow the
//! action on the domain the request addresses is refused `AccessDeniedException` whatever
//! else is right or wrong about the request, and nothing it asked for is read or written —
//! and only then does the service judge the request itself. A request the gate permits is
//! served by the generated operation exactly as it always was.
//!
//! It is ONE [`ErasedOperation`] rather than a decision taken in
//! [`smithy_server_runtime::Service::override_operation`], because that seam is handed no
//! request context: the authorization decision needs the credential store the context
//! carries ([`smithy_server_runtime::OperationContext::credential_store`]), which is
//! reachable only once the claimed operation RUNS. So the seam claims this layer for every
//! request the routing table serves, and this layer takes the decision and then hands the
//! request on — so the layer below keeps answering exactly what it answered before, for
//! every caller it is allowed to serve.

use std::sync::Arc;

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use ::aws_smithy_schema::{Schema, ShapeId, ShapeType};
use ::aws_smithy_schema_server::ProtocolError;
use ::smithy_server_runtime::{
    BoxFuture, ErasedOperation, ErasedServiceDefinition, OperationContext, Refused, Service,
};

use super::authorization::{Denial, ACCESS_DENIED_CODE, ACCESS_DENIED_STATUS};

/// The `message` member of the synthetic `AccessDeniedException` error shape.
///
/// Lowercase, the name every fault of this `awsJson1_0` service carries its sentence under
/// (`UnknownResourceFault$message` and the rest), so a client reads an authorization refusal
/// of this service under the same member name as every other refusal of it.
static ACCESS_DENIED_MESSAGE: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#AccessDeniedException$message",
        "smithy.framework",
        "message",
    ),
    ShapeType::String,
    "message",
    0,
)
.with_xml_name("Message");

/// Schema for the synthetic `AccessDeniedException` error shape.
///
/// Deliberately in the `smithy.framework` namespace: `AccessDeniedException` is one of the
/// AWS COMMON errors, which this service's model declares no shape of its own for, so it
/// must not collide with a modelled shape. The wire `__type` comes from the error code this
/// layer passes the protocol, not from this schema.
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
/// which resource, and which of IAM's rules refused it.
#[derive(Debug, Clone)]
struct AccessDeniedException {
    message: String,
}

impl SerializableStruct for AccessDeniedException {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&ACCESS_DENIED_MESSAGE, self.message.as_str())?;
        Ok(())
    }
}

/// The pre-dispatch sequence of this service.
///
/// Holds the shared engine, because the authorization decision is made from the IAM and STS
/// stores of that engine — never a store of its own.
pub struct RequestPipeline<Eng> {
    engine: Arc<Eng>,
}

impl<Eng: Send + Sync + 'static> RequestPipeline<Eng> {
    /// Build the sequence from the shared engine — the same one every operation of this
    /// service is constructed from.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: Send + Sync + 'static> std::fmt::Debug for RequestPipeline<Eng> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestPipeline").finish_non_exhaustive()
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for RequestPipeline<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The service's model-derived half is read inside this block and not held past
            // it: `&dyn ErasedServiceDefinition` is not `Sync`, and the future returned here
            // is `Send`. Only the operation this layer hands the request to — which is
            // `Send + Sync` — crosses the await below.
            let served = {
                let definition = svc.definition();
                match definition.protocol().routing_key(req).ok() {
                    // A request naming no operation of this service is answered the way one
                    // that names none is, rather than judged against an action nothing
                    // serves.
                    None => Ok(definition.routing_error_response(req)),
                    Some(key) => {
                        let body = req.body().bytes().unwrap_or_default();
                        match super::authorization::decide(&*self.engine, ctx, key, body) {
                            Some(denied) => Ok(access_denied_response(definition, req, &denied)),
                            None => match definition.routing_table().get(key) {
                                Some(operation) => Err(operation),
                                None => Ok(definition.routing_error_response(req)),
                            },
                        }
                    }
                }
            };
            match served {
                Ok(response) => response,
                Err(operation) => operation.run(svc, req, ctx).await,
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation the routing key names", so this layer
        // cannot weaken the schemes the model declares for it.
        None
    }
}

/// The authorization refusal as a response in this service's own protocol envelope,
/// serialized through the same protocol call the framework's error tail makes, so a refusal
/// worded here and a fault a handler returns are indistinguishable on the wire.
///
/// FAIL CLOSED: where the modelled envelope cannot be rendered at all, the same code and
/// message are answered through the service's framework-refusal envelope instead, so a
/// denied request can never fall through to a handler.
fn access_denied_response(
    definition: &dyn ErasedServiceDefinition,
    req: &RtRequest,
    denied: &Denial,
) -> RtResponse {
    let refused = AccessDeniedException {
        message: denied.message.clone(),
    };
    definition
        .protocol()
        .serialize_error(
            &refused,
            &ACCESS_DENIED_SCHEMA,
            ACCESS_DENIED_CODE,
            ACCESS_DENIED_STATUS,
        )
        .ok()
        .unwrap_or_else(|| {
            definition.refusal_response(
                ProtocolError::Invalid(Vec::new()),
                Some(Refused {
                    code: ACCESS_DENIED_CODE.to_string(),
                    message: denied.message.clone(),
                }),
                req,
            )
        })
}
