// SPDX-License-Identifier: CC0-1.0

//! What a FAILED call to another emulated service says about the work this service asked
//! that service for.
//!
//! Service Catalog performs almost nothing itself: a launch is a CloudFormation stack, the
//! execution of a self-service action is a Systems Manager automation. Each of those is
//! SUBMITTED, so each can come back having not happened — and the reading of that answer is
//! the same whichever service answered it, which is why it is made in one place here rather
//! than once per seam.
//!
//! A refusal is an ANSWER from the service that owns the work: it decided the work does not
//! happen, and it names the code it refused under. A call that never reached that service,
//! or that came back with something its own errors cannot be read out of, decided nothing —
//! so it is evidence of nothing rather than work that failed.
//!
//! Every variable part of a refusal comes from that service's own answer — the sentence it
//! worded, the status it answered with, the code it answered under and the id of that
//! answer — and the fixed text is the rendering itself, which is the workspace's one copy of
//! it (`service_common::relayed_refusal`).

use super::{recorded, LaunchFailure};

/// The service a call was made to, as a failure relayed from it is stated: the three fixed
/// values that differ between one seam and the next.
#[derive(Debug, Clone, Copy)]
pub(super) struct RelayedCall {
    /// The exception class the client the call was made through raises for a refused call,
    /// which is the class the failure is recorded under.
    pub exception: &'static str,
    /// The service's name as the SDK layer that relayed the call reports it, which is
    /// neither its endpoint prefix nor the casing of its `sdkId`.
    pub service: &'static str,
    /// The status a refusal that reached this service without one to read is stated under.
    pub refusal_status: u16,
}

/// What a failed call said about the work it was asked for.
#[derive(Debug, Clone)]
pub(super) enum Relayed {
    /// The service refused: the work does not happen, and this is why.
    Refused(LaunchFailure),
    /// Nothing answered, so nothing is known: the reason is carried only for the log.
    Unanswered(String),
}

/// Read `error` as what it says about the work `call` asked for ([`Relayed`]).
pub(super) fn relayed_failure<E>(
    error: &::aws_smithy_runtime_api::client::result::SdkError<
        E,
        ::aws_smithy_runtime_api::client::orchestrator::HttpResponse,
    >,
    call: RelayedCall,
) -> Relayed
where
    E: ::aws_smithy_types::error::metadata::ProvideErrorMetadata + std::error::Error + 'static,
{
    use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;

    let refused = error.as_service_error();
    let Some(code) = refused.and_then(ProvideErrorMetadata::code) else {
        return Relayed::Unanswered(
            ::aws_smithy_types::error::display::DisplayErrorContext(error).to_string(),
        );
    };
    // A refusal that carried no sentence of its own is still that refusal, and the code it
    // named is what it says: nothing is worded here in its place.
    let reason = refused
        .and_then(ProvideErrorMetadata::message)
        .unwrap_or_default();
    let status = error
        .raw_response()
        .map_or(call.refusal_status, |response| response.status().as_u16());
    // The id belongs to the ANSWER this failure is relayed from, read off that answer's own
    // headers; an answer that carried none is still the answer to one call, so one of that
    // form is minted for it rather than derived from anything in the request.
    let request_id = error.raw_response().map_or_else(
        ::service_common::query_error_envelope::new_request_id,
        |response| ::service_common::relayed_refusal::answered_request_id(response.headers()),
    );
    let caught = ::service_common::relayed_refusal::caught_exception_message(
        "",
        "",
        reason,
        ::service_common::relayed_refusal::CaughtCall {
            service: call.service,
            status,
            code,
            request_id: &request_id,
        },
    );
    Relayed::Refused(LaunchFailure {
        code: Some(call.exception.to_string()),
        description: recorded(format!("{}  {caught}", call.exception)),
    })
}
