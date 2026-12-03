// SPDX-License-Identifier: CC0-1.0

//! What EVERY one of this service's data planes reads and answers with: how an endpoint's
//! host and path are read, how an authorizer's identity source is looked up in a request,
//! and the `{"message": …}` envelope an answer is rendered in — which on the WEBSOCKET plane
//! names the call it is about as well ([`websocket_gateway_body`]).
//!
//! API Gateway v2 serves two protocols and a developer portal from one control plane, and
//! each has a data plane of its own — [`super::websocket`] for the RFC 6455 opening
//! handshake of a WEBSOCKET api, [`super::invoke`] for a request to a route of an HTTP api,
//! [`super::portal`] for the website a published portal serves — and the two api planes are
//! addressed at the SAME endpoint shape, the one `Api$ApiEndpoint` documents
//! (`{api-id}.execute-api.{region}.amazonaws.com`, "the stage name … appended to this URI
//! to form a complete path to a deployed API stage"), while the portal's is the domain
//! `EndpointConfigurationResponse$PortalDefaultDomainName` reports. All of them answer in
//! the same envelope. This module owns those shared readings so the planes cannot disagree
//! about which host is one of this service's endpoints, which path space belongs to another
//! service, or what a refusal looks like on the wire.
//!
//! Everything here is a PURE reading of a request plus stored values: nothing in this
//! module touches state, and every function is total — a host, path or expression it
//! cannot read answers `None` rather than panicking on a caller's input.

use std::borrow::Cow;
use std::collections::BTreeMap;

use aws_smithy_runtime_api::http::{Response as RtResponse, StatusCode};
use aws_smithy_types::body::SdkBody;
use smithy_server_runtime::http;

/// The second label of every `execute-api` endpoint host: `{api-id}.execute-api.…`.
///
/// Re-exported from [`crate::state::EXECUTE_API_LABEL`], which owns the label because the
/// control plane ANNOUNCES it (see `crate::state::emulator_served_api_endpoint`), so what
/// a caller is given and what the data planes read are one constant.
pub use crate::state::EXECUTE_API_LABEL;

/// The path segment that belongs to ApiGatewayManagementApi rather than to a stage.
///
/// `@connections` is bound on the SAME host an api is reached at — that service binds
/// `DELETE|GET|POST /@connections/{ConnectionId}` and its callers address it through the
/// api's invoke URL — so a request naming it is not one of this service's to answer and is
/// left to the service that models it. Claiming it here would make two services claim one
/// request, which the router answers `500 AmbiguousService`.
pub const CONNECTIONS_SEGMENT: &str = "@connections";

/// The media type a data plane answers in. A data plane is plain HTTPS rather than a
/// modelled operation, so it answers in the envelope API Gateway answers in — a JSON body
/// — rather than in this service's restJson1 error envelope.
pub const JSON_CONTENT_TYPE: &str = "application/json";

/// The member a data-plane body carries its reason under: API Gateway's own `execute-api`
/// error bodies are `{"message": …}`.
pub const MESSAGE_MEMBER: &str = "message";

/// The response header a restJson1 client resolves an error shape from, set so a caller
/// can branch on a refusal without parsing the body.
pub const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The status a request this service cannot place at all is answered with — a fault of the
/// emulator or of the api's configuration, never of the caller.
pub const UNPLACEABLE_STATUS: u16 = 500;

/// The sentence every refusal this service makes about the CALLER'S ADMISSION carries: `403`
/// `{"message":"Forbidden"}`. The classes that word it that way are a call whose credential or
/// authorization did not admit it, a request to a domain or portal publication that serves it
/// nothing, and an RFC 6455 opening handshake a WEBSOCKET api's endpoint serves no api or stage
/// for. A request an HTTP api's endpoint simply has nothing for is [`not_found`] instead.
pub const FORBIDDEN_MESSAGE: &str = "Forbidden";

/// The status that sentence is answered with.
pub const FORBIDDEN_STATUS: u16 = 403;

/// The sentence the `execute-api` plane of a WEBSOCKET api refuses a call that presents NO
/// CREDENTIAL to a route requiring one with: `403`
/// `{"message":"Missing Authentication Token"}`.
///
/// It is the class API Gateway keeps for a request that carried nothing to authenticate — the
/// body of its own `MISSING_AUTHENTICATION_TOKEN` gateway response, which the sibling REST
/// data plane of API Gateway answers an unsigned call to an `AWS_IAM` method with
/// (`service_com_amazonaws_apigateway_backplanecontrolservice::service::invoke::unrouted_call`)
/// — and it is told APART from [`FORBIDDEN_MESSAGE`], the answer for a credential that WAS
/// presented and did not admit the call. A client acts on the two differently: one says to sign
/// the request at all, the other that the credential it signed with does not admit it.
///
/// An HTTP api's plane has no gateway responses and words both as [`FORBIDDEN_MESSAGE`], so
/// this sentence is the WEBSOCKET plane's ([`crate::service::websocket`]).
pub const MISSING_AUTHENTICATION_TOKEN_MESSAGE: &str = "Missing Authentication Token";

/// Whether `status` is a CLIENT error: one of the `4xx` class, whose cause is the call rather
/// than the api serving it.
///
/// One reading for both planes, so what a gateway refuses a caller with, what an HTTP api's
/// stage counts in its `4xx` series and what a WebSocket stage meters as its client-error
/// count cannot disagree. The class is the one HTTP defines: "4xx (Client Error): The request
/// contains bad syntax or cannot be fulfilled" (RFC 9110 §15.5), so every status from 400 up
/// to but not including 500 is one.
pub fn is_client_error_status(status: u16) -> bool {
    (FIRST_CLIENT_ERROR_STATUS..FIRST_SERVER_ERROR_STATUS).contains(&status)
}

/// Whether `status` is a SERVER error: one of the `5xx` class, "the server is aware that it has
/// erred or is incapable of performing the requested method" (RFC 9110 §15.6) — the class
/// beside [`is_client_error_status`]'s, read the same one way.
pub fn is_server_error_status(status: u16) -> bool {
    (FIRST_SERVER_ERROR_STATUS..FIRST_SERVER_ERROR_STATUS + STATUSES_PER_CLASS)
        .contains(&status)
}

/// The lowest status of the client-error class and the lowest of the server-error class, and
/// how many statuses a class holds (RFC 9110 §15.5, §15.6).
const FIRST_CLIENT_ERROR_STATUS: u16 = 400;
const FIRST_SERVER_ERROR_STATUS: u16 = 500;
const STATUSES_PER_CLASS: u16 = 100;

/// The status a request whose authorizer refused it, or was not even invoked, is answered
/// with: "it returns a 401 Unauthorized response without calling the Lambda function"
/// (`Authorizer$IdentitySource`).
pub const UNAUTHORIZED_STATUS: u16 = 401;

/// The sentence that status carries.
pub const UNAUTHORIZED_MESSAGE: &str = "Unauthorized";

/// The status a request a served endpoint has nothing at is answered with, and its
/// sentence — the endpoint serves the host, but nothing of it serves this method and path.
pub const NOT_FOUND_STATUS: u16 = 404;
pub const NOT_FOUND_MESSAGE: &str = "Not Found";

/// The first path segment that marks an endpoint carried IN THE PATH rather than in the
/// host. Re-exported from [`crate::state::LOCAL_ENDPOINT_PREFIX`], which owns the marker
/// because the control plane ANNOUNCES it (see
/// `crate::state::announced_portal_site_base`), so what a caller is given and
/// what the data planes read are one constant.
pub use crate::state::LOCAL_ENDPOINT_PREFIX;

/// The host a core-owned SOCKET of this service names this emulator's own front door by when
/// it re-addresses a request there: the endpoint that names THIS service, so the request
/// resolves to the plane it is meant for. The resource itself is named by the reserved
/// data-plane path behind [`LOCAL_ENDPOINT_PREFIX`], never by this host.
///
/// Read by every socket that re-addresses — a custom domain name's
/// ([`super::domain_name_socket`]) and a portal's ([`super::portal_socket`]) — so the two
/// cannot drift apart.
pub const SERVICE_ENDPOINT_HOST: &str = "apigateway.amazonaws.com";

