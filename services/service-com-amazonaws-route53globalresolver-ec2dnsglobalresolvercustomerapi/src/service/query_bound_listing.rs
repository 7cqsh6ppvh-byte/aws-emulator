// SPDX-License-Identifier: CC0-1.0

//! Serving a `@paginated` listing of this service off its own query-string binding.
//!
//! ## The rule this module implements
//!
//! A `@httpQueryParams` member whose value is a LIST cannot be read by the vendored HTTP
//! binding, which reads a map of strings and collects every query parameter into it: the
//! request is refused 400 before any handler runs as soon as it carries one query
//! parameter — `max_results` and `next_token` included. That gap is filed as
//! `issues/things-that-do-not-work/20261022T170500Z-gap-smithy-schema-server-httpqueryparams-cannot-read-a-map-of-value-lists.md`
//! and the binding is read-only from a service crate, so every listing of this service whose
//! input carries that member binds its own input and is served through the gate here.
//!
//! The gate drives the SAME sequence the centralized walk does — bind the input, call the
//! handler, serialize the output or the modelled error through this service's protocol —
//! and nothing else: the behaviour stays the operation's own `handle`. The model declares
//! no constraint on any member of such an input (`maxResults` is a plain `Integer`,
//! `nextToken` a plain string and `filters` an unbounded map), so there is no constraint
//! walk to run between the two: what a request can still get wrong — a page smaller than
//! one item, a token this service never issued, a filter naming no member — the handler
//! refuses itself.
//!
//! It is generic over the operation it fronts, so adding a listing is one instance rather
//! than one copy: the per-operation half is the input it binds, which lives in that
//! operation's own file beside the handler it feeds.
//!
//! Delete this module, the bindings it serves and the seams in [`crate::service`] that reach
//! them once the framework reads a list-valued `@httpQueryParams` map.

use std::collections::HashMap;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, OperationError, Service,
};

use crate::ops::types::ValidationException;

/// `ValidationException`'s wire error code — the shape name, which restJson1 puts in
/// `x-amzn-errortype` and in the body's `__type`.
const VALIDATION_EXCEPTION_CODE: &str = "ValidationException";

/// `ValidationException`'s modelled status (`@httpError(400)` on
/// `com.amazonaws.route53globalresolver#ValidationException`).
const VALIDATION_EXCEPTION_STATUS: u16 = 400;

/// The `@httpQuery` member every `@paginated` listing of this service names its page size by.
const MAX_RESULTS_PARAMETER: &str = "max_results";

/// The `@httpQuery` member every `@paginated` listing of this service names its page cursor
/// by.
const NEXT_TOKEN_PARAMETER: &str = "next_token";

/// The member a refusal of a page size attributes itself to, as the model spells it.
const MAX_RESULTS_MEMBER: &str = "maxResults";

/// The three members a `@paginated` listing of this service binds from the query string, read
/// off one query.
#[derive(Debug, Default)]
pub(crate) struct ListingQuery {
    /// `@httpQuery("max_results")`, an `Integer`.
    pub(crate) max_results: Option<i32>,
    /// `@httpQuery("next_token")`, a string.
    pub(crate) next_token: Option<String>,
    /// `@httpQueryParams`: every remaining query key, with that key's values in arrival
    /// order. A query naming no filter leaves the member ABSENT rather than empty.
    pub(crate) filters: Option<HashMap<String, Vec<String>>>,
}

