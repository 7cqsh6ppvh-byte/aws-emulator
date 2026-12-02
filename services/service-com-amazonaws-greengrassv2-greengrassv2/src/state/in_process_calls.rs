// SPDX-License-Identifier: CC0-1.0

//! The ONE request this service makes to ANOTHER emulated service.
//!
//! Two of this service's questions are not its own to answer: whether the IoT control plane
//! holds the thing or thing group a deployment targets ([`super::iot_target`]), and what the
//! service that owns Lambda functions reports about the version an import names
//! ([`super::lambda_components`]). Both are put the same way — a signed GET over the
//! emulator's in-process transport (`OperationContext::callback`) — and only the reading of
//! the ANSWER differs, so the request is written once here and each caller keeps its own
//! interpretation.
//!
//! Nothing here reads or writes this service's own store, and the only values that reach the
//! request are the ones the caller passes (each held to its own grammar before it can land in
//! a URI) and the emulator's own credential, which the shared signer
//! ([`::service_common::in_process_sigv4`]) puts in the `Authorization` header and nowhere
//! else. The call goes back into this same emulator and reaches no network.

use ::aws_smithy_runtime_api::client::http::HttpConnector;
use ::aws_smithy_types::body::SdkBody;
use ::smithy_server_runtime::OperationContext;

/// The media type a `restJson1` request and its answer carry.
const APPLICATION_JSON: &str = "application/json";

/// `GET path` on the service `signing_name` serves in `region`, put in-process and answered
/// as that service answered it.
///
/// `None` means the question could not be PUT or its answer could not be read — the request
/// could not be built or signed, or the transport did not answer — which is a fact about this
/// process rather than about the resource, and is why a caller cannot read it as the
/// addressed service having said anything. An answer the transport's own front door refused
/// (no such service mounted) IS returned: it is a readable answer, and
/// [`::service_common::in_process_refusal`] is what tells it from the addressed service's.
pub async fn signed_get(
    ctx: &OperationContext<'_>,
    signing_name: &str,
    region: &str,
    path: &str,
) -> Option<::aws_smithy_runtime_api::http::Response> {
    let host = format!("{signing_name}.{region}.amazonaws.com");
    let mut request = ::http::Request::builder()
        .method("GET")
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("accept", APPLICATION_JSON)
        .body(Vec::new())
        .ok()?;
    // The emulator verifies every request signature, so this call carries one too: the
    // credential the framework hands this service, signed through the tree's one in-process
    // signer, under the signing name the addressed service authenticates.
    ::service_common::in_process_sigv4::sign_in_process_request(
        &mut request,
        signing_name,
        region,
        ctx,
    )
    .await
    .ok()?;
    let (parts, body) = request.into_parts();
    let request = ::http::Request::from_parts(parts, SdkBody::from(::bytes::Bytes::from(body)));
    let request = ::aws_smithy_runtime_api::http::Request::try_from(request).ok()?;
    let connector = ctx.callback().http_connector();
    HttpConnector::call(&connector, request).await.ok()
}
