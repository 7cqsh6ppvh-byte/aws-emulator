// SPDX-License-Identifier: CC0-1.0

//! `PutTargets` served so that the refusals this service words ITSELF about a target's
//! members are answered in the order this API answers them — ahead of the framework's
//! constraint walk, which would otherwise refuse the request before any of them is reached.
//!
//! RULE: a parameter block of `Target` configures a delivery to one class of resource, and a
//! target whose `Arn` names a resource of another class is refused for the BLOCK
//! ([`crate::state::target_parameter_blocks`] owns which block applies to what, and the
//! sentence). WHERE that verdict sits in the request's judgement is the other half of the
//! rule: it is reached once every constraint the request's own members are held to AHEAD of
//! the block each belongs to has been met — a member outside a modelled bound, a map KEY
//! outside its key shape's grammar and a query string's values alike are what such a request
//! is answered for, block or no block, while the VALUE of a header parameter is judged after
//! the block that carries it ([`crate::state::target_maps`] holds that order) — and BEFORE
//! anything this service resolves for the request: the rule it names, the account its targets
//! belong to, the parameters a target's own class requires.
//!
//! What that buys, which is the reason these rules are not in the handler alone: the
//! framework's per-request sequence is deserialize -> validate -> handle, so a handler never
//! sees a request that breaks a modelled constraint at all — and a target carrying a block it
//! can have no use for, or a map whose KEY its shape does not admit, would then be answered
//! for whatever ELSE its own members say, since the walk refuses the request before the
//! handler's verdict is ever reached. The decision is therefore taken on the way IN, with the
//! walk's own verdict in hand: this wrapper runs the framework's validating walk over the
//! input it read (`aws_smithy_schema_server::constraints::validate`, the same walk the
//! sequence behind it runs) and hands the request on untouched whenever that walk has
//! something to report ahead of them.
//!
//! Nothing else is re-implemented and nothing is decided twice in different words: every
//! verdict comes from the same function the handler asks
//! (`crate::state::target_maps::key_violation`,
//! `crate::state::target_path_parameters::element_violation` and
//! `crate::state::target_parameter_blocks::request_violation`, asked in that order there
//! too), and the status, the error code and the envelope are the ones the framework's own
//! boundary refusal of this service carries — only the sentence is these rules'. A request
//! none of them refuses is handed on to the wrapped chain, which owns deserialize -> validate
//! -> handle -> serialize and every modelled error. The cost is DELIBERATE: such a request's
//! body is read twice, here and in that sequence, because the framework hands no
//! already-built input to an operation.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema_server::{constraints::validate, ProtocolError};
use ::smithy_server_runtime::{
    BoxFuture, DeserializableStruct, ErasedOperation, OperationContext, Refused,
    ServerHttpProtocol, Service,
};

use crate::ops::types::{PutTargetsInput, PUT_TARGETS_INPUT_SCHEMA};


/// One operation served behind the refusals this service words itself: the chain this
/// service serves `PutTargets` through, reached only for a request none of them refuses.
pub(super) struct StatingTheRefusalsThisServiceWordsItself<Inner> {
    inner: Inner,
}

impl<Inner> StatingTheRefusalsThisServiceWordsItself<Inner> {
    /// Wrap the chain this service serves the operation through.
    pub(super) fn new(inner: Inner) -> Self {
        Self { inner }
    }
}

impl<Inner: ErasedOperation> ErasedOperation
    for StatingTheRefusalsThisServiceWordsItself<Inner>
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The protocol is read, used and dropped inside this one statement:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`.
            let refused = {
                let protocol = svc.definition().protocol();
                submitted_input(protocol, req)
                    .and_then(stated_refusal)
                    .map(|message| {
                        svc.definition().refusal_response(
                            ProtocolError::Invalid(Vec::new()),
                            Some(Refused {
                                code: super::VALIDATION_EXCEPTION.to_string(),
                                message,
                            }),
                            req,
                        )
                    })
            };
            match refused {
                Some(response) => response,
                None => self.inner.run(svc, req, ctx).await,
            }
        })
    }

    /// The wrapped chain's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.inner.auth_schemes()
    }
}

/// Why this service refuses `input` with a sentence of its OWN about one of a target's
/// members, or `None` when it refuses none — in which case the chain behind this wrapper
/// answers, with the walk's own clause or with the stored rule's verdict.
///
/// The order is the one the recordings place these refusals in, and the one the handler asks
/// them in:
///
/// 1. every constraint the framework's validating walk reports, LESS the one class this API
///    judges after the block it belongs to ([`crate::state::target_maps`] holds which) —
///    `None` here, so the chain behind renders that clause;
/// 2. the two expressions the walk DECLARES and cannot apply: the grammar a map's KEYS
///    declare, which it treats as path segments, and the one a path parameter's own shape
///    declares, which no engine it compiles a `@pattern` with reads
///    ([`crate::state::target_maps`], [`crate::state::target_path_parameters`]), reported in
///    the request's own order;
/// 3. the parameter BLOCK a target can have no use for
///    ([`crate::state::target_parameter_blocks`]).
fn stated_refusal(input: PutTargetsInput) -> Option<String> {
    let reported_by_the_walk = validate(&input, PUT_TARGETS_INPUT_SCHEMA)
        .iter()
        .any(|violation| {
            !crate::state::target_maps::judged_after_the_parameter_block(&violation.path)
        });
    if reported_by_the_walk {
        return None;
    }
    input
        .targets
        .iter()
        .enumerate()
        .find_map(|(index, target)| {
            crate::state::target_maps::key_violation(index, target).or_else(|| {
                crate::state::target_path_parameters::element_violation(index, target)
            })
        })
        .or_else(|| crate::state::target_parameter_blocks::request_violation(&input.targets))
}

/// The input `req` carries, read through the service's own protocol, or `None` when it does
/// not READ as a `PutTargets` request at all.
///
/// Deliberately NOT validated here: this wrapper needs the walk's verdict rather than the
/// walk's refusal, so the input is built and judged ([`stated_refusal`]). A body no codec can
/// read, or one missing a required member, yields `None` and is left to the framework's own
/// refusal, which is the only answer there is for a request that names no targets to judge.
fn submitted_input(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<PutTargetsInput> {
    let mut deserializer = protocol
        .deserialize_input(req, PUT_TARGETS_INPUT_SCHEMA)
        .ok()?;
    let read = <PutTargetsInput as DeserializableStruct>::deserialize(&mut *deserializer);
    drop(deserializer);
    read.ok()
}
