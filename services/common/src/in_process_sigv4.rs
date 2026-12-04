// SPDX-License-Identifier: CC0-1.0

//! The ONE SigV4 signature an emulated service puts on an IN-PROCESS call it makes to
//! another emulated service.
//!
//! A service that calls another one over the callback transport
//! (`OperationContext::callback`) is a CALLER like any other, so the request it sends has to
//! carry the signature the emulator's own verifier expects — otherwise the call is served
//! only while request authentication happens to be off. Producing that signature takes two
//! things, and both are the same for every caller: the identity (the credential the
//! framework hands every handler, which is the only identity an in-process request here can
//! be signed as) and the SigV4 settings the emulator's own verifier re-signs with
//! (`vendor/server/src/request_authentication.rs`) — the payload-checksum kind it computes
//! over the body and the header set it does not exclude. Written once here, so a signature
//! one service produces is the signature that verifier computes.
//!
//! Nothing here reaches the network, the clock's state or a store: it is a pure
//! transformation of the request it is handed, and the only value it reads from outside is
//! the emulator's own credential, which it puts in the request's `Authorization` and nowhere
//! else — never in a response, a log or a file.
//!
//! Services still carrying their own copy of this recipe, written before this module
//! existed: `service-com-amazonaws-cloudformation-cloudformation`
//! (`state::provisioning::sign_callback_request`),
//! `service-com-amazonaws-ecr-amazonec2containerregistry-v20150921`,
//! `service-com-amazonaws-sfn-awsstepfunctions` and
//! `service-com-amazonaws-serverlessapplicationrepository-serverlessapplicationrepository`.
//! They are to be MIGRATED onto this module rather than copied again; nothing new writes the
//! recipe out — call this module.
//!
//! [`presigned_query_signature`] is the same recipe for a caller that has to VERIFY a
//! presigned request's own signature rather than send one.

use ::aws_sigv4::http_request::{
    sign, PayloadChecksumKind, SignableBody, SignableRequest, SigningSettings,
};
use ::smithy_server_runtime::OperationContext;

/// The provider name the signing identity carries: it names the emulator rather than any
/// AWS credential source, and never travels on the wire.
const PROVIDER_NAME: &str = "aws-emulator";

/// SigV4-sign `request` in place, for the service `signing_name` in `region`, with the
/// credential the framework hands this handler.
///
/// The settings are the ones the emulator's own verifier re-signs with, so the signature
/// this produces is the one that verifier computes over the same request — which is what
/// lets an in-process call be served with request authentication ON.
///
/// `Err` carries what went wrong as text, for a caller that reports a call it could not
/// make; nothing is signed on that path, so the request is left exactly as it was.
pub async fn sign_in_process_request(
    request: &mut ::http::Request<Vec<u8>>,
    signing_name: &str,
    region: &str,
    ctx: &OperationContext<'_>,
) -> Result<(), String> {
    sign_callback_request(request, signing_name, region, ctx.callback()).await
}

/// The same signature, for a caller that holds the CALLBACK rather than the operation
/// context it came from.
///
/// A call made outside the handler's own stack frame — from a task an operation spawned,
/// or from a host function a running engine calls — has the callback
/// ([`::smithy_server_runtime::EmbeddedEmulator`], which is `Clone` and `'static`) but no
/// borrowed [`OperationContext`]. It is the same identity and the same settings either
/// way, so there is one implementation and [`sign_in_process_request`] is this with the
/// context's callback handed in.
pub async fn sign_callback_request(
    request: &mut ::http::Request<Vec<u8>>,
    signing_name: &str,
    region: &str,
    callback: &::smithy_server_runtime::EmbeddedEmulator,
) -> Result<(), String> {
    use ::aws_credential_types::provider::ProvideCredentials;

    let credentials = callback
        .aws_credentials_provider()
        .provide_credentials()
        .await
        .map_err(|error| error.to_string())?;
    sign_in_process_request_as(
        request,
        signing_name,
        region,
        credentials.access_key_id(),
        credentials.secret_access_key(),
    )
    .await
}