/// What a core-owned SOCKET of this service re-addresses one request as: the reserved
/// data-plane endpoint of the resource that socket stands for, and the request within it.
///
/// Named fields rather than a row of `&str` parameters, because two of them are the CLIENT's
/// own text and a transposition would be silent.
pub struct Readdressing<'r> {
    /// The segment that names the resource's PLANE behind [`LOCAL_ENDPOINT_PREFIX`] — an api's
    /// (`crate::state::EXECUTE_API_LABEL`) or a portal's
    /// (`crate::state::PORTAL_ENDPOINT_LABEL`).
    pub label: &'r str,
    /// The id of the resource the request is placed on.
    pub resource_id: &'r str,
    /// The path WITHIN that resource, as the socket resolved it.
    pub within: &'r str,
    /// The query string to carry on, with its leading `?`, or empty for a request that sent
    /// none.
    pub query: &'r str,
}

/// Where a request a core-owned SOCKET of this service accepted goes when that socket stands
/// for one RESOURCE of this account: this emulator's own front door
/// ([`SERVICE_ENDPOINT_HOST`]) at that resource's reserved data-plane endpoint
/// (`/{LOCAL_ENDPOINT_PREFIX}/{label}/{resource_id}`), with the path WITHIN the resource and
/// the query string the client sent carried under it.
///
/// `Addressed::Refused(status, message)` — `refused_with` — for a target that does not render
/// as one UNDER that endpoint, the one thing a path the CLIENT chose must not be able to
/// leave. Three readings make that so:
///
/// * the within-resource path is rooted at `/` or empty, so nothing the client sent can be
///   appended to the last label of the endpoint itself (`…/{resource-id}` + `x`, which names
///   another resource);
/// * it carries no DOT SEGMENT, in the clear or percent-encoded
///   (`service_common::data_plane_addressing::carries_a_dot_segment`, the tree's one reading of
///   that question): `.`/`..` are not text to anything that resolves a reference — RFC 3986
///   §5.2.4 REMOVES the segment ahead of `..` — so such a path leaves this endpoint at whatever
///   hop resolves it, however it compared here;
/// * and the RENDERED target's path is then the endpoint itself or a path under its own `/`,
///   compared on that segment boundary rather than as a string prefix.
///
/// The ONE statement of that composition, shared by every socket of this service that
/// re-addresses — a custom domain name's ([`super::domain_name_socket`]), a portal's
/// ([`super::portal_socket`]) and the api data plane's ([`super::invoke_plane_socket`]) — so
/// the escape guard cannot drift between them. Each caller brings its own label, resource id
/// and within-resource path, and the refusal its own endpoint space answers with.
pub fn readdressed_within(
    addressed: Readdressing<'_>,
    refused_with: (u16, &'static str),
) -> super::websocket::endpoint_http::Addressed {
    let Readdressing {
        label,
        resource_id,
        within,
        query,
    } = addressed;
    let prefix = format!("/{LOCAL_ENDPOINT_PREFIX}/{label}/{resource_id}");
    readdressed_under(&prefix, within, query, refused_with)
}

/// What a core-owned SOCKET of this service re-addresses one request as when that socket stands
/// for a HOST of the CALLER's own choosing: the reserved namespace, the name itself, and the
/// request's own path under it.
pub struct CarriedHost<'r> {
    /// The host the request is placed under, which is the name the socket stands for.
    pub host: &'r str,
    /// The path the CLIENT sent, rooted at `/` or empty.
    pub within: &'r str,
    /// The query string to carry on, with its leading `?`, or empty for a request that sent
    /// none.
    pub query: &'r str,
}