/// Read one listing's query string, or the modelled 400 for a member this reading cannot
/// make.
///
/// Nothing about the binding is invented: `max_results` and `next_token` are the `@httpQuery`
/// members the model declares for these operations
/// (`smithy_query(query="operation",operation="ListAccessSources")`) and — as the
/// `@httpQueryParams` trait requires — they are NOT also collected into `filters`. The query
/// string itself is decoded by the framework's own parser, so this module states no decoding
/// rule of its own.
///
/// The error is this service's modelled `ValidationException`: a `max_results` that is not an
/// integer is a member the operation cannot read, which is the caller's to fix.
pub(crate) fn listing_query(query: &str) -> Result<ListingQuery, ValidationException> {
    let mut filters: HashMap<String, Vec<String>> = HashMap::new();
    let mut next_token: Option<String> = None;
    let mut max_results: Option<i32> = None;

    for (key, value) in ::aws_smithy_schema_server::query::parse_form_urlencoded(query.as_bytes())
    {
        match key.as_str() {
            // A scalar query member takes the FIRST value of a repeated key, which is what
            // the framework's own binding does for every other operation's `@httpQuery`
            // member.
            NEXT_TOKEN_PARAMETER if next_token.is_none() => next_token = Some(value),
            // A value that is not an integer cannot become the member at all.
            MAX_RESULTS_PARAMETER if max_results.is_none() => {
                max_results = Some(value.parse::<i32>().map_err(|_| {
                    crate::state::field_validation(MAX_RESULTS_MEMBER, "must be an integer")
                })?);
            }
            // A repeat of either `@httpQuery` member: the first one already won, and it is
            // NOT a filter.
            NEXT_TOKEN_PARAMETER | MAX_RESULTS_PARAMETER => {}
            _ => filters.entry(key).or_default().push(value),
        }
    }

    Ok(ListingQuery {
        filters: (!filters.is_empty()).then_some(filters),
        next_token,
        max_results,
    })
}

/// Serves one listing operation off `bind`, the query-string binding that operation's own
/// file states.
pub(crate) struct QueryBoundListing<Op: Operation> {
    /// The operation this gate fronts: the single owner of the request's behaviour.
    operation: Op,
    /// How this operation's input is read off the query string.
    bind: fn(&str) -> Result<Op::Input, ValidationException>,
}

impl<Op: Operation> QueryBoundListing<Op> {
    /// Front `operation`, binding its input with `bind`. The operation is built from the SAME
    /// shared engine the generated entry threads into every operation, so this gate and the
    /// rest of the service read one store.
    pub(crate) fn new(
        operation: Op,
        bind: fn(&str) -> Result<Op::Input, ValidationException>,
    ) -> Self {
        Self { operation, bind }
    }

    /// The routing key the protocol resolves for the operation this gate fronts — the
    /// operation's own modelled name, so this file writes no literal route.
    pub(crate) fn routing_key() -> &'static str {
        <Op as Operation>::NAME
    }
}

impl<Op: Operation> ErasedOperation for QueryBoundListing<Op> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let protocol = svc.definition().protocol();
            let query = req.uri().split_once('?').map_or("", |(_, query)| query);
            let input = match (self.bind)(query) {
                Ok(input) => input,
                // A member the request carries that cannot become its modelled type:
                // stated in the same modelled `ValidationException` as a value outside a
                // declared constraint, since both are the caller's to fix.
                Err(refused) => {
                    return protocol
                        .serialize_error(
                            &refused,
                            &crate::ops::types::SCHEMA_VALIDATION_EXCEPTION,
                            VALIDATION_EXCEPTION_CODE,
                            VALIDATION_EXCEPTION_STATUS,
                        )
                        .unwrap_or_else(|error| {
                            svc.definition().framework_error_response(error, req)
                        })
                }
            };
            let response = match self.operation.handle(input, ctx).await {
                Ok(output) => protocol.serialize_output(
                    &output,
                    <Op as Operation>::OUTPUT_SCHEMA,
                    <Op as Operation>::NAME,
                    <Op as Operation>::SUCCESS_STATUS,
                ),
                Err(error) => protocol.serialize_error(
                    error.as_serializable(),
                    error.variant_schema(),
                    error.shape_name(),
                    error.http_status(),
                ),
            };
            response.unwrap_or_else(|error| svc.definition().framework_error_response(error, req))
        })
    }
}
