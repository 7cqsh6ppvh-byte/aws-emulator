// SPDX-License-Identifier: CC0-1.0

//! Taking the refusal the boundary would take, for one operation, and answering it as a
//! shape the service models.
//!
//! The generic half of [`crate::service::modelled_refusal`]: it knows how a pre-handler
//! refusal is FOUND and ANSWERED, and nothing about which error any operation states. The
//! operation type supplies the input shape to read the request into and the input `Schema`
//! to walk it against; the error constructor handed to [`BoundaryRefusal::new`] supplies
//! the shape the refusal is stated as.
//!
//! It holds no engine and no operation instance: a request it does not refuse is handed to
//! the one operation the generated routing table built from the shared engine, so there is
//! no second instance of any operation and no second store. Such a request is READ TWICE,
//! once here and once in the operation's own sequence, because the framework hands no
//! already-built input to an operation; that cost is bounded by the body limits the
//! framework already enforces.

use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, OperationError, ServerHttpProtocol,
    Service,
};

/// One modelled operation, served so that a request refused before its handler ran is
/// answered as a shape the service's model declares.
///
/// `invalid_args` builds that error from the refusal's wording. It is a function rather than
/// a trait so every operation shares this one wrapper while each names its own error
/// channel, and so the status, the wire error code and the serialisation are read off the
/// modelled error itself rather than restated here.
pub(crate) struct BoundaryRefusal<Op: Operation> {
    invalid_args: fn(String) -> Op::Error,
}

impl<Op: Operation> BoundaryRefusal<Op> {
    /// Serve `Op`, stating a refusal of the model's own rules as the error `invalid_args`
    /// builds from that refusal's wording.
    pub(crate) const fn new(invalid_args: fn(String) -> Op::Error) -> Self {
        Self { invalid_args }
    }

    /// This operation's modelled answer for a request the model's own rules refuse, with
    /// the status and wire error code it was answered under, or `None` when they refuse
    /// nothing about it.
    ///
    /// The violations come from the framework's OWN machinery — the protocol's deserializer
    /// and the constraint walk over the built input, reached through the shared collector
    /// ([`::service_common::validation::refusing_violations`], which also restores each
    /// clause's echo to the bytes the caller sent) — so this wrapper cannot find a different
    /// set from the sequence that follows it, and only the SHAPE of the answer is this
    /// service's. The wording is [`crate::state::invalid_args_message`], the one envelope
    /// both refusal paths of this service state.
    fn refusal(
        &self,
        protocol: &dyn ServerHttpProtocol,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<(aws_smithy_runtime_api::http::Response, u16, &'static str)> {
        let violations = ::service_common::validation::refusing_violations::<Op>(protocol, req);
        let message = crate::state::invalid_args_message(&violations)?;
        let error = (self.invalid_args)(message);
        let (status, code) = (error.http_status(), error.shape_name());
        protocol
            .serialize_error(error.as_serializable(), error.variant_schema(), code, status)
            .map(|response| (response, status, code))
            .map_err(|error| {
                // A refusal that will not serialize leaves the request to the framework,
                // which refuses it in its own envelope — the very divergence this wrapper
                // removes, so it is logged rather than passed over silently.
                ::tracing::warn!(
                    operation = Op::NAME,
                    %error,
                    "this service's modelled refusal would not serialize; it falls back to \
                     the framework's own envelope"
                );
            })
            .ok()
    }
}

impl<Op: Operation> ErasedOperation for BoundaryRefusal<Op> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r aws_smithy_runtime_api::http::Request,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, aws_smithy_runtime_api::http::Response> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            // The protocol is read, used and dropped inside this one block:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`. This service declares exactly one
            // protocol (awsJson1_1), so the definition's codec is the one every request of
            // it is served in.
            let refused = {
                let protocol: &dyn ServerHttpProtocol = svc.definition().protocol();
                self.refusal(protocol, req)
            };
            if let Some((response, status, code)) = refused {
                // The row the framework sequence would have recorded for this request, so a
                // refused one is not a hole in the telemetry series.
                record_refusal::<Op>(ctx, started.elapsed(), status, code);
                return response;
            }
            // Nothing the model's rules refuse: the request is served by the generated
            // operation, which runs the whole framework sequence over the same bytes.
            // Reached through the routing table rather than through `override_operation`,
            // which would route straight back here.
            match svc.definition().routing_table().get(Op::NAME) {
                Some(operation) => operation.run(svc, req, ctx).await,
                // Unreachable in practice: this wrapper is only reachable under a key the
                // generated table registered. Answer the framework's own no-such-operation
                // response rather than inventing one.
                None => svc.definition().routing_error_response(req),
            }
        })
    }

    /// `None` — the framework reads the schemes off the MODELLED operation the request's
    /// routing key names (the generated table's instance), which is what the model bakes
    /// them on, so wrapping an operation cannot change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        None
    }
}

/// Record the refusal answered above as the operation row the framework sequence would have
/// recorded, so a request refused by the wrapper is not a hole in the telemetry series: the
/// same classification (from the refusal's status and error shape), the same folded handle
/// (this service's signing name and the operation's own name), and the same
/// already-sanitized request metadata. Everything is gated on a client collecting, exactly
/// as the framework gates it.
fn record_refusal<Op: Operation>(
    ctx: &OperationContext<'_>,
    latency: std::time::Duration,
    status: u16,
    code: &str,
) {
    if !::emulator_telemetry::recording_active() {
        return;
    }
    let handle = ::emulator_telemetry::OperationHandle::folded(
        ctx.identity().signing_name_static(),
        Op::NAME,
    );
    ::emulator_telemetry::record_generated_operation_with_handle(
        &handle,
        latency,
        Some(::emulator_telemetry::OperationFailure::classify(
            status, code,
        )),
        smithy_server_runtime::RequestTelemetry::from_headers(&ctx.parts().headers).into_metadata(),
    );
}