/// Where a request a core-owned SOCKET of this service accepted goes when that socket stands
/// for a NAME of the caller's own rather than for one resource of this account: this emulator's
/// own front door, with the name carried in the reserved path namespace
/// (`/{LOCAL_ENDPOINT_PREFIX}/{host}`) and the client's own path and query carried under it.
///
/// It is the addressing a client that resolves that name NOWHERE writes for itself — the one
/// every data plane of this tree is reached through — so the request the socket hands on and the
/// request such a client sends are one shape, resolved by one reading
/// ([`super::invoke::custom_domain_arrival`]).
///
/// The three guards are [`readdressed_within`]'s, over the endpoint the name makes: `within` is
/// rooted at `/` or empty, it carries no dot segment, and the RENDERED target's path is that
/// endpoint or a path under its own `/`. So a path the CLIENT chose cannot leave the record it
/// was addressed to, whatever it spells.
pub fn readdressed_at_carried_host(
    addressed: CarriedHost<'_>,
    refused_with: (u16, &'static str),
) -> super::websocket::endpoint_http::Addressed {
    let CarriedHost {
        host,
        within,
        query,
    } = addressed;
    let prefix = format!("/{LOCAL_ENDPOINT_PREFIX}/{host}");
    readdressed_under(&prefix, within, query, refused_with)
}

/// The request re-addressed at this emulator's own front door under the endpoint `prefix`, with
/// `within` and `query` carried beneath it — the ONE composition and the ONE escape guard both
/// re-addressings above are made of.
fn readdressed_under(
    prefix: &str,
    within: &str,
    query: &str,
    refused_with: (u16, &'static str),
) -> super::websocket::endpoint_http::Addressed {
    use super::websocket::endpoint_http::Addressed;

    let refused = || Addressed::Refused(refused_with.0, refused_with.1);
    if !within.is_empty() && !within.starts_with('/') {
        return refused();
    }
    if ::service_common::data_plane_addressing::carries_a_dot_segment(within) {
        return refused();
    }
    let under = format!("{prefix}/");
    let uri = format!("https://{SERVICE_ENDPOINT_HOST}{prefix}{within}{query}");
    let stays_under = ::http::Uri::try_from(&uri)
        .map(|rendered| {
            let path = rendered.path();
            path == prefix || path.starts_with(&under)
        })
        .unwrap_or(false);
    if !stays_under {
        return refused();
    }
    Addressed::At {
        uri,
        host: SERVICE_ENDPOINT_HOST.to_string(),
    }
}

/// The identity-source spellings that name a REQUEST HEADER, from
/// `Authorizer$IdentitySource`: "this value is route.request.header.Auth … for WebSocket
/// APIs. For HTTP APIs, use selection expressions prefixed with $, for example,
/// $request.header.Auth".
pub const HEADER_IDENTITY_SOURCES: &[&str] = &["route.request.header.", "$request.header."];

/// The identity-source spellings that name a QUERY STRING PARAMETER; the same member's
/// `route.request.querystring.Name` and `$request.querystring.Name`.
pub const QUERY_IDENTITY_SOURCES: &[&str] =
    &["route.request.querystring.", "$request.querystring."];

/// The identity-source spellings that name a STAGE VARIABLE — "the identity source can be
/// headers, query string parameters, stage variables, and context parameters"
/// (`Authorizer$IdentitySource`), read from the stage the request addresses.
pub const STAGE_VARIABLE_IDENTITY_SOURCES: &[&str] = &["stagevariables.", "$stagevariables."];

/// The identity-source spellings that name a CONTEXT parameter, the fourth part the same
/// member names. The service computes one for every call, so a request cannot be missing
/// it, and a data plane neither reads nor refuses on one.
pub const CONTEXT_IDENTITY_SOURCES: &[&str] = &["context.", "$context."];

/// `403` `{"message":"Forbidden"}` — the answer an `execute-api` endpoint gives for an api
/// or a stage it does not serve.
///
/// An api id NO api of this emulator resolves to is one of those: the `execute-api` endpoint
/// space is shared by every api, and an address in it whose api id names none — the address
/// a client keeps calling after the api behind it was deleted — is answered here, by the
/// endpoint space, before any api's own protocol could decide anything about it. That is a
/// DIFFERENT fact from an api that exists and serves nothing at the address asked for, which
/// is [`not_found`].
pub fn forbidden() -> RtResponse {
    json_response(FORBIDDEN_STATUS, FORBIDDEN_MESSAGE, None)
}

/// `404` `{"message":"Not Found"}` — the answer an HTTP api's `execute-api` endpoint gives
/// for a request it has nothing for: an api whose default endpoint is turned off
/// ([`serves_default_endpoint`]), a path naming no stage of the api, a stage with no
/// deployment released to it, and a method and path no route of a served stage matches. One
/// function for all of them, because they are one fact to the client — this api serves
/// nothing at that address — and must not be distinguishable from each other.
///
/// An address whose api id resolves to NO api is not one of them: nothing of an api was read
/// for it, so it is the endpoint space's own [`forbidden`].
pub fn not_found() -> RtResponse {
    json_response(NOT_FOUND_STATUS, NOT_FOUND_MESSAGE, None)
}

/// The status an `execute-api` endpoint refuses the REQUEST ITSELF with: what arrived is not
/// a request this endpoint can resolve anything of, so nothing of the api is read for it.
pub const BAD_REQUEST_STATUS: u16 = 400;

/// The sentence that status carries — the status's own reason phrase (RFC 9110 §15.5.1), the
/// convention every other sentence this endpoint answers follows ([`NOT_FOUND_MESSAGE`],
/// [`FORBIDDEN_MESSAGE`], [`UNAUTHORIZED_MESSAGE`]).
pub const BAD_REQUEST_MESSAGE: &str = "Bad Request";

/// `400` `{"message":"Bad Request"}` — the envelope the gateway answers a request it cannot
/// read as one, before anything of the api it addressed is resolved.
pub fn bad_request() -> RtResponse {
    json_response(BAD_REQUEST_STATUS, BAD_REQUEST_MESSAGE, None)
}

/// Whether an HTTP api's DEFAULT `execute-api` endpoint serves anything at all, read off the
/// api's OWN record.
///
/// "Specifies whether clients can invoke your API by using the default execute-api endpoint.
/// By default, clients can invoke your API with the default
/// https://{api_id}.execute-api.{region}.amazonaws.com endpoint. To require that clients use
/// a custom domain name to invoke your API, disable the default endpoint"
/// (`Api$DisableExecuteApiEndpoint`): while the member is set, that endpoint serves NOTHING
/// of the api — whatever stage, deployment, route or authorization the request would have
/// resolved — and it serves again as soon as the member is cleared.
///
/// For an HTTP api that takes effect on EVERY stage at once, needing no deployment: AWS
/// documents disabling the default endpoint of an HTTP api with no redeployment step, so a
/// stage still pinned to a deployment released before the change is refused too. A WEBSOCKET
/// api's endpoint is gated on what its serving stage DEPLOYED instead
/// ([`serves_default_endpoint_as_deployed`]), which is the one difference between the two
/// planes' readings of this one member.
///
/// The HTTP data plane reads the member HERE, and each plane answers an endpoint that is off
/// with ITS OWN answer for an api that serves nothing at the address asked for — the HTTP
/// plane's [`not_found`], the WebSocket plane's [`forbidden`]. An addressing that resolves an
/// api is still this service's to answer either way, since the host or path the client used is
/// one this very service announced for the api.
pub fn serves_default_endpoint(api: &crate::state::Api) -> bool {
    !api.disable_execute_api_endpoint
}

/// Whether a WEBSOCKET api's DEFAULT `execute-api` endpoint serves anything at all AT ONE
/// STAGE, read off the configuration that stage's released deployment FROZE
/// ([`crate::state::DeployedConfiguration`]).
///
/// The member is the same `Api$DisableExecuteApiEndpoint` the HTTP plane reads
/// ([`serves_default_endpoint`]); what differs is WHICH copy of it decides. Disabling the
/// default endpoint of a WebSocket api is a change its stages pick up through a DEPLOYMENT, so
/// a stage keeps answering the opening handshake exactly as it did until a deployment released
/// after the change is the one that stage serves — a stage whose `AutoDeploy` is on has one
/// released to it by the service as soon as the api changes, while a stage pinned to a
/// deployment of its caller's choosing keeps serving what that deployment froze until a new
/// one is released to it.
///
/// Read by both addressings of the WebSocket plane — the api's own socket and this emulator's
/// service endpoint — so neither can disagree with the other about an endpoint being off.
pub fn serves_default_endpoint_as_deployed(
    deployed: &crate::state::DeployedConfiguration,
) -> bool {
    !deployed.disable_execute_api_endpoint
}

/// The reference form a stage variable is interpolated into an integration's configuration
/// under: `${stageVariables.<name>}`.
///
/// "You can use API Gateway stage variables … as part of an HTTP integration URL", written
/// as `http://${stageVariables.<variable_name>}/resource` — so the backend a stage reaches
/// is chosen by the stage's own variables rather than by the integration record, which is
/// the documented way one api serves a different backend per stage. That is the ONE spelling
/// the reference is documented under, so it is the one matched: a reference spelled any other
/// way is not this one and is left as written.
pub const STAGE_VARIABLE_REFERENCE_PREFIX: &str = "stageVariables.";

/// `template` with every `${stageVariables.<name>}` reference replaced by the value the
/// stage carries for that variable, or `None` when the stage carries no value for one of
/// the variables it names, or when the result would not fit the member it is a value of.
///
/// `None` is "this configuration could not be resolved for this stage", which is a fault of
/// the api's configuration rather than of the caller: the backend the reference names does
/// not exist for this stage, or does not fit in the URI the integration holds, so nothing
/// can be reached at it.
///
/// BOUNDED: the resolved value is still a value of the member it came from, so it is held to
/// that member's own documented length ([`crate::state::INTEGRATION_URI_LEN`]) — checked
/// BEFORE each substitution appends, so the string this builds cannot grow past that bound
/// however many references the template carries and however long the stage's values are.
/// Both factors of the expansion are therefore capped by a constant rather than by the
/// request, and nothing a client sends chooses the work or the answer's size.
///
/// Every OTHER `${…}` reference is left EXACTLY as written: this reads only the part of the
/// configuration a stage decides, so a mapping expression of another kind — and a reference
/// spelled otherwise than the documented [`STAGE_VARIABLE_REFERENCE_PREFIX`] — is carried
/// through for whatever reads it rather than being resolved, or refused, here. The variable
/// NAME is read as written too, since that is the key the stage stores it under.
pub fn resolve_stage_variables(
    template: &str,
    stage_variables: &BTreeMap<String, String>,
) -> Option<String> {
    const OPEN: &str = "${";
    // The bound every piece below is appended under: the upper end of the window the
    // member's own shape documents.
    let limit = crate::state::INTEGRATION_URI_LEN.1;
    let mut resolved = String::with_capacity(template.len().min(limit));
    // Append `piece`, or answer `None` when it would take the result past the bound.
    let push = |resolved: &mut String, piece: &str| -> Option<()> {
        (resolved.chars().count() + piece.chars().count() <= limit).then(|| resolved.push_str(piece))
    };
    let mut rest = template;
    while let Some(at) = rest.find(OPEN) {
        push(&mut resolved, &rest[..at])?;
        let after = &rest[at + OPEN.len()..];
        // An unterminated `${` closes no reference at all, so it is text like any other.
        let Some((reference, tail)) = after.split_once('}') else {
            push(&mut resolved, OPEN)?;
            rest = after;
            continue;
        };
        match reference
            .strip_prefix(STAGE_VARIABLE_REFERENCE_PREFIX)
            .filter(|name| !name.is_empty())
        {
            Some(name) => push(&mut resolved, stage_variables.get(name)?)?,
            None => {
                push(&mut resolved, OPEN)?;
                push(&mut resolved, reference)?;
                push(&mut resolved, "}")?;
            }
        }
        rest = tail;
    }
    push(&mut resolved, rest)?;
    Some(resolved)
}

/// The reference form a ROUTE PATH VARIABLE is interpolated into an integration's
/// configuration under: `{<name>}`, the same spelling the route key declares the variable
/// with.
///
/// An HTTP integration's URI may carry the route's own path variables — a route `GET
/// /pets/{id}` fronting `http://backend/pets/{id}` reaches `/pets/77` for `GET /pets/77` — so
/// the backend a request reaches is the one the request's OWN path names rather than a
/// literal brace path. The reference is resolved per request, against the parameters the
/// matched route key captured off that request
/// (`crate::service::invoke::proxy_event::ProxyRequest::path_parameters`).
pub const PATH_VARIABLE_OPEN: char = '{';

/// `template` with every `{<name>}` reference replaced by the value `path_parameters` holds
/// for that name, or `None` when the result would not fit the member it is a value of.
///
/// A reference naming a parameter the matched route captured none of is left EXACTLY as
/// written: this reads only the part of the configuration the REQUEST's path decides, so a
/// brace expression of another kind is carried through for whatever reads it rather than
/// being resolved, or refused, here. So is a `${…}` reference, which is the stage-variable
/// spelling ([`resolve_stage_variables`]) and not this one.
///
/// BOUNDED the same way stage-variable resolution is: the resolved value is still a value of
/// the member it came from, so it is held to that member's own documented length
/// ([`crate::state::INTEGRATION_URI_LEN`]), checked BEFORE each substitution appends — so
/// neither the number of references nor the length of a path segment the caller sent chooses
/// how much is built.
pub fn resolve_path_variables(
    template: &str,
    path_parameters: &BTreeMap<String, String>,
) -> Option<String> {
    let limit = crate::state::INTEGRATION_URI_LEN.1;
    let mut resolved = String::with_capacity(template.len().min(limit));
    let push = |resolved: &mut String, piece: &str| -> Option<()> {
        (resolved.chars().count() + piece.chars().count() <= limit).then(|| resolved.push_str(piece))
    };
    let mut rest = template;
    while let Some(at) = rest.find(PATH_VARIABLE_OPEN) {
        // A `{` the stage-variable spelling opened belongs to that reference, so it is text
        // here: the two forms are resolved by their own readers.
        let after_dollar = at > 0 && rest[..at].ends_with('$');
        push(&mut resolved, &rest[..at])?;
        let after = &rest[at + PATH_VARIABLE_OPEN.len_utf8()..];
        // An unterminated `{` closes no reference at all, so it is text like any other.
        let Some((name, tail)) = after.split_once('}') else {
            push(&mut resolved, "{")?;
            rest = after;
            continue;
        };
        match path_parameters
            .get(name)
            .filter(|_| !after_dollar && !name.is_empty())
        {
            Some(value) => push(&mut resolved, value)?,
            None => {
                push(&mut resolved, "{")?;
                push(&mut resolved, name)?;
                push(&mut resolved, "}")?;
            }
        }
        rest = tail;
    }
    push(&mut resolved, rest)?;
    Some(resolved)
}

/// The two members a WEBSOCKET api's data plane names a CALL by beside the reason it carries
/// under [`MESSAGE_MEMBER`]: the connection the call belongs to, and the id of the call
/// itself. API Gateway's own `execute-api` answers on that plane — the refusal of an opening
/// handshake, and the frame it sends for a message it cannot route or serve — are
/// `{"message": …, "connectionId": …, "requestId": …}`.
pub const CONNECTION_ID_MEMBER: &str = "connectionId";
pub const REQUEST_ID_MEMBER: &str = "requestId";

/// The body a WEBSOCKET api's data plane words a GATEWAY answer in: its reason, the connection
/// it is about and the id of the call ([`CONNECTION_ID_MEMBER`], [`REQUEST_ID_MEMBER`]).
///
/// The ONE spelling of that envelope, so the refusal a client reads from an opening handshake
/// and the frame it reads over an established connection carry the same members.
pub fn websocket_gateway_body(message: &str, connection_id: &str, request_id: &str) -> String {
    let envelope: BTreeMap<&str, &str> = [
        (MESSAGE_MEMBER, message),
        (CONNECTION_ID_MEMBER, connection_id),
        (REQUEST_ID_MEMBER, request_id),
    ]
    .into_iter()
    .collect();
    ::serde_json::to_string(&envelope)
        .unwrap_or_else(|_| ::serde_json::json!({ MESSAGE_MEMBER: message }).to_string())
}

/// [`json_response`] for a refusal the GATEWAY states on the WEBSOCKET plane, which names the
/// call it refused ([`websocket_gateway_body`]).
pub fn websocket_json_response(
    status: u16,
    message: &str,
    connection_id: &str,
    request_id: &str,
) -> RtResponse {
    rendered(
        status,
        websocket_gateway_body(message, connection_id, request_id).into_bytes(),
        None,
    )
}

/// One data-plane response: a status, a JSON `{"message": …}` body, and, for a refusal a
/// client branches on, the error code in [`ERROR_TYPE_HEADER`].
pub fn json_response(status: u16, message: &str, error_code: Option<&str>) -> RtResponse {
    rendered(
        status,
        ::serde_json::json!({ MESSAGE_MEMBER: message })
            .to_string()
            .into_bytes(),
        error_code,
    )
}

/// One data-plane response carrying `body`: the status, that body as the JSON it is, and the
/// error code a refusal a client branches on carries.
fn rendered(status: u16, body: Vec<u8>, error_code: Option<&str>) -> RtResponse {
    let length = body.len();
    let mut response = RtResponse::new(
        StatusCode::try_from(status).unwrap_or(
            StatusCode::try_from(UNPLACEABLE_STATUS).expect("500 is a valid status code"),
        ),
        SdkBody::from(body),
    );
    let headers = response.headers_mut();
    let _ = headers.try_insert("content-type", JSON_CONTENT_TYPE);
    let _ = headers.try_insert("content-length", length.to_string());
    if let Some(error_code) = error_code {
        let _ = headers.try_insert(ERROR_TYPE_HEADER, error_code.to_string());
    }
    response
}

/// One header's value as text, or `None` when it is absent or not text.
pub fn header_of<'h>(headers: &'h http::HeaderMap, name: &str) -> Option<&'h str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// Every header field a request carried, by LOWERCASED name, with ONE ENTRY PER FIELD LINE
/// ([`FieldValues`]) in the order the lines arrived.
///
/// A field name is case-insensitive (RFC 9110 §5.1), so the lowercased name is the one key
/// a lookup can be made under; a field the sender REPEATED keeps both of its values here
/// rather than one of them, because the two field lines are what the request carried and
/// what a multi-valued event member reports.
pub fn header_field_values<'h, Fields>(fields: Fields) -> FieldValues
where
    Fields: IntoIterator<Item = (&'h str, &'h str)>,
{
    let mut headers: FieldValues = BTreeMap::new();
    for (name, value) in fields {
        headers
            .entry(name.to_ascii_lowercase())
            .or_default()
            .push(value.to_string());
    }
    headers
}

/// The first label of `host` when `host` is an `execute-api` endpoint: the api id, as the
/// store holds it.
///
/// The shape is `{api-id}.execute-api.{region}.amazonaws.com` — a first label, then the
/// [`EXECUTE_API_LABEL`] label, then at least a region and a domain. Any `:port` and
/// userinfo is removed first, as the front door's own host reader does. The region and the
/// domain are not matched against a list: an emulator serves whatever region a caller
/// addresses, and a FIPS or a dualstack spelling of the same endpoint is the same endpoint.
///
/// A host is a DNS NAME, and a DNS name is case-insensitive (RFC 4343), so the whole reading
/// is: the endpoint label is matched folded, and the api id is ANSWERED FOLDED — which is the
/// id this service minted and the key its store holds the api under. A client that wrote the
/// api's own endpoint in any other case therefore reaches the same api, at this emulator's
/// front door as at the address an api's own socket landed on
/// (`crate::service::invoke_plane_socket`, which folds the host it reads here for the same
/// reason). Borrowed when the label is already folded, which is every spelling this service
/// itself announces, so the common reading allocates nothing.
pub fn api_id_of_host(host: &str) -> Option<Cow<'_, str>> {
    let mut labels = host_name(host).split('.');
    let api_id = labels.next()?;
    // Folded before it is matched, because the two spellings are one name.
    let second = labels.next()?.to_ascii_lowercase();
    // The label is `execute-api` itself, or one of its endpoint VARIANTS, which AWS spells
    // with a suffix after a hyphen (`execute-api-fips`). A label that merely STARTS with
    // those characters (`execute-apifoo`) is a different host and is not claimed.
    let execute_api = second == EXECUTE_API_LABEL
        || second
            .strip_prefix(EXECUTE_API_LABEL)
            .is_some_and(|variant| variant.starts_with('-') && variant.len() > 1);
    if api_id.is_empty() || !execute_api {
        return None;
    }
    // A region label and a domain: `{api-id}.execute-api.{region}.amazonaws.com` has four
    // labels after the id, and the shortest form this accepts still has two, so a bare
    // `execute-api.something` (no api id in front) is not read as one.
    (labels.count() >= 2).then(|| folded_label(api_id))
}

