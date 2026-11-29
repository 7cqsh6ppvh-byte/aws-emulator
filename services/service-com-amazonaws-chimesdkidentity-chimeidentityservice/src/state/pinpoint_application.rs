// SPDX-License-Identifier: CC0-1.0

//! Does the Amazon Pinpoint application an endpoint's `ResourceArn` names exist? Put to the
//! service that holds those records.
//!
//! `RegisterAppInstanceUserEndpoint$ResourceArn` is documented as the ARN of the Pinpoint
//! application that delivers the push notification for the endpoint, and a Pinpoint
//! application is Pinpoint's resource, not this service's: nothing here creates one, and a
//! copy of one kept beside the endpoint store would be a claim about a resource this service
//! does not own. So the question is ASKED of that service, over the emulator's in-process
//! transport ([`::smithy_server_runtime::OperationContext::callback`]), through the reader
//! Pinpoint's model binds for an application — `GetApp`, `GET /v1/apps/{ApplicationId}` — and
//! the answer is what a refusal is grounded in.
//!
//! [`application_is_absent`] answers `true` for ONE case: Pinpoint ANSWERED that it holds no
//! application under that id (the modelled `NotFoundException`, HTTP 404). Everything else is
//! a non-answer and refuses nothing — an answer this service could not read, and an assembly
//! with no Pinpoint mounted to ask. That asymmetry is the one every cross-service
//! precondition in this tree takes (`service_common::network` states it): a refusal has to be
//! grounded in what the owning service said, never in this service's silence.
//!
//! Nothing here reads or writes this service's own store, and the only values that reach the
//! request are the application id the `ResourceArn` carries, the Region (held to the ARN
//! grammar's own label form before it can land in an authority) and the emulator's own
//! credential, which the shared signer puts in the `Authorization` header and nowhere else.

use ::aws_smithy_runtime_api::client::http::HttpConnector;
use ::aws_smithy_types::body::SdkBody;
use ::smithy_server_runtime::OperationContext;

/// The vendor field a Pinpoint ARN carries, which is also the signing name Pinpoint
/// authenticates a request under (`sigv4Name` `mobiletargeting`,
/// `smithy_query(query="service_info")` of the Pinpoint model).
const MOBILETARGETING: &str = "mobiletargeting";

/// The endpoint prefix Pinpoint publishes, which is the host a request to it is addressed to
/// (`awsService.endpointPrefix` `pinpoint`). It differs from the signing name, so both are
/// named here.
const PINPOINT_ENDPOINT_PREFIX: &str = "pinpoint";

/// The URI space Pinpoint binds its application reader under (`GetApp`:
/// `GET /v1/apps/{ApplicationId}`).
const APPS_SPACE: &str = "/v1/apps";

/// The status Pinpoint answers for an application id it holds no application under: `GetApp`
/// models `NotFoundException` with `httpError` 404.
const NOT_FOUND_STATUS: u16 = 404;

/// The error SHAPE that refusal names, which is what separates it from any other 404 the
/// in-process hop may answer — the router's own `UnknownService`, which is what an assembly
/// with no Pinpoint mounted answers.
const NOT_FOUND: &str = "NotFoundException";

/// Whether Pinpoint ANSWERED that it holds no application under the id `resource_arn` carries.
///
/// `true` is the one grounded refusal; `false` for every non-answer, as the module header
/// states. `region` is the Region the request was signed for, used only when the ARN names
/// none of its own.
///
/// Call it with NO state guard held — it awaits.
pub async fn application_is_absent(
    ctx: &OperationContext<'_>,
    region: &str,
    resource_arn: &str,
) -> bool {
    let Some(application_id) = super::pinpoint_application_id(resource_arn) else {
        // The value names no Pinpoint application at all, so no reader of that service
        // addresses it and there is nothing to ask.
        return false;
    };
    // The record lives in the Region its own ARN names; a value whose Region field is not a
    // Region label names no endpoint, so the request's Region answers for it, and this
    // service's default answers for an unsigned request.
    let addressed = ::service_common::arn::region_of(resource_arn, MOBILETARGETING)
        .or_else(|| ::service_common::arn::region_label(region))
        .unwrap_or(super::DEFAULT_REGION);
    answers_no_such_application(ctx, addressed, application_id).await
}

/// Whether the application reader was answered by Pinpoint's own `NotFoundException`: the
/// modelled refusal of an id it holds no application under.
///
/// `false` for every other outcome, which is what keeps a NON-answer from reading as an
/// absent application: the question could not be signed or sent, the answer could not be
/// read, Pinpoint answered something else — and, in an assembly with no Pinpoint mounted at
/// all, the router's own `404 UnknownService`, which is a statement about the services
/// mounted here rather than about the application.
async fn answers_no_such_application(
    ctx: &OperationContext<'_>,
    region: &str,
    application_id: &str,
) -> bool {
    let host = format!("{PINPOINT_ENDPOINT_PREFIX}.{region}.amazonaws.com");
    let Ok(mut request) = ::http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}{APPS_SPACE}/{application_id}"))
        .header("host", &host)
        .header("accept", "application/json")
        .body(Vec::new())
    else {
        return false;
    };
    // The emulator verifies every request signature, so this call carries one too: the
    // credential the framework hands this service, signed through the tree's one in-process
    // signer, under the signing name Pinpoint authenticates.
    if ::service_common::in_process_sigv4::sign_in_process_request(
        &mut request,
        MOBILETARGETING,
        region,
        ctx,
    )
    .await
    .is_err()
    {
        return false;
    }
    let (parts, body) = request.into_parts();
    let request = ::http::Request::from_parts(parts, SdkBody::from(::bytes::Bytes::from(body)));
    let Ok(request) = ::aws_smithy_runtime_api::http::Request::try_from(request) else {
        return false;
    };
    let connector = ctx.callback().http_connector();
    let Ok(answer) = HttpConnector::call(&connector, request).await else {
        return false;
    };
    answer.status().as_u16() == NOT_FOUND_STATUS
        && named_error_shape(&answer).as_deref() == Some(NOT_FOUND)
}

/// The error SHAPE a rendered failure names, read from the two places a JSON failure carries
/// it — the header a REST client resolves the shape from, and the body's own discriminator —
/// through the tree's one reading of them (`service_common::error_type_locator`).
///
/// The header may carry the shape followed by `:<url>`, and either place may carry it
/// namespaced; neither the suffix nor the namespace is part of the shape's name, and no SDK
/// reads them as one.
fn named_error_shape(answer: &::aws_smithy_runtime_api::http::Response) -> Option<String> {
    let raw = match answer
        .headers()
        .get(::service_common::error_type_locator::ERROR_TYPE_HEADER)
    {
        Some(header) => header.to_string(),
        None => ::serde_json::from_slice::<::serde_json::Value>(answer.body().bytes()?)
            .ok()?
            .get(::service_common::error_type_locator::SHAPE_DISCRIMINATOR)?
            .as_str()?
            .to_string(),
    };
    let without_suffix = raw.split(':').next().unwrap_or(&raw);
    Some(::service_common::error_type_locator::shape_named(without_suffix).to_string())
}
