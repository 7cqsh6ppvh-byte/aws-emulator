// SPDX-License-Identifier: CC0-1.0

//! The request whose method and path name an operation of this model, but which omits a
//! member that operation REQUIRES in the query string.
//!
//! # The rule
//!
//! A `@required` member bound to the query string is a member of the REQUEST, not part of
//! the address: the method and URI pattern name the operation on their own, so a request
//! that omits such a member still reaches that operation and is refused by input validation
//! — HTTP 400, with the counted validation report naming the absent member — exactly as a
//! request omitting a required member of the body is.
//!
//! # Why it has to be answered here
//!
//! The vendored router scores a candidate route by its `@required` header and query
//! bindings, which is how the REST protocols tell apart operations that share one method and
//! URI template and differ only in the shape of the request. A route whose required query
//! binding is absent from the request is therefore rejected as a candidate, and when it was
//! the only candidate the request resolves to NO operation at all: the framework answers its
//! "named no modelled operation" refusal (HTTP 501 `NotImplemented` on this protocol), which
//! says the emulator serves no such operation rather than that the request was missing a
//! member. [`smithy_server_runtime::Service::override_operation`] is the one hook that sees
//! such a request, which is why the route is named here.
//!
//! NOTHING about a route is written down here, and no refusal is worded here. Which requests
//! an operation addresses is read off that operation's own generated input schema — which
//! carries its `@http` method and URI pattern — by the shared reader every service with such
//! a route uses ([`::service_common::addresses_modeled_http_route`]), and the operation run
//! is the one this model's own routing table holds under that operation's own
//! `Operation::NAME`, so the framework still owns deserialize -> validate -> handle ->
//! serialize and every status, code and message it answers with: the absent member is
//! reported by the same input-validation layer that reports an absent body member, through
//! this service's own refusal wording
//! ([`crate::service::EmulatedService::override_refusal`]).

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema::Schema;
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, Operation, OperationContext, Service};

/// The WIRED operations of this model whose route binds a `@required` member to the QUERY
/// STRING, as `(the operation's name, its generated input schema)`.
///
/// These are the only routes the required-binding score can withhold, so they are the only
/// ones this layer has to name: every other operation of this model requires only members
/// bound to the path or carried in the body, and the route of such a request matches without
/// this layer. None of the four binds a query LITERAL in its pattern either, so no row here
/// depends on how the shared reader treats one.
///
/// Source: the model. `smithy_query(query="operation",
/// operation="GetVoiceToneAnalysisTask,ListVoiceProfiles,ListSupportedPhoneNumberCountries,
/// ListTagsForResource")` reports `IsCaller` (`httpQuery: isCaller`), `VoiceProfileDomainId`
/// (`voice-profile-domain-id`), `ProductType` (`product-type`) and `ResourceARN` (`arn`) each
/// as `required: true`.
///
/// A row holds no method, no URI pattern and no parameter name: those come off the schema and
/// out of the routing table, so an entry cannot fall out of step with the model. An operation
/// the model adds to this class is one row.
fn routes_with_required_query_bindings() -> [(&'static str, &'static Schema); 4] {
    [
        (
            <crate::ops::get_voice_tone_analysis_task::GetVoiceToneAnalysisTask<()> as Operation>::NAME,
            crate::ops::types::GET_VOICE_TONE_ANALYSIS_TASK_INPUT_SCHEMA,
        ),
        (
            <crate::ops::list_voice_profiles::ListVoiceProfiles<()> as Operation>::NAME,
            crate::ops::types::LIST_VOICE_PROFILES_INPUT_SCHEMA,
        ),
        (
            <crate::ops::list_supported_phone_number_countries::ListSupportedPhoneNumberCountries<()> as Operation>::NAME,
            crate::ops::types::LIST_SUPPORTED_PHONE_NUMBER_COUNTRIES_INPUT_SCHEMA,
        ),
        (
            <crate::ops::list_tags_for_resource::ListTagsForResource<()> as Operation>::NAME,
            crate::ops::types::LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
        ),
    ]
}

/// The routing-table name of the operation `req` addressed, when that operation is one of the
/// above, or `None` when the request's method and path address none of their routes.
///
/// Asked only for a request the generated routing table did not resolve, so a `Some` here
/// means exactly one thing: the route's required binding is absent from the request.
pub(super) fn route_requiring_a_query_binding(req: &RtRequest) -> Option<&'static str> {
    routes_with_required_query_bindings()
        .into_iter()
        .find(|(_, schema)| ::service_common::addresses_modeled_http_route(req, schema))
        .map(|(operation, _)| operation)
}

/// Serves a request that names one of the operations above but omits the member it requires
/// in the query string.
///
/// Holds nothing: the operation it delegates to is the one this model's routing table names
/// for the request, so the framework owns the whole walk and reports the absent member
/// itself. The answer passes through the one request-id report every other response of this
/// service passes through, so a refusal raised on this path names the request it answers
/// like every other.
#[derive(Debug, Default)]
pub(super) struct RouteRequiringAQueryBinding;

impl ErasedOperation for RouteRequiringAQueryBinding {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // Scoped so the borrowed definition — which is not `Sync`, while this future is
            // — is dropped before the delegation below awaits.
            let routed = {
                route_requiring_a_query_binding(req)
                    .and_then(|operation| svc.definition().routing_table().get(operation))
            };
            match routed {
                Some(op) => super::report_request_id(op.run(svc, req, ctx).await),
                // Nothing this service models answers the request after all; report it
                // exactly as the framework would have.
                None => svc.definition().routing_error_response(req),
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation", which is the operation this wrapper
        // delegates to, so naming the route cannot weaken the schemes that sign the request.
        None
    }
}