/// `label` of a host as the records of this service hold it: as written when it is already
/// folded, and folded otherwise.
///
/// A DNS name is case-insensitive (RFC 4343), and every identifier this service mints is
/// lower case, so folding a label is what makes the two spellings of one name resolve to one
/// record. It is the one place that folding is done, so every reading of a host agrees.
pub fn folded_label(label: &str) -> Cow<'_, str> {
    if label.bytes().any(|byte| byte.is_ascii_uppercase()) {
        Cow::Owned(label.to_ascii_lowercase())
    } else {
        Cow::Borrowed(label)
    }
}

/// Whether `path` addresses the `@connections` space of ApiGatewayManagementApi, in either
/// of the two forms that service's callers use: with the stage prefix its endpoint carries
/// (`/{stage}/@connections/{id}`) and without it.
pub fn addresses_connections(path: &str) -> bool {
    path_segments(path)
        .into_iter()
        .take(2)
        .any(|segment| segment == CONNECTIONS_SEGMENT)
}

/// Whether `path` addresses that same space BENEATH A BASE PATH, which is how it is addressed
/// on a CUSTOM DOMAIN NAME: the mapping's key stands where the stage stands on an api's own
/// endpoint, and "the API mapping key" is a path of ANY number of segments, so the binding can
/// sit at any depth there rather than within the first two segments [`addresses_connections`]
/// reads.
///
/// Read only where a custom domain name's own mappings are resolved
/// ([`crate::service::invoke::custom_domain_arrival`]): the whole space is
/// ApiGatewayManagementApi's on every host of this service, and that service claims it at any
/// depth, so a reading of this question that stopped at the second segment would make two
/// services claim one request.
pub fn addresses_connections_under_a_base_path(path: &str) -> bool {
    path_segments(path)
        .into_iter()
        .any(|segment| segment == CONNECTIONS_SEGMENT)
}