/// The SigV4 signature a PRESIGNED request carries in its own query, computed with the same
/// signer — for a caller that has to VERIFY one rather than send it.
///
/// A presigned request carries the signature as a query parameter rather than in a header, and
/// what a verifier needs is the signature VALUE for the request as it stands, at the instant it
/// was signed, so it can be compared with the one presented. That is the same recipe as the
/// signature above with two settings changed — the signature's location and the validity it
/// states — so it lives here beside it rather than being written out a second time by whoever
/// needs it (today the authentication token an IAM-authenticated database login presents, which
/// is a presigned `connect` request).
///
/// `headers` are the headers the request is signed over, as `(name, value)`; `url` carries the
/// request's own query, to which the signer adds the fields it computes
/// (`X-Amz-Algorithm`, `X-Amz-Credential`, `X-Amz-Date`, `X-Amz-Expires`, `X-Amz-SignedHeaders`).
/// The body is EMPTY, which is what a presigned `GET` is signed over.
///
/// `None` where the request cannot be signed at all (a URL the signer does not read, a validity
/// it does not take). The secret is used for the computation and nowhere else — it is never
/// returned, logged or stored.
pub fn presigned_query_signature(
    request: &PresignedRequest<'_>,
    access_key_id: &str,
    secret_access_key: &str,
) -> Option<String> {
    use ::aws_sigv4::http_request::{SignatureLocation, SigningSettings};

    let identity: ::aws_smithy_runtime_api::client::identity::Identity =
        ::aws_credential_types::Credentials::builder()
            .provider_name(PROVIDER_NAME)
            .access_key_id(access_key_id)
            .secret_access_key(secret_access_key)
            .build()
            .into();
    let mut settings = SigningSettings::default();
    settings.signature_location = SignatureLocation::QueryParams;
    settings.expires_in = Some(request.expires_in);
    settings.payload_checksum_kind = PayloadChecksumKind::NoHeader;
    settings.excluded_headers = None;
    let params = ::aws_sigv4::sign::v4::SigningParams::builder()
        .identity(&identity)
        .region(request.region)
        .name(request.signing_name)
        .settings(settings)
        .time(request.signed_at)
        .build()
        .ok()?;
    let signable = SignableRequest::new(
        request.method,
        request.url,
        request
            .headers
            .iter()
            .map(|(name, value)| (*name, *value)),
        SignableBody::Bytes(&[]),
    )
    .ok()?;
    let (_instructions, signature) = sign(signable, &params.into()).ok()?.into_parts();
    Some(signature)
}

/// The request [`presigned_query_signature`] computes a signature over: what the presigned
/// request itself states.
#[derive(Debug, Clone)]
pub struct PresignedRequest<'a> {
    /// The HTTP method the request was presigned for.
    pub method: &'a str,
    /// Its whole URL, carrying the request's own query parameters.
    pub url: &'a str,
    /// The headers it is signed over, as `(name, value)` — `host` for a presigned request.
    pub headers: &'a [(&'a str, &'a str)],
    /// The service the request was signed for, as its credential scope names it.
    pub signing_name: &'a str,
    /// The Region of that scope.
    pub region: &'a str,
    /// The instant it was signed at, which the scope's date and `X-Amz-Date` carry.
    pub signed_at: ::std::time::SystemTime,
    /// The validity it states, which `X-Amz-Expires` carries.
    pub expires_in: ::std::time::Duration,
}

/// The same signature, made with a credential the CALLER holds rather than with the
/// framework's own.
///
/// One call a service makes for another identity than its own needs this: a credential its
/// operation created in the emulator's credential store
/// (`OperationContext::credential_store`), which the emulator's verifier resolves exactly as
/// it resolves the framework's — so the call is served with request authentication on, and
/// the service SERVING it can tell which credential made it. Everything else is
/// [`sign_callback_request`]'s: the same settings the verifier re-signs with, and nothing
/// read from outside the request.
///
/// The secret is put in the request's `Authorization` and nowhere else — never in a
/// response, a log or a file.
pub async fn sign_in_process_request_as(
    request: &mut ::http::Request<Vec<u8>>,
    signing_name: &str,
    region: &str,
    access_key_id: &str,
    secret_access_key: &str,
) -> Result<(), String> {
    let identity: ::aws_smithy_runtime_api::client::identity::Identity =
        ::aws_credential_types::Credentials::builder()
            .provider_name(PROVIDER_NAME)
            .access_key_id(access_key_id)
            .secret_access_key(secret_access_key)
            .build()
            .into();
    let mut settings = SigningSettings::default();
    settings.payload_checksum_kind = PayloadChecksumKind::NoHeader;
    settings.excluded_headers = None;
    let params = ::aws_sigv4::sign::v4::SigningParams::builder()
        .identity(&identity)
        .region(region)
        .name(signing_name)
        .settings(settings)
        .time(::std::time::SystemTime::now())
        .build()
        .map_err(|error| error.to_string())?;
    let body = request.body().clone();
    let headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let signable = SignableRequest::new(
        request.method().as_str(),
        request.uri().to_string(),
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
        SignableBody::Bytes(&body),
    )
    .map_err(|error| error.to_string())?;
    let (instructions, _signature) = sign(signable, &params.into())
        .map_err(|error| error.to_string())?
        .into_parts();
    instructions.apply_to_request_http1x(request);
    Ok(())
}
