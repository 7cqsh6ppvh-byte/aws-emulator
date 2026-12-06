// SPDX-License-Identifier: CC0-1.0

//! The layer that COUNTS every call this service answers into the API usage of the account
//! it served it for ([`crate::state::api_usage`]).
//!
//! One wrapper round each operation this service serves rather than a line in each handler:
//! the count is owed by every answer, whichever layer built it — the handler, a modelled
//! error, or the authorization refusal in front of it — so it is taken where every request
//! of that operation passes.
//!
//! The count is taken AFTER the answer is built and off it, so the response a caller sees is
//! the wrapped operation's own and a count that could not be stored costs the telemetry a
//! datapoint and never the answer. Counting is one append to the metric store and nothing
//! more: a metered call delivers nothing and waits for nothing.
//!
//! WHERE this layer sits decides which requests are counted. It is INSIDE the web ACL in
//! front of a pool ([`super::BehindWebAcl`]), because a request that web ACL blocked reaches
//! this API no more than it reaches the pool, so the API served no call to count. It is
//! OUTSIDE the authorization gate ([`super::iam_authorization::IamAuthorized`]), because a
//! call that gate refused WAS served by this API — a request rate is measured on the
//! requests made, not on the ones that were allowed.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};
use ::std::sync::Arc;

/// Serves one operation of this service and counts the call it answered.
pub struct Metered<Eng> {
    /// The operation's own modelled name, which is what decides the series the call is
    /// counted in ([`crate::state::api_usage::metered_category`]).
    operation: &'static str,
    /// The shared engine, so the count reaches the one metric store this emulator holds.
    engine: Arc<Eng>,
    /// What serves the call this one counts.
    inner: Box<dyn ErasedOperation>,
}

impl<Eng> Metered<Eng> {
    /// Meter the calls `inner` serves of the operation named `operation`.
    pub fn new(operation: &'static str, engine: Arc<Eng>, inner: Box<dyn ErasedOperation>) -> Self {
        Self {
            operation,
            engine,
            inner,
        }
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for Metered<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let response = self.inner.run(svc, req, ctx).await;
            crate::state::api_usage::count_api_call(&*self.engine, self.operation);
            response
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // The wrapped operation's own answer: wrapping must not change which schemes sign an
        // operation.
        self.inner.auth_schemes()
    }
}