/// The first non-empty path segment: the stage name of an invoke path.
pub fn first_segment(path: &str) -> Option<&str> {
    path_segments(path).into_iter().next()
}

/// The non-empty `/`-separated segments of a path.
pub fn path_segments(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// The first non-empty segment of `path` and the path that follows it (with its leading
/// `/`), or `None` for a path with no segment at all.
pub fn split_first_segment(path: &str) -> Option<(&str, &str)> {
    let trimmed = path.trim_start_matches('/');
    let (first, rest) = match trimmed.find('/') {
        Some(boundary) => (&trimmed[..boundary], &trimmed[boundary..]),
        None => (trimmed, "/"),
    };
    (!first.is_empty()).then_some((first, rest))
}

/// The service `host` names to the emulator's front door, or `None` when it names none.
///
/// The front door's OWN host reader decides it (`emulator_server::service_from_host`, the
/// last tier of the routing key every front door resolves), rather than a second rule
/// written here: the request the path addressings are read for is exactly the one that
/// reader can place nowhere — a loopback address or `localhost`, which is the only endpoint
/// a client on this machine can reach.
pub fn service_named_by_host(host: &str) -> Option<String> {
    let mut headers = http::HeaderMap::new();
    let value = http::HeaderValue::from_str(host).ok()?;
    headers.insert(http::header::HOST, value);
    ::emulator_server::service_from_host(&headers)
}

/// `host` with any userinfo and `:port` removed, the way the front door's own host reader
/// strips them: what is left is the name a stored endpoint host is compared against.
pub fn host_name(host: &str) -> &str {
    let without_userinfo = host.rsplit('@').next().unwrap_or(host);
    without_userinfo
        .split(':')
        .next()
        .unwrap_or(without_userinfo)
}

/// The authority of an absolute request URI, or `None` when the URI is origin-form.
pub fn authority_of(uri: &str) -> Option<&str> {
    let (_scheme, rest) = uri.split_once("://")?;
    Some(match rest.find('/') {
        Some(path_start) => &rest[..path_start],
        None => rest,
    })
}

/// The path component of a request URI, with any scheme, authority and query removed.
pub fn path_of(uri: &str) -> &str {
    // The query is dropped FIRST: a query VALUE may carry `://`, which a scheme scan over
    // the whole URI would mistake for the authority.
    let without_query = uri.split('?').next().unwrap_or(uri);
    match without_query.split_once("://") {
        Some((_scheme, authority_and_path)) => match authority_and_path.find('/') {
            Some(path_start) => &authority_and_path[path_start..],
            None => "/",
        },
        None => without_query,
    }
}

/// The raw query string of a request URI, or `None` when it carries none. The query is
/// where an identity source of the `querystring` form is read from.
pub fn query_of(uri: &str) -> Option<&str> {
    uri.split_once('?').map(|(_before, query)| query)
}

/// The query parameters of a request URI, decoded ONCE per request so that reading N
/// identity sources costs N lookups rather than N scans of the query string.
///
/// The query is decoded as `application/x-www-form-urlencoded` — the form a URI's query
/// carries — through the framework's own decoder for that grammar
/// (`aws_smithy_schema_server::query::parse_form_urlencoded`, which turns `+` into a space
/// and `%XX` into its byte, and reads a pair with no `=` as the empty value), so this file
/// states no grammar of its own and cannot disagree with the rest of the tree about one.
/// A name the query repeats keeps its FIRST value, the one a reader of the query meets
/// first.
pub fn query_parameters(uri: &str) -> BTreeMap<String, String> {
    let mut parameters = BTreeMap::new();
    let Some(query) = query_of(uri) else {
        return parameters;
    };
    for (name, value) in ::aws_smithy_schema_server::query::parse_form_urlencoded(query.as_bytes())
    {
        parameters.entry(name).or_insert(value);
    }
    parameters
}

/// Every value a request carried for one FIELD — a header field or a query-string
/// parameter — by name, with ONE ENTRY PER OCCURRENCE in the request, in the order they
/// arrived.
///
/// This is the occurrence-level reading every event member about the request is rendered
/// from: the multi-valued maps a proxy event carries report exactly these entries, and the
/// single-valued maps beside them report them joined ([`joined_fields`]). Holding the
/// occurrences — rather than one joined string to be taken apart again — is what keeps a
/// value that CONTAINS the separator one value: `?p=a,b` was sent once and is one value,
/// while `?p=a&p=b` was sent twice and is two, and no reading of the joined form can tell
/// those apart.
pub type FieldValues = BTreeMap<String, Vec<String>>;

/// The separator that carries several values of one field as a single value, and the one a
/// joined value is read as naming several: "a recipient MAY combine multiple field lines
/// within the same field section into one field line … by appending each subsequent field
/// line value … separated by a comma" (RFC 9110 §5.3).
pub const FIELD_LIST_SEPARATOR: &str = ",";

/// `values` with each name against ONE value: its occurrences joined by
/// [`FIELD_LIST_SEPARATOR`].
///
/// That is the form a `2.0` proxy event's single-valued maps state a field in, where a header
/// or a query parameter the request carried more than once is reported as one comma-separated
/// value. A REST-shaped event — a `1.0` proxy event and a WebSocket api's own — reports the
/// LAST value sent instead ([`last_fields`]). Derived from [`FieldValues`] rather than built
/// beside it, so the single-valued and the multi-valued rendering of one request cannot
/// disagree.
pub fn joined_fields(values: &FieldValues) -> BTreeMap<String, String> {
    values
        .iter()
        .map(|(name, held)| (name.clone(), held.join(FIELD_LIST_SEPARATOR)))
        .collect()
}

/// The value `values` state for the field `name`: its occurrences joined
/// ([`joined_fields`]), or `None` for a field the request carried none of.
pub fn joined_field(values: &FieldValues, name: &str) -> Option<String> {
    values
        .get(name)
        .map(|held| held.join(FIELD_LIST_SEPARATOR))
}

/// `values` with each name against the LAST value the request carried for it.
///
/// That is the form the single-valued maps of a REST-shaped event state a field in — a `1.0`
/// proxy event's `headers` and `queryStringParameters`, and the `headers` of a WebSocket
/// api's own event: a field the request carried more than once is reported as ONE of the
/// values it was actually sent, the last of them, while every occurrence is listed in the
/// `multiValue*` map beside it. A `2.0` event reports the same field JOINED instead
/// ([`joined_fields`]), which is that format's own reading. Derived from [`FieldValues`]
/// rather than built beside it, so the single-valued and the multi-valued rendering of one
/// request cannot disagree about what arrived.
pub fn last_fields(values: &FieldValues) -> BTreeMap<String, String> {
    values
        .iter()
        .map(|(name, held)| {
            (
                name.clone(),
                held.iter().next_back().cloned().unwrap_or_default(),
            )
        })
        .collect()
}

/// The query parameters of a request URI, with EVERY value a repeated name was given, in
/// the order the query carried them.
///
/// The same decoder as [`query_parameters`] reads the grammar, so the two readings cannot
/// disagree about what a pair says; this one keeps the occurrences
/// ([`FieldValues`]) instead of the first value alone, because a proxy event reports a
/// repeated parameter as the list it was sent as.
pub fn query_parameter_values(uri: &str) -> FieldValues {
    let mut parameters: FieldValues = BTreeMap::new();
    let Some(query) = query_of(uri) else {
        return parameters;
    };
    for (name, value) in ::aws_smithy_schema_server::query::parse_form_urlencoded(query.as_bytes())
    {
        parameters.entry(name).or_default().push(value);
    }
    parameters
}

/// The parameter name `source` carries after whichever of `prefixes` it begins with, or
/// `None` when it begins with none of them or names an empty parameter.
///
/// The prefix is compared case-insensitively, because the same member documents one of
/// these parts under two spellings (`stagevariables.` and `$stageVariables.`), while the
/// parameter name itself is carried through as written — a query-string parameter name is
/// case-sensitive, and a header name is matched case-insensitively by the header map.
pub fn parameter_name<'s>(source: &'s str, prefixes: &[&str]) -> Option<&'s str> {
    prefixes
        .iter()
        .filter_map(|prefix| {
            let head = source.get(..prefix.len())?;
            head.eq_ignore_ascii_case(prefix)
                .then(|| &source[prefix.len()..])
        })
        .find(|name| !name.is_empty())
}

/// Whether the request presents a non-empty value for the request part `identity_source`
/// names.
///
/// `Authorizer$IdentitySource` calls each entry "a set of one or more mapping expressions
/// of the specified request parameters", whose parts are "headers, query string
/// parameters, stage variables, and context parameters", and requires each to be "present
/// in the request, not null, and non-empty" — so a value that is only whitespace counts as
/// absent, exactly as a missing one does.
///
/// A CONTEXT parameter answers `true`: the service computes one for every call, so no
/// request can be missing it. (A context key an AUTHORIZER produces — `context.authorizer.`
/// — exists only once one has run, so it cannot be an identity source of the authorizer
/// that produces it; nothing here reads one, and an authorizer configured over one is a
/// configuration this step does not refuse.) Every OTHER spelling — one no part of this
/// request can be read from, and one naming an empty parameter — is NOT satisfied, so an
/// expression a data plane cannot evaluate never passes the precondition it is a
/// precondition of.
pub fn presents_identity_source(
    identity_source: &str,
    header: impl Fn(&str) -> Option<String>,
    query_parameters: &BTreeMap<String, String>,
    stage_variables: &BTreeMap<String, String>,
) -> bool {
    let source = identity_source.trim();
    if let Some(name) = parameter_name(source, HEADER_IDENTITY_SOURCES) {
        return header(name).is_some_and(|value| !value.trim().is_empty());
    }
    if let Some(name) = parameter_name(source, QUERY_IDENTITY_SOURCES) {
        return query_parameters
            .get(name)
            .is_some_and(|value| !value.trim().is_empty());
    }
    if let Some(name) = parameter_name(source, STAGE_VARIABLE_IDENTITY_SOURCES) {
        return stage_variables
            .get(name)
            .is_some_and(|value| !value.trim().is_empty());
    }
    parameter_name(source, CONTEXT_IDENTITY_SOURCES).is_some()
}

/// The VALUE the request carries for the request part `identity_source` names, or `None`
/// when it carries none, carries only whitespace, or the expression names a part no value
/// can be read out of.
///
/// Only the two REQUEST-BOUND forms are read, which is what the member documents for the
/// source a token is extracted from: "For JWT, a single entry that specifies where to
/// extract the JSON Web Token (JWT) from inbound requests. Currently only header-based and
/// query parameter-based selections are supported, for example $request.header.
/// Authorization" (`Authorizer$IdentitySource`). An expression naming anything else names
/// no token, which is the same to the caller as presenting none.
pub fn identity_source_value(
    identity_source: &str,
    header: impl Fn(&str) -> Option<String>,
    query_parameters: &BTreeMap<String, String>,
) -> Option<String> {
    let source = identity_source.trim();
    let value = if let Some(name) = parameter_name(source, HEADER_IDENTITY_SOURCES) {
        header(name)
    } else {
        parameter_name(source, QUERY_IDENTITY_SOURCES)
            .and_then(|name| query_parameters.get(name).cloned())
    }?;
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(test)]
mod tests {
    //! The pure readings this module owns that a wire test cannot vary cheaply: which host
    //! is an `execute-api` endpoint, how a URI is split, and which request satisfies an
    //! identity source. The served behaviour of each data plane is pinned end to end in
    //! `tests/all/websocket_handshake_data_plane.rs` and
    //! `tests/all/http_api_jwt_data_plane.rs`.

    use super::*;

    /// RULE: a path the CLIENT chose is re-addressed only where it stays UNDER the resource's
    /// own reserved endpoint — rooted at `/`, carrying no dot segment, and ending up on a
    /// segment boundary of that endpoint — and every other path is refused by the socket
    /// itself ([`readdressed_within`]).
    #[test]
    fn a_readdressed_path_stays_under_the_resources_own_endpoint() {
        /// The label and id of the resource whose socket re-addresses, and the refusal its
        /// endpoint space answers with: this reading is the same for every label, so one
        /// stands for all of them.
        const LABEL: &str = "execute-api";
        const RESOURCE_ID: &str = "abc1230000";
        const REFUSED: (u16, &str) = (FORBIDDEN_STATUS, FORBIDDEN_MESSAGE);

        // The rows span what the guard generalises over: the paths of a served request (the
        // endpoint itself, a stage, a deeper path, a query string carried on), against every
        // way a path can leave the endpoint — a dot segment in the clear and percent-encoded,
        // at the front and in the middle, and a path that is not rooted at all, which would
        // extend the endpoint's own last label.
        let cases: &[(&str, &str, bool)] = &[
            ("the endpoint itself", "", true),
            ("the root of the resource", "/", true),
            ("a stage of it", "/live", true),
            ("a path within a stage", "/live/orders/42", true),
            ("a path whose segment merely contains a dot", "/live/a.b", true),
            ("a path carrying a dot-dot segment", "/../x", false),
            ("a dot-dot segment deeper in the path", "/live/../../x", false),
            ("a single-dot segment", "/./live", false),
            (
                "a percent-encoded dot-dot segment",
                "/%2e%2e/x",
                false,
            ),
            (
                "a percent-encoded dot-dot segment in upper case",
                "/live/%2E%2E/x",
                false,
            ),
            ("a path that is not rooted, so it extends the id", "evil", false),
        ];

        for (case, within, served) in cases {
            let addressed = readdressed_within(
                Readdressing {
                    label: LABEL,
                    resource_id: RESOURCE_ID,
                    within,
                    query: "",
                },
                REFUSED,
            );
            let prefix = format!("/{LOCAL_ENDPOINT_PREFIX}/{LABEL}/{RESOURCE_ID}");
            match (&addressed, served) {
                (super::super::websocket::endpoint_http::Addressed::At { uri, .. }, true) => {
                    let path = ::http::Uri::try_from(uri.as_str())
                        .map(|rendered| rendered.path().to_string())
                        .unwrap_or_default();
                    assert!(
                        path == prefix || path.starts_with(&format!("{prefix}/")),
                        "case {case:?}: expected a path under {prefix:?}, got {path:?}"
                    );
                }
                (super::super::websocket::endpoint_http::Addressed::Refused(status, _), false) => {
                    assert_eq!(
                        *status, REFUSED.0,
                        "case {case:?}: expected the endpoint space's own refusal"
                    );
                }
                (addressed, served) => panic!(
                    "case {case:?}: expected served={served}, got {addressed:?}"
                ),
            }
        }
    }

    /// RULE: the query string a client sent is carried on unchanged, and cannot move the
    /// request off the resource's endpoint however it is written.
    #[test]
    fn a_readdressed_query_string_is_carried_under_the_same_endpoint() {
        let addressed = readdressed_within(
            Readdressing {
                label: "execute-api",
                resource_id: "abc1230000",
                within: "/live/orders",
                query: "?token=abc&next=/../../x",
            },
            (FORBIDDEN_STATUS, FORBIDDEN_MESSAGE),
        );
        match addressed {
            super::super::websocket::endpoint_http::Addressed::At { uri, .. } => {
                let rendered = ::http::Uri::try_from(uri.as_str()).expect("a rendered target");
                assert_eq!(
                    rendered.path(),
                    "/_aws/execute-api/abc1230000/live/orders",
                    "the query string must not change the path the request is placed on"
                );
                assert_eq!(
                    rendered.query(),
                    Some("token=abc&next=/../../x"),
                    "the query string is carried on as the client sent it"
                );
            }
            addressed => panic!("expected the request placed on the api, got {addressed:?}"),
        }
    }

    #[test]
    fn execute_api_hosts_are_read_and_others_are_not() {
        let cases: &[(&str, Option<&str>)] = &[
            (
                "abc1230000.execute-api.us-east-1.amazonaws.com",
                Some("abc1230000"),
            ),
            (
                "0123456789.execute-api.eu-west-3.amazonaws.com",
                Some("0123456789"),
            ),
            ("a.execute-api.ap-southeast-2.amazonaws.com:443", Some("a")),
            // An endpoint variant: the same endpoint under a FIPS spelling.
            (
                "abc1230000.execute-api-fips.us-gov-west-1.amazonaws.com",
                Some("abc1230000"),
            ),
            (
                "abc1230000.execute-api.cn-north-1.amazonaws.com.cn",
                Some("abc1230000"),
            ),
            // Not an `execute-api` endpoint at all.
            ("abc1230000.execute-apifoo.us-east-1.amazonaws.com", None),
            ("apigateway.us-east-1.amazonaws.com", None),
            ("execute-api.us-east-1.amazonaws.com", None),
            ("127.0.0.1:9297", None),
            ("localhost", None),
            ("sockets.example.com", None),
            ("abc1230000.execute-api", None),
        ];
        for (host, expected) in cases {
            assert_eq!(
                api_id_of_host(host).as_deref(),
                *expected,
                "case {host:?}: expected the api id {expected:?}"
            );
            // A DNS name is case-insensitive (RFC 4343), so the same host written in any
            // case names the same endpoint, and the api id is answered as the store holds
            // it: folded.
            let shouted = host.to_ascii_uppercase();
            assert_eq!(
                api_id_of_host(&shouted).as_deref(),
                *expected,
                "case {shouted:?}: expected the api id {expected:?}, a DNS name being \
                 case-insensitive"
            );
        }
    }

    #[test]
    fn the_connections_path_space_is_another_services() {
        for path in ["/@connections/abc", "/prod/@connections/abc", "/@connections"] {
            assert!(
                addresses_connections(path),
                "case {path:?}: the @connections space belongs to ApiGatewayManagementApi"
            );
        }
        for path in ["/prod", "/prod/connections/abc", "/@connectionsx/abc"] {
            assert!(
                !addresses_connections(path),
                "case {path:?}: expected a stage path, not the @connections space"
            );
        }
    }

    #[test]
    fn a_uri_is_split_into_its_authority_and_path() {
        assert_eq!(authority_of("https://host:9297/prod"), Some("host:9297"));
        assert_eq!(authority_of("/prod"), None);
        assert_eq!(path_of("https://host:9297/prod"), "/prod");
        assert_eq!(path_of("https://host:9297/prod?a=b://c"), "/prod");
        assert_eq!(path_of("https://host:9297"), "/");
        assert_eq!(path_of("/prod/sub"), "/prod/sub");
        assert_eq!(first_segment("/prod/sub"), Some("prod"));
        assert_eq!(first_segment("/"), None);
        assert_eq!(query_of("https://host/prod?token=abc"), Some("token=abc"));
        assert_eq!(query_of("/prod?a=1&b=2"), Some("a=1&b=2"));
        assert_eq!(query_of("/prod"), None);
    }

    #[test]
    fn a_query_string_is_decoded_once_into_its_parameters() {
        let parameters =
            query_parameters("https://host/prod?token=abc&Name=&flag&my%20token=space&padded=+++");
        assert_eq!(parameters.get("token").map(String::as_str), Some("abc"));
        // Present with no value, and present with no `=` at all: both empty.
        assert_eq!(parameters.get("Name").map(String::as_str), Some(""));
        assert_eq!(parameters.get("flag").map(String::as_str), Some(""));
        // A query parameter name is case-sensitive, unlike a header's.
        assert_eq!(parameters.get("name"), None);
        assert_eq!(parameters.get("absent"), None);
        // Decoded as the client wrote it: a percent-encoded name, and a `+`-spelled space.
        assert_eq!(parameters.get("my token").map(String::as_str), Some("space"));
        assert_eq!(parameters.get("padded").map(String::as_str), Some("   "));
        // A repeated name keeps the value a reader meets first.
        assert_eq!(
            query_parameters("/prod?token=first&token=second")
                .get("token")
                .map(String::as_str),
            Some("first")
        );
        assert!(query_parameters("/prod").is_empty());
    }

    /// Each identity-source form, against a request that presents the part it names and a
    /// request that does not. The rule is `Authorizer$IdentitySource`'s: present in the
    /// request, not null and non-empty.
    #[test]
    fn an_identity_source_is_satisfied_only_by_a_non_empty_value() {
        let headers: BTreeMap<&str, &str> = BTreeMap::from([("auth", "t0ken"), ("blank", "   ")]);
        let header = |name: &str| {
            headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| (*value).to_string())
        };
        let query = query_parameters("/prod?token=t0ken&empty=&my%20token=decoded&padded=+");
        let stage_variables = BTreeMap::from([
            ("tenant".to_string(), "acme".to_string()),
            ("blank".to_string(), " ".to_string()),
        ]);

        let cases: &[(&str, &str, bool)] = &[
            // The WebSocket spelling the member documents, and the HTTP one.
            (
                "a header the request carries",
                "route.request.header.Auth",
                true,
            ),
            ("the same header, HTTP spelling", "$request.header.auth", true),
            (
                "a header the request does not carry",
                "route.request.header.Missing",
                false,
            ),
            (
                "a header carrying only whitespace",
                "route.request.header.blank",
                false,
            ),
            (
                "a query parameter the request carries",
                "route.request.querystring.token",
                true,
            ),
            (
                "the same parameter, HTTP spelling",
                "$request.querystring.token",
                true,
            ),
            (
                "a query parameter the request does not carry",
                "route.request.querystring.missing",
                false,
            ),
            (
                "a query parameter with an empty value",
                "route.request.querystring.empty",
                false,
            ),
            (
                "a query parameter whose name the request percent-encoded",
                "route.request.querystring.my token",
                true,
            ),
            (
                "a query parameter whose value decodes to whitespace",
                "route.request.querystring.padded",
                false,
            ),
            ("a stage variable the stage holds", "stagevariables.tenant", true),
            ("the same variable, HTTP spelling", "$stageVariables.tenant", true),
            (
                "a stage variable the stage does not hold",
                "stagevariables.missing",
                false,
            ),
            (
                "a stage variable holding only whitespace",
                "stagevariables.blank",
                false,
            ),
            // Computed by the service for every call, so no request can be missing it.
            ("a context parameter", "context.identity.sourceIp", true),
            ("a context parameter, HTTP spelling", "$context.requestId", true),
            // Nothing in the request can be read for these, so neither is satisfied.
            (
                "a form this data plane does not read",
                "route.request.body.action",
                false,
            ),
            ("a prefix naming no parameter", "route.request.header.", false),
            ("an empty expression", "", false),
            // Surrounding whitespace in the stored expression is not part of the name.
            (
                "the expression with surrounding spaces",
                "  route.request.header.Auth  ",
                true,
            ),
        ];

        for (case, identity_source, expected) in cases {
            assert_eq!(
                presents_identity_source(identity_source, header, &query, &stage_variables),
                *expected,
                "case {case:?}: expected {identity_source:?} to be presented: {expected}"
            );
        }
    }

    /// The VALUE read out of an identity source: the two request-bound forms, trimmed, and
    /// `None` for every part no value can be read from.
    #[test]
    fn an_identity_source_value_is_read_from_the_request_only() {
        let headers: BTreeMap<&str, &str> =
            BTreeMap::from([("authorization", " Bearer t0ken "), ("blank", "   ")]);
        let header = |name: &str| {
            headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| (*value).to_string())
        };
        let query = query_parameters("/prod?access_token=qt0ken&empty=");

        let cases: &[(&str, &str, Option<&str>)] = &[
            (
                "the header the JWT doc names",
                "$request.header.Authorization",
                Some("Bearer t0ken"),
            ),
            (
                "the same header, WebSocket spelling and other case",
                "route.request.header.authorization",
                Some("Bearer t0ken"),
            ),
            (
                "a query parameter",
                "$request.querystring.access_token",
                Some("qt0ken"),
            ),
            ("a header the request does not carry", "$request.header.X", None),
            ("a header carrying only whitespace", "$request.header.blank", None),
            (
                "a query parameter with an empty value",
                "$request.querystring.empty",
                None,
            ),
            ("a stage variable, which names no token", "$stageVariables.t", None),
            ("a context parameter, which names no token", "$context.requestId", None),
            ("an expression of no form at all", "Authorization", None),
            ("an empty expression", "", None),
        ];

        for (case, identity_source, expected) in cases {
            let actual = identity_source_value(identity_source, header, &query);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {identity_source:?} to read {expected:?}, got {actual:?}"
            );
        }
    }

    /// A stage variable reference in an integration's configuration resolves against the
    /// STAGE the request addresses: the documented `${stageVariables.<name>}` form, in every
    /// position a URL carries one, with every other kind of reference carried through as
    /// written and a reference the stage holds no value for resolving to nothing at all.
    #[test]
    fn a_stage_variable_reference_resolves_against_the_stage_that_serves_the_request() {
        let stage_variables: BTreeMap<String, String> = [
            ("backendUrl", "abc1230000.execute-api.eu-west-1.amazonaws.com/prod"),
            ("host", "backend.example"),
            ("path", "items"),
            ("empty", ""),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();

        // (case, the stored configuration, what it resolves to for this stage)
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "no reference at all",
                "https://backend.example/items",
                Some("https://backend.example/items"),
            ),
            (
                "the whole host and path, the documented HTTP-proxy use case",
                "https://${stageVariables.backendUrl}",
                Some("https://abc1230000.execute-api.eu-west-1.amazonaws.com/prod"),
            ),
            (
                "a reference followed by more path",
                "https://${stageVariables.host}/items/{id}",
                Some("https://backend.example/items/{id}"),
            ),
            (
                "two references in one URL",
                "https://${stageVariables.host}/${stageVariables.path}",
                Some("https://backend.example/items"),
            ),
            (
                "the lower-case spelling of the prefix, which is not the documented one",
                "https://${stagevariables.host}/items",
                Some("https://${stagevariables.host}/items"),
            ),
            (
                "a variable whose value is empty",
                "https://${stageVariables.empty}/items",
                Some("https:///items"),
            ),
            (
                "a reference the stage holds no variable for",
                "https://${stageVariables.absent}/items",
                None,
            ),
            (
                "a reference of another kind, carried through as written",
                "https://backend.example/${request.path.id}",
                Some("https://backend.example/${request.path.id}"),
            ),
            (
                "an unterminated reference, which is text",
                "https://backend.example/${stageVariables.host",
                Some("https://backend.example/${stageVariables.host"),
            ),
            (
                "the prefix naming no variable",
                "https://${stageVariables.}/items",
                Some("https://${stageVariables.}/items"),
            ),
            ("the empty configuration", "", Some("")),
        ];

        for (case, template, expected) in rows {
            let resolved = resolve_stage_variables(template, &stage_variables);
            assert_eq!(
                resolved.as_deref(),
                *expected,
                "case {case:?}: expected {template:?} to resolve to {expected:?}, got \
                 {resolved:?}"
            );
        }

        // The BOUND, over the two ways a result can grow: a long value, and many
        // references to it. Both are capped by the member's own documented length, so a
        // template that would resolve past it resolves to nothing at all — whatever the
        // stage's values are and however many references it carries.
        let limit = crate::state::INTEGRATION_URI_LEN.1;
        let long: BTreeMap<String, String> = [("big".to_string(), "x".repeat(limit))]
            .into_iter()
            .collect();
        let rows: Vec<(&str, String, bool)> = vec![
            (
                "one reference whose value fills the bound exactly",
                "${stageVariables.big}".to_string(),
                true,
            ),
            (
                "the same value with one character of text beside it",
                "/${stageVariables.big}".to_string(),
                false,
            ),
            (
                "two references to a value that fits once",
                "${stageVariables.big}${stageVariables.big}".to_string(),
                false,
            ),
            (
                "a hundred references to it",
                "${stageVariables.big}".repeat(100),
                false,
            ),
        ];
        for (case, template, resolves) in rows {
            let resolved = resolve_stage_variables(&template, &long);
            assert_eq!(
                resolved.is_some(),
                resolves,
                "case {case:?}: expected resolves={resolves}, got a result of {:?} characters",
                resolved.map(|value| value.chars().count())
            );
        }
    }

    /// RULE: a `{<name>}` reference in an integration's URI resolves to the value the
    /// matched route captured for that path parameter, and anything else in braces is
    /// carried through as written.
    #[test]
    fn a_path_variable_reference_takes_the_requests_own_path_value() {
        let parameters: BTreeMap<String, String> = [
            ("id".to_string(), "77".to_string()),
            ("tenant".to_string(), "acme".to_string()),
            ("proxy".to_string(), "a/b".to_string()),
            ("empty".to_string(), String::new()),
        ]
        .into_iter()
        .collect();
        // The rows span what the rule generalises over: how many references the URI carries,
        // where they sit, the greedy remainder, a value that is empty, a name the route
        // captured nothing for, the stage-variable spelling, an unterminated brace and a URI
        // carrying no reference at all.
        let cases: [(&str, &str, &str); 11] = [
            (
                "one reference at the end of the path",
                "http://backend/pets/{id}",
                "http://backend/pets/77",
            ),
            (
                "one reference in the middle of the path",
                "http://backend/pets/{id}/owner",
                "http://backend/pets/77/owner",
            ),
            (
                "two references",
                "http://backend/{tenant}/pets/{id}",
                "http://backend/acme/pets/77",
            ),
            (
                "the same reference twice",
                "http://backend/{id}/{id}",
                "http://backend/77/77",
            ),
            (
                "the greedy remainder, whose value carries a separator",
                "http://backend/files/{proxy}",
                "http://backend/files/a/b",
            ),
            (
                "a parameter whose captured value is empty",
                "http://backend/pets/{empty}",
                "http://backend/pets/",
            ),
            (
                "a name the route captured nothing for",
                "http://backend/pets/{unknown}",
                "http://backend/pets/{unknown}",
            ),
            (
                "the stage-variable spelling, which is not this reference",
                "http://${stageVariables.host}/pets/{id}",
                "http://${stageVariables.host}/pets/77",
            ),
            (
                "an unterminated brace",
                "http://backend/pets/{id",
                "http://backend/pets/{id",
            ),
            (
                "an empty reference",
                "http://backend/pets/{}",
                "http://backend/pets/{}",
            ),
            (
                "a URI carrying no reference at all",
                "arn:aws:apigateway:us-east-1:lambda:path/2015-03-31/functions/f/invocations",
                "arn:aws:apigateway:us-east-1:lambda:path/2015-03-31/functions/f/invocations",
            ),
        ];
        for (case, template, expected) in cases {
            let resolved = resolve_path_variables(template, &parameters);
            assert_eq!(
                resolved.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {resolved:?}"
            );
        }

        // BOUNDED: the result is held to the member's own length however long the captured
        // value is, so a caller's path cannot drive the expansion past it.
        let limit = crate::state::INTEGRATION_URI_LEN.1;
        let long: BTreeMap<String, String> = [("big".to_string(), "x".repeat(limit))]
            .into_iter()
            .collect();
        for (case, template, resolves) in [
            ("one reference whose value fills the bound exactly", "{big}".to_string(), true),
            ("the same value with one character beside it", "/{big}".to_string(), false),
            ("two references to a value that fits once", "{big}{big}".to_string(), false),
        ] {
            let resolved = resolve_path_variables(&template, &long);
            assert_eq!(
                resolved.is_some(),
                resolves,
                "case {case:?}: expected resolves={resolves}, got a result of {:?} characters",
                resolved.map(|value| value.chars().count())
            );
        }
    }
}
