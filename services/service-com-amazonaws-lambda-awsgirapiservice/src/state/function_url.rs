// SPDX-License-Identifier: CC0-1.0

//! How a request ADDRESSES a function URL, which stored configuration it names, and which
//! address this service ANNOUNCES for one.
//!
//! `CreateFunctionUrlConfig` hands out "a dedicated HTTP(S) endpoint that you can use to
//! invoke your function", whose documented form [`super::function_url`] mints:
//! `https://<url-id>.lambda-url.<region>.on.aws/`. The first label of that host names no
//! service, so the emulator's front door resolves no target from it and the request would
//! be answered `UnknownService` — for an address this service itself told the caller to
//! use. This module is the one reading of that addressing: it answers which function URL a
//! request names, out of the SAME records `CreateFunctionUrlConfig` persisted, so the URL
//! this service mints and the request it claims back cannot disagree. It is also where the
//! announced address is chosen ([`announced_function_url`]), so a caller is never handed an
//! address no addressing here resolves.
//!
//! THREE addressings resolve, for the reason the shared data-plane reading states
//! ([`service_common::data_plane_addressing`]): a client on the machine this emulator runs on
//! resolves no host AWS serves, and it resolves no name this process invents either, so what
//! this service ANNOUNCES is an address it is reached at — a `host:port` the core bound —
//! carrying in the PATH the url id it then cannot carry in the host
//! ([`announced_function_url`]).
//!
//! * HOST-STYLE, the addressing `FunctionUrlConfig$FunctionUrl` documents: the host's first
//!   label is the url id and the whole path is the request path. It is read FIRST, because
//!   such a host identifies one function URL and nothing else — a client that resolves AWS's
//!   own hosts, and a consumer handed the documented form, address a URL this way.
//! * LOCAL-ENDPOINT style, behind the reserved
//!   [`service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE`] segment, read on
//!   every other host because the marker is explicit: `/_aws/lambda-url/<url-id>/<path>`, and
//!   the endpoint HOST spelling `/_aws/<url-id>.lambda-url.<region>.on.aws/<path>`. It is the
//!   addressing this service announces, so the announced value followed verbatim resolves
//!   here.
//! * PATH-STYLE: the url id is the FIRST PATH SEGMENT and the request path is what follows
//!   it, read only on a host that names NO service (the emulator's own endpoint) or names
//!   THIS one, so a first segment that happens to equal a url id cannot take a request away
//!   from the service whose endpoint the host names.
//!
//! Every one of them resolves only to a configuration this store HOLDS, which is what keeps
//! exactly one service claiming a request: a host or a segment this store knows no function
//! URL for is claimed by nobody here.

use super::*;

/// The label every function URL host carries after its url id, as
/// [`super::function_url`] spells it: `<url-id>.lambda-url.<region>.on.aws`.
pub const FUNCTION_URL_LABEL: &str = FUNCTION_URL_HOST_SUFFIX;

/// The domain AWS serves a function URL host in, after the region label — the zone
/// [`function_url_endpoint_host`] spells. What this emulator ANNOUNCES names an address it is
/// reached at instead ([`announced_function_url`]), because a name in this one resolves
/// nowhere near this process.
const FUNCTION_URL_DOMAIN: &str = "on.aws";

/// The ceiling the model puts on `FunctionUrl`
/// (`smithy_query(query="shape", shape="FunctionUrl")`: `@length(min: 40, max: 100)`), which
/// is what every announced endpoint has to fit inside — see [`announced_function_url`].
const FUNCTION_URL_MAX_LEN: usize = 100;

/// What a request ADDRESSES, read from the two parts of it that carry an address.
///
/// Both are passed in rather than a whole request, because the framework hands
/// `Service::can_handle` the request's PARTS and the serving seams a runtime-API request:
/// each has these two things and no common type. Which of the two carries the address the
/// request was SENT TO is the shared data-plane reading's question, not this module's
/// ([`service_common::data_plane_addressing::addressed_authority`]: the authority of an
/// absolute-form request target when the request carries one, the `Host` header otherwise),
/// so every plane reads an address the same way — and a request another service RELAYED here
/// resolves to the function URL that relay addressed rather than to the host its own client
/// named.
#[derive(Debug, Clone)]
pub struct AddressedFunctionUrl<'r> {
    /// The host the request is addressed to, when it names one.
    pub host: Option<String>,
    /// The request's path.
    pub path: &'r str,
}

impl<'r> AddressedFunctionUrl<'r> {
    /// The reading of the request parts `Service::can_handle` is handed.
    #[must_use]
    pub fn of_parts(parts: &'r ::smithy_server_runtime::http::request::Parts) -> Self {
        Self {
            host: ::service_common::data_plane_addressing::addressed_authority_of(
                parts
                    .uri
                    .authority()
                    .map(::smithy_server_runtime::http::uri::Authority::as_str),
                parts
                    .headers
                    .get("host")
                    .and_then(|host| host.to_str().ok()),
            )
            .map(str::to_string),
            path: parts.uri.path(),
        }
    }

    /// The reading of the runtime-API request the serving seams are handed, which carries
    /// its URI as a string — the absolute form of which carries the authority instead of a
    /// `Host` header, which is the case the shared reading answers.
    #[must_use]
    pub fn of_request(req: &'r ::aws_smithy_runtime_api::http::Request) -> Self {
        Self {
            host: ::service_common::data_plane_addressing::addressed_authority(
                req.uri(),
                req.headers().get("host"),
            )
            .map(str::to_string),
            path: ::service_common::request_path(req.uri()),
        }
    }
}

/// The url id and the region of `host` when `host` is a function URL endpoint this service
/// PUBLISHES, or `None` when it is not one.
///
/// The shape is the one [`function_url_endpoint_host`] mints —
/// `<url-id>.lambda-url.<region>.<zone>` — so a first label, then the
/// [`FUNCTION_URL_LABEL`], then a non-empty region label, then one of the zones this service
/// publishes a function URL in ([`published_in_zone`]). Any userinfo and port are stripped
/// first, because a `Host` header may carry them.
///
/// The ZONE is checked rather than left open: this reading decides, off the HOST ALONE and
/// before any store is touched, that a request is this plane's ([`named_endpoint`]), so a zone
/// this service never announces in must not resolve here — a host under another AWS service's
/// zone is that service's, and a name of an operator's own is read against the records this
/// store HOLDS instead ([`published_function_url`]).
#[must_use]
pub fn function_url_host_parts(host: &str) -> Option<(&str, &str)> {
    let host = ::service_common::data_plane_addressing::host_only(host);
    let (url_id, rest) = host.split_once('.')?;
    if url_id.is_empty() {
        return None;
    }
    let (label, rest) = rest.split_once('.')?;
    if label != FUNCTION_URL_LABEL {
        return None;
    }
    let (region, zone) = rest.split_once('.')?;
    (!region.is_empty() && published_in_zone(zone)).then_some((url_id, region))
}

/// Whether `zone` is a zone a function URL endpoint host this service answers for sits in: the
/// domain AWS serves them in ([`FUNCTION_URL_DOMAIN`], the form [`super::function_url`] mints
/// for a client that resolves AWS's own hosts) and the LOOPBACK zone, the one zone whose names
/// a resolver on the machine this emulator runs on answers with the interface the core bound —
/// between them, every zone such a host can lead back to this process in.
///
/// The loopback reading is the workspace's own
/// (`service_common::data_plane_addressing::names_the_loopback_interface`, which covers
/// `localhost` and the names RFC 6761 reserves under it), so this plane and the shared
/// addressing cannot drift on which names lead back to this process.
fn published_in_zone(zone: &str) -> bool {
    zone.eq_ignore_ascii_case(FUNCTION_URL_DOMAIN)
        || ::service_common::data_plane_addressing::names_the_loopback_interface(zone)
}

/// The url id of `host` when `host` is a function URL endpoint this service publishes; see
/// [`function_url_host_parts`].
#[must_use]
pub fn function_url_id_of_host(host: &str) -> Option<&str> {
    function_url_host_parts(host).map(|(url_id, _region)| url_id)
}

/// The function URL ENDPOINT HOST of `url_id` in `region`, as AWS documents the form:
/// `<url-id>.lambda-url.<region>.on.aws`.
///
/// The ONE composer of that host — [`super::function_url`] builds the documented URL from
/// it, [`function_url_host_parts`] reads it back, and the data plane reports it as the
/// event's `requestContext.domainName` for a request that arrived on it — so the host this
/// service mints, the host it claims and the host it tells a handler about cannot drift.
#[must_use]
pub fn function_url_endpoint_host(region: &str, url_id: &str) -> String {
    format!("{url_id}.{FUNCTION_URL_LABEL}.{region}.{FUNCTION_URL_DOMAIN}")
}

/// The `FunctionUrl` this service ANNOUNCES for the function URL `url_id`, resolved once
/// when the URL is created and stored on its [`FunctionUrlConfigRecord`], so every later
/// read of the same function URL reports the same endpoint.
///
/// The member exists for a client to FETCH — "the HTTP URL endpoint for your function", "a
/// dedicated HTTP(S) endpoint that you can use to invoke your function" — so the value has to
/// be an address a client of THIS process can dial and reach this function URL at:
///
/// * the AUTHORITY is one this emulator is reached at: the `host:port` of a socket the core
///   bound, written as the core reports it. A NAME is announced only where this emulator is
///   reached at one, never composed for a resource: a name this process invents under a zone —
///   `<url-id>.lambda-url.<region>.<zone>`, whatever zone — is a name no resolver on the
///   machine this emulator runs on maps back to it, so an address carrying one is refused
///   before a request is sent, however faithfully it is shaped;
/// * the IDENTITY of the function URL therefore travels in the PATH, behind the reserved
///   marker that names a data plane on an address this emulator serves its whole surface at
///   (`service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE`, then this plane's
///   label and the url id): `https://<host:port>/_aws/lambda-url/<url-id>/`. That is the
///   addressing the module doc above states and this plane claims, so the announced value
///   followed verbatim resolves to this one configuration — and the path WITHIN the URL is
///   what a consumer appends to it.
///
/// WHICH address this emulator is reached at follows the addressings the module doc above
/// states, in the same order the API Gateway V2 plane announces an api's endpoint in:
///
/// * `endpoint`, the `host:port` of the LISTENER opened for this URL
///   ([`super::function_url_endpoint`]), when this engine vends one: that port answers for
///   this one function URL, and it is where an answer this URL delivers LIVE is written from;
/// * a request that addressed the EMULATOR'S OWN endpoint
///   ([`::service_common::data_plane_addressing::reached_emulator_endpoint`]) comes from a
///   client that resolves nothing else, so the URL is announced on that same endpoint, which
///   this plane claims behind the reserved marker;
/// * a URL created through any other request on an emulator that IS served on a port
///   ([`::service_common::data_plane_addressing::served_endpoint_authority`]) is announced
///   on that port, the one address this process answers on, so a URL minted by an
///   in-process call of another service announces an address its caller can reach too;
/// * a request that addressed one of AWS's own hosts on an emulator served on no port at
///   all comes from a client that resolves them, and this process answers at no address of
///   its own, so the URL is announced as [`super::function_url()`] mints it — the form
///   `FunctionUrlConfig$FunctionUrl` documents, in the zone AWS serves.
///
/// Every announced form stays inside the model's 40..100 `FunctionUrl` length constraint. The
/// marked path and the 32-character url id are 50 characters of it on their own, so the
/// announced value clears the floor whatever address it sits on — a bare `host:port` would
/// not, which is the second reason the identity travels in the path — and an address long
/// enough to pass [`FUNCTION_URL_MAX_LEN`] (an operator's own endpoint name can be) is
/// announced as [`super::function_url()`] mints it rather than answering a value the member's
/// own constraint refuses.
///
/// The scheme is `https` in every form rather than the one the endpoint base carries,
/// because a function URL IS an HTTPS endpoint — `CreateFunctionUrlConfig` hands out "a
/// dedicated HTTP(S) endpoint" and every listener of this process presents the core's
/// certificate, so the scheme is the resource's and not the request's.
#[must_use]
pub fn announced_function_url(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    url_id: &str,
    endpoint: Option<&str>,
) -> String {
    let addressed = AddressedFunctionUrl::of_parts(ctx.parts());
    let served = endpoint
        .map(str::to_string)
        .or_else(|| {
            ::service_common::data_plane_addressing::reached_emulator_endpoint(
                "",
                addressed.host.as_deref(),
            )
        })
        .or_else(|| {
            ::service_common::data_plane_addressing::served_endpoint_authority(
                ctx.endpoint().as_str(),
            )
        });
    served
        .map(|authority| local_endpoint_url(&authority, url_id))
        .filter(|announced| announced.len() <= FUNCTION_URL_MAX_LEN)
        .unwrap_or_else(|| function_url(region, url_id))
}

/// `https://<authority>/_aws/lambda-url/<url-id>/` — the function URL `url_id` as it is
/// announced on an address this emulator is reached at ([`announced_function_url`]).
///
/// The ONE composer of that value, and [`local_endpoint_path`] reads it back: the marker, the
/// plane label and the url id are spelled once, so the address this service hands a caller and
/// the address it claims a request at cannot disagree.
fn local_endpoint_url(authority: &str, url_id: &str) -> String {
    format!(
        "https://{authority}/{namespace}/{FUNCTION_URL_LABEL}/{url_id}/",
        namespace = ::service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE
    )
}

/// What a request ADDRESSES, read from the address ALONE: which function URL it names and
/// the path within it.
///
/// Pure, so the cheap half of the claim happens before any store guard is taken: a request
/// that addresses no function URL at all — every control-plane call, and every other
/// service's traffic — is answered `None` here and never reaches
/// [`held_function_url`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddressedUrl<'r> {
    /// The url id the address names.
    pub url_id: &'r str,
    /// The path within the URL.
    pub request_path: &'r str,
    /// The region the address names, for the addressings that carry one.
    pub region: Option<&'r str>,
}

/// The function URL `addressed` names, read from the address alone, or `None` when it names
/// none.
#[must_use]
pub fn addressed_url<'r>(
    addressed: &'r AddressedFunctionUrl<'r>,
) -> Option<AddressedUrl<'r>> {
    if let Some(named) = named_endpoint(addressed) {
        return Some(named);
    }
    // PATH-STYLE, on the emulator's own endpoint or on this service's own host only: any
    // other host is another service's, and whatever its path carries is that service's to
    // answer.
    if names_control_plane(addressed.path) {
        return None;
    }
    let names_other_service = addressed
        .host
        .as_deref()
        .and_then(::service_common::data_plane_addressing::service_named_by_host)
        .is_some_and(|service| service != crate::ROUTE_KEY);
    if names_other_service {
        return None;
    }
    let (url_id, request_path) = split_first_segment(addressed.path)?;
    named(url_id, request_path, None)
}

/// The function URL `addressed` names by one of the two addressings that name THIS plane and
/// nothing else, or `None` when it names neither.
///
/// The two are the ones a caller cannot write by accident: the endpoint HOST
/// `FunctionUrlConfig$FunctionUrl` documents, whose shape is this plane's own, and the
/// reserved local-endpoint path, whose marker and plane label are explicit. Both name this
/// plane whatever this store HOLDS, which is what lets the plane answer for an address of
/// its own that no configuration sits behind — a URL whose configuration was deleted is
/// still an address of this service, and what a caller reading it is told is this service's
/// to say.
///
/// PATH-STYLE is deliberately not one of them: its first segment is a url id only because
/// this store holds one under it, so reading it for an id this store does not hold would
/// claim every one-segment path on the emulator's own endpoint.
#[must_use]
pub fn named_endpoint<'r>(
    addressed: &'r AddressedFunctionUrl<'r>,
) -> Option<AddressedUrl<'r>> {
    // The endpoint HOST decides FIRST, whatever the path spells: such a host names ONE
    // function URL and names this service's control plane for nothing, so every path on it is
    // a path WITHIN that URL — one spelled like a control-plane call of this service, like the
    // local-endpoint addressing of another URL or like another service's object alike. It is
    // the same reading [`published_function_url`] applies to an authority a URL was published
    // on.
    if let Some((url_id, region)) = addressed
        .host
        .as_deref()
        .and_then(function_url_host_parts)
    {
        return named(url_id, addressed.path, Some(region));
    }
    // On every OTHER host, this service's own CONTROL-plane path space is never a function
    // URL's: a request whose first segment is one of `crate::ROUTE_PATH_SEGMENTS` is a
    // control-plane call, and claiming it here would take `/2015-03-31/functions` away from
    // the operations that serve it.
    if names_control_plane(addressed.path) {
        return None;
    }
    // LOCAL-ENDPOINT style, whose marker is unambiguous on every other host.
    if let Some((url_id, request_path, region)) = local_endpoint_path(addressed.path) {
        return named(url_id, request_path, region);
    }
    None
}

/// Whether `path` is in this service's own control-plane path space.
fn names_control_plane(path: &str) -> bool {
    first_segment(path).is_some_and(|first| crate::ROUTE_PATH_SEGMENTS.contains(&first))
}

/// One addressing, once its url id is known to be non-empty — an empty first label names no
/// function URL.
fn named<'r>(
    url_id: &'r str,
    request_path: &'r str,
    region: Option<&'r str>,
) -> Option<AddressedUrl<'r>> {
    (!url_id.is_empty()).then_some(AddressedUrl {
        url_id,
        request_path,
        region,
    })
}

/// The function URL a request names: the configuration it resolved, the function and
/// qualifier that configuration is attached to, and the path WITHIN the URL.
#[derive(Debug, Clone)]
pub struct FunctionUrlTarget {
    /// The url id the request addressed, which is the configuration's own.
    pub url_id: String,
    /// The bare name of the function the URL is attached to.
    pub function_name: String,
    /// The qualifier the URL was created on: [`VERSION_LATEST`] for the unpublished
    /// version, or an alias name.
    pub qualifier: String,
    /// The ARN of the function AT that qualifier — the unqualified function ARN for a URL on
    /// the unpublished version and the `:<qualifier>`-suffixed one otherwise
    /// ([`FunctionRecord::versioned_arn`]), read off the record that HOLDS the URL.
    ///
    /// It is the resource an invocation through this endpoint is authorized on, and the ARN a
    /// permission granted on that qualifier names, so it is carried here rather than rebuilt
    /// from the address: a client reaching the emulator's own endpoint names no Region at all,
    /// while the function it reaches has one.
    pub resource_arn: String,
    /// The `AuthType` the URL enforces, as stored.
    pub auth_type: String,
    /// The `InvokeMode` the URL SERVES IN, which is the one configured on it or the
    /// documented default when none ever was
    /// ([`FunctionUrlConfigRecord::served_invoke_mode`]).
    pub invoke_mode: String,
    /// The `Cors` settings the URL was configured with, as stored, and absent when it was
    /// configured with none — which is what decides whether this endpoint answers a
    /// browser's preflight itself or hands it to the function
    /// ([`crate::service::function_url`]).
    pub cors: Option<Cors>,
    /// The path within the URL, which is the `rawPath` of the request the handler is given.
    pub request_path: String,
    /// The region the ADDRESS named, for the addressings that carry one.
    pub addressed_region: Option<String>,
    /// The HOST of the address this URL was PUBLISHED at ([`announced_function_url`], as
    /// stored on the configuration): the NAME a client was handed, carrying no port — which
    /// is what the handler is told about in the event's `requestContext.domainName`
    /// ([`announced_host`]).
    pub announced_host: String,
    /// The AUTHORITY of the address this URL was published at ([`announced_authority`]): the
    /// host together with the port a client has to dial, which is what a request addressed
    /// at this endpoint states as its `Host` and so what the handler is told about in the
    /// event's `headers.host`.
    pub announced_authority: String,
}

/// The function URL PUBLISHED at the authority `addressed` names, or `None` when no
/// configuration this store holds was published there.
///
/// This is the addressing a CONSUMER of a published endpoint uses: it was handed the URL and
/// carries its AUTHORITY, supplying a request path of its own — a CloudFront
/// `Origin$DomainName`, an integration's host, an operator's `curl`. The address it names is
/// one address one function URL was published at, so the whole request path is the path within
/// that URL.
///
/// TWO authorities of one configuration resolve, and both are read off the record this store
/// HOLDS rather than off the host's shape: the `endpoint_authority` of the listener opened for
/// it ([`super::function_url_endpoint`]) — the socket a client dialled by address — and the
/// authority of the value it was ANNOUNCED at, for an announced value that IDENTIFIES the URL
/// by its authority alone ([`identifying_announced_authority`]). The announced name resolves
/// here as well as by its own shape ([`function_url_host_parts`]) because this reading is what
/// carries a name in a zone that shape does not admit: an operator's own endpoint name, which
/// this store knows only because it announced it. The emulator's shared endpoint is nobody's
/// function URL, so no request arriving at the front door is claimed here.
#[must_use]
pub fn published_function_url<'r>(
    store: &ComAmazonawsLambdaAwsgirapiserviceState,
    addressed: &'r AddressedFunctionUrl<'r>,
) -> Option<FunctionUrlTarget> {
    let host = addressed.host.as_deref()?;
    let authority = host.rsplit('@').next().unwrap_or(host).to_ascii_lowercase();
    store.functions.values().find_map(|function| {
        function
            .url_configs
            .iter()
            .find(|(_, config)| {
                config
                    .endpoint_authority
                    .as_ref()
                    .is_some_and(|published| published.eq_ignore_ascii_case(&authority))
                    || identifying_announced_authority(
                        &config.url,
                        &function.region,
                        &config.url_id,
                    )
                    .is_some_and(|published| published.eq_ignore_ascii_case(&authority))
            })
            .map(|(qualifier, config)| {
                target_of_record(function, qualifier, config, addressed.path, None)
            })
    })
}

/// The authority of `url` when that announced value identifies the function URL by its
/// authority ALONE: the case where the value's path is the endpoint's own root, which is the
/// address a consumer carrying only an authority dials.
///
/// `None` for an announced value that names the url id in its PATH
/// ([`announced_function_url`], which is how a URL is announced on an address this emulator is
/// reached at): such an authority may be the emulator's own shared endpoint, which is nobody's
/// function URL and serves this service's whole control plane, so a request there is resolved
/// by the PATH it carries ([`named_endpoint`]) and never by the authority alone.
fn identifying_announced_authority(url: &str, region: &str, url_id: &str) -> Option<String> {
    (announced_base_path(url) == "/").then(|| announced_authority(url, region, url_id))
}

/// The path an announced value carries below its authority, and `/` — the path an endpoint's
/// own root is addressed by — for a value that carries none at all.
fn announced_base_path(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_scheme, rest)| rest);
    match rest.find('/') {
        Some(at) => &rest[at..],
        None => "/",
    }
}

/// The stored function URL `addressed` names, or `None` when this store holds none under
/// that id.
///
/// Read out of the stored [`FunctionUrlConfigRecord`]s themselves, so nothing is claimed
/// that this service cannot answer about.
#[must_use]
pub fn held_function_url(
    store: &ComAmazonawsLambdaAwsgirapiserviceState,
    addressed: &AddressedUrl<'_>,
) -> Option<FunctionUrlTarget> {
    store.functions.values().find_map(|function| {
        function
            .url_configs
            .iter()
            .find(|(_, config)| config.url_id == addressed.url_id)
            .map(|(qualifier, config)| {
                target_of_record(
                    function,
                    qualifier,
                    config,
                    addressed.request_path,
                    addressed.region,
                )
            })
    })
}

/// The target one stored configuration is, for a request that carried `request_path` and —
/// for the addressings that carry one — named `region`. The ONE place a
/// [`FunctionUrlTarget`] is built, so every addressing resolves the same facts about the same
/// configuration.
fn target_of_record(
    function: &FunctionRecord,
    qualifier: &str,
    config: &FunctionUrlConfigRecord,
    request_path: &str,
    region: Option<&str>,
) -> FunctionUrlTarget {
    FunctionUrlTarget {
        url_id: config.url_id.clone(),
        function_name: function.config.name.clone(),
        qualifier: qualifier.to_string(),
        resource_arn: function.versioned_arn(qualifier),
        auth_type: config.auth_type.clone(),
        invoke_mode: config.served_invoke_mode(),
        cors: config.cors.clone(),
        request_path: normalized_path(request_path),
        addressed_region: region.map(str::to_string),
        announced_host: announced_host(&config.url, &function.region, &config.url_id),
        announced_authority: announced_authority(&config.url, &function.region, &config.url_id),
    }
}

/// The AUTHORITY of an announced function URL: the address a client DIALS — the host
/// together with the port, when the published address names one — or, for a stored value
/// carrying no address at all, the documented endpoint host of that url id.
///
/// `Host` names the endpoint a request was ADDRESSED at, which is the authority of the URL a
/// client was handed: a client that dials the announced `FunctionUrl` states that authority,
/// port included, and a service that fronts this endpoint addresses it by the same authority
/// (an API Gateway `HTTP_PROXY` integration's `uri`, an EventBridge api destination's
/// `InvocationEndpoint`). So the value the handler reads under `headers.host` is that
/// authority, whichever of this endpoint's addressings the request arrived by — and on
/// AWS's own published form, whose authority is a bare host, it is exactly
/// [`announced_host`]. The NAME alone, which carries no port, is what the event reports as
/// `requestContext.domainName`.
fn announced_authority(url: &str, region: &str, url_id: &str) -> String {
    // The one reading of an absolute URL's authority — the scheme, the path, the query and
    // the fragment all removed (`service_common::data_plane_addressing`, which resolves the
    // same question for the request a plane answers) — and then the userinfo a `Host` does
    // not carry, which is what the `host_only` reading of a host drops beside its port.
    ::service_common::data_plane_addressing::addressed_authority(url, None)
        .map(|authority| authority.rsplit('@').next().unwrap_or(authority))
        .filter(|authority| !authority.is_empty())
        .map_or_else(
            || function_url_endpoint_host(region, url_id),
            str::to_string,
        )
}

/// The HOST of an announced function URL: the NAME of the address the configuration holds,
/// carrying neither userinfo nor port, or — for a stored value carrying no address at all —
/// the documented endpoint host of that url id, so a handler is never told about something
/// that is not an endpoint.
///
/// The name ALONE, without the port: what the event reports under
/// `requestContext.domainName` is the DOMAIN NAME of the endpoint
/// `FunctionUrlConfig$FunctionUrl` announced as "the HTTP URL endpoint for your function",
/// and a domain name is a name — which is why AWS's own announced value
/// (`<url-id>.lambda-url.<region>.on.aws`) carries no port and why the port of the hop the
/// front door terminated is stated on its own (`crate::service::function_url::event`'s
/// `x-forwarded-port`). The ADDRESS a client dials — the name together with the port this
/// emulator answers it on — is [`announced_authority`], which is what a request states as
/// its `Host`.
fn announced_host(url: &str, region: &str, url_id: &str) -> String {
    url.split_once("://")
        .map(|(_scheme, rest)| rest.split('/').next().unwrap_or(rest))
        .map(::service_common::data_plane_addressing::host_only)
        .filter(|host| !host.is_empty())
        .map_or_else(
            || function_url_endpoint_host(region, url_id),
            str::to_string,
        )
}

/// The path a request names WITHIN the URL: the one it carried, and `/` for a request that
/// carried none at all — the path a function URL's own root is addressed by.
fn normalized_path(path: &str) -> String {
    if path.is_empty() {
        return "/".to_string();
    }
    path.to_string()
}

/// The url id, request path and region of a request that names the endpoint INSIDE ITS
/// PATH, behind the reserved namespace marker, or `None` for a path carrying no marker.
///
/// Both spellings of the endpoint behind the marker resolve — the endpoint LABEL followed by
/// the url id (`/_aws/lambda-url/<url-id>/…`) and the endpoint HOST itself
/// (`/_aws/<url-id>.lambda-url.<region>.on.aws/…`) — because what a rewriter has to carry
/// across is the host, and those are the two ways to write it. Only the second carries the
/// region.
fn local_endpoint_path(path: &str) -> Option<(&str, &str, Option<&str>)> {
    let (marker, rest) = split_first_segment(path)?;
    if marker != ::service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE {
        return None;
    }
    let (endpoint, rest) = split_first_segment(rest)?;
    if let Some((url_id, region)) = function_url_host_parts(endpoint) {
        return Some((url_id, rest, Some(region)));
    }
    (endpoint == FUNCTION_URL_LABEL)
        .then(|| split_first_segment(rest))
        .flatten()
        .map(|(url_id, rest)| (url_id, rest, None))
}

/// The first path segment and the path that follows it, with the leading `/` kept on the
/// remainder so it stays a path, through the shared data-plane reading.
fn split_first_segment(path: &str) -> Option<(&str, &str)> {
    ::service_common::data_plane_addressing::first_segment(path)
}

/// The first path segment alone, for the control-plane path-space test.
fn first_segment(path: &str) -> Option<&str> {
    split_first_segment(path).map(|(first, _)| first)
}

/// The `NextMarker` a `ListFunctionUrlConfigs` page hands back once entries remain after
/// it: the position it ended on, carried inside a token this store MINTED for it.
///
/// `NextMarker` is "The pagination token that's included if more results are available"
/// (`smithy_query(query="shape", shape="ListFunctionUrlConfigsResponse")`), so what it
/// names is a place in the listing and nothing else. It is therefore not any of the
/// identifiers this API addresses a resource by — least of all the qualifier the entry
/// sits on, which a caller would read as naming a function version or an alias — and a
/// caller cannot act on it except by handing it back.
///
/// The position travels inside the token behind an authenticator over it
/// ([`PageTokenKey`]), so the only values this listing continues from are the ones it
/// issued, and the token is spelled the way every paginated listing of this service spells
/// one (`super::page_marker`).
#[must_use]
pub fn function_url_marker(key: &PageTokenKey, qualifier: &str) -> String {
    super::minted_marker(key, qualifier)
}

/// The position `marker` names, or `None` for any value this store did not mint — a value
/// of the wrong spelling, and one whose authenticator does not match the position it
/// travels with.
///
/// A listing refuses a value this answers `None` for with the one sentence this service
/// words for a marker it did not issue (`super::INVALID_MARKER_MESSAGE`).
#[must_use]
pub fn function_url_marker_cursor(key: &PageTokenKey, marker: &str) -> Option<String> {
    super::marker_cursor(key, marker)
}

/// The time-zone designator a function URL's own instants carry: the UTC DESIGNATOR `Z`.
///
/// `FunctionUrlConfig$CreationTime` and `$LastModifiedTime` are each documented "in
/// ISO-8601 format (YYYY-MM-DDThh:mm:ss.sTZD)" linking the W3C NOTE-datetime profile
/// (`smithy_query(query="doc", shape="FunctionUrlConfig", member="CreationTime")`), and the
/// `TZD` of that profile is either this designator or an offset written `+hh:mm` — a
/// colon-less four-digit offset is not one of its forms. So the instants of THIS resource
/// are rendered in the designator form, and a strict ISO-8601 reader parses every one of
/// them.
///
/// It is the function URL's instants that are rendered this way and not every instant of
/// this service: `FunctionConfiguration$LastModified` and its siblings are recorded by AWS
/// in the NUMERIC offset form their own documentation gives an example of, which is what
/// `super::UTC_DESIGNATOR` spells and what `super::iso8601` renders.
pub const FUNCTION_URL_UTC_DESIGNATOR: &str = "Z";

/// The width, in digits, of the fractional-second field a function URL's own instants
/// carry: the NINE-digit NANOSECOND field the recorded answers of these members are written
/// at, where the `s` of the documented "YYYY-MM-DDThh:mm:ss.sTZD" form leaves the width to
/// the member's own serialization (recorded behavior only — the model states no precision,
/// and the corpus asserts this member's FORM rather than its instant).
///
/// It is the function URL's instants that are reported at this width and not every instant
/// of this service: `FunctionConfiguration$LastModified` and its siblings are published by
/// AWS at the millisecond width their own documented example is written at, which is what
/// `super::SUBSECOND_DIGITS` spells and what `super::iso8601` renders.
pub const FUNCTION_URL_SUBSECOND_DIGITS: usize = 9;

/// `at` as the ISO-8601 instant a function URL's `CreationTime` and `LastModifiedTime`
/// describe, with the designator [`FUNCTION_URL_UTC_DESIGNATOR`] spells and the
/// fractional-second width [`FUNCTION_URL_SUBSECOND_DIGITS`] states.
///
/// The ONE rendering behind every function-URL answer: the two write paths
/// (`CreateFunctionUrlConfig`, `UpdateFunctionUrlConfig`) store what this renders and every
/// read projects the stored text, so the single-configuration reads and the list projection
/// cannot disagree about the form.
///
/// The instant itself is rendered by the one renderer this service has
/// (`super::designated_iso8601_at_width`, which states the truncation every instant member
/// of this service is reported under); all this adds is WHICH designator and WHICH width
/// these members carry.
#[must_use]
pub fn function_url_iso8601(at: ::std::time::SystemTime) -> String {
    super::designated_iso8601_at_width(
        at,
        FUNCTION_URL_UTC_DESIGNATOR,
        FUNCTION_URL_SUBSECOND_DIGITS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the value announced for a function URL on an address this emulator is reached at
    /// carries the url id behind the reserved marker, READS BACK as that same function URL's
    /// own root, and clears the member's 40-character floor whatever address it sits on — while
    /// an address long enough to pass the ceiling is what makes `announced_function_url` answer
    /// the documented form instead, which fits the bounds too.
    ///
    /// The rows span what the composition generalises over: the emulator's own loopback literal
    /// with a port, the loopback NAME, a bracketed IPv6 literal, an address naming no port at
    /// all, an operator's own endpoint name, and — written against [`FUNCTION_URL_MAX_LEN`],
    /// the ceiling `smithy_query(query="shape", shape="FunctionUrl")` states — an authority of
    /// exactly the length that fits and one octet past it.
    #[test]
    fn an_announced_function_url_is_composed_on_an_address_this_process_answers_at() {
        let url_id = "0123456789abcdef0123456789abcdef";
        // The longest authority the ceiling admits with this url id, and one octet more: the
        // announced value is the scheme, the authority, the marked path and the id.
        let fitting = format!("{}:8443", "a".repeat(37));
        let overlong = format!("{}:8443", "a".repeat(38));
        // (case, the address this emulator is reached at, whether the value fits the ceiling)
        let rows: &[(&str, &str, bool)] = &[
            ("the emulator's own loopback literal", "127.0.0.1:9297", true),
            ("the same endpoint by its loopback NAME", "localhost:39355", true),
            ("a bracketed IPv6 loopback literal", "[::1]:39355", true),
            ("an address naming no port at all", "127.0.0.1", true),
            ("an operator's own endpoint name", "emulator.ops.example.internal:8443", true),
            ("an authority of the longest length that fits", &fitting, true),
            ("an authority one octet too long", &overlong, false),
        ];
        for (case, reached_at, fits) in rows {
            let announced = local_endpoint_url(reached_at, url_id);
            assert_eq!(
                announced,
                format!(
                    "https://{reached_at}/{namespace}/{FUNCTION_URL_LABEL}/{url_id}/",
                    namespace =
                        ::service_common::data_plane_addressing::EMULATOR_PATH_NAMESPACE
                ),
                "case {case:?}: expected the url id behind the reserved marker, got \
                 {announced:?}"
            );
            assert!(
                announced.len() >= 40,
                "case {case:?}: the announced value must clear the modelled floor of 40, got \
                 {} in {announced:?}",
                announced.len()
            );
            assert_eq!(
                announced.len() <= FUNCTION_URL_MAX_LEN,
                *fits,
                "case {case:?}: expected fits={fits} against the modelled ceiling of \
                 {FUNCTION_URL_MAX_LEN}, got {} in {announced:?}",
                announced.len()
            );
            // The value an address past the ceiling is announced as instead, which the member's
            // own bounds admit as well.
            let documented = function_url(DEFAULT_REGION, url_id);
            assert!(
                documented.len() >= 40 && documented.len() <= FUNCTION_URL_MAX_LEN,
                "case {case:?}: the documented form must fit the modelled bounds, got \
                 {documented:?}"
            );
            // It reads back as this function URL: the whole point of announcing an address
            // this plane claims rather than a name of its own.
            let (authority, path) = announced
                .strip_prefix("https://")
                .and_then(|rest| rest.find('/').map(|at| (&rest[..at], &rest[at..])))
                .unwrap_or_else(|| panic!("case {case:?}: {announced:?} names no address"));
            let addressed = AddressedFunctionUrl {
                host: Some(authority.to_string()),
                path,
            };
            let read = named_endpoint(&addressed);
            assert_eq!(
                read.map(|named| (named.url_id, named.request_path)),
                Some((url_id, "/")),
                "case {case:?}: the announced value must read back as this URL's own root, \
                 got {announced:?}"
            );
        }
    }

    /// A function URL's instant renders in the designator form the member's own profile
    /// admits, at the fractional-second width the recorded answers of the member are
    /// written at, and the text orders as the instants do.
    ///
    /// The rows span what the rendering generalises over: the epoch itself, a subsecond
    /// field of every magnitude (none, nanoseconds alone, milliseconds, microseconds and a
    /// nanosecond remainder), and instants far apart. Each expectation is the text the row's
    /// instant renders as, written out rather than computed, so the width and the padding
    /// are both pinned.
    #[test]
    fn a_function_urls_instant_carries_the_utc_designator_at_the_recorded_width() {
        let epoch = ::std::time::SystemTime::UNIX_EPOCH;
        let rows: &[(&str, ::std::time::Duration, &str)] = &[
            (
                "the epoch",
                ::std::time::Duration::from_secs(0),
                "1970-01-01T00:00:00.000000000Z",
            ),
            (
                "a whole second",
                ::std::time::Duration::from_secs(1_767_225_600),
                "2026-01-01T00:00:00.000000000Z",
            ),
            (
                "a nanosecond field alone",
                ::std::time::Duration::new(1_767_225_600, 999),
                "2026-01-01T00:00:00.000000999Z",
            ),
            (
                "a millisecond field",
                ::std::time::Duration::new(1_767_225_600, 333_000_000),
                "2026-01-01T00:00:00.333000000Z",
            ),
            (
                "a microsecond field",
                ::std::time::Duration::new(1_767_225_600, 333_444_000),
                "2026-01-01T00:00:00.333444000Z",
            ),
            (
                "a nanosecond remainder beside it",
                ::std::time::Duration::new(1_767_225_600, 333_444_999),
                "2026-01-01T00:00:00.333444999Z",
            ),
            (
                "a later instant",
                ::std::time::Duration::new(1_800_000_000, 1_000),
                "2027-01-15T08:00:00.000001000Z",
            ),
        ];
        let mut rendered: Vec<(&str, String)> = Vec::new();
        for (case, since_epoch, expected) in rows {
            let text = function_url_iso8601(epoch + *since_epoch);
            assert!(
                text.ends_with(FUNCTION_URL_UTC_DESIGNATOR) && text.contains('T'),
                "case {case:?}: expected an ISO-8601 instant carrying the \
                 {FUNCTION_URL_UTC_DESIGNATOR:?} designator, got {text:?}"
            );
            assert_eq!(
                &text, expected,
                "case {case:?}: expected {expected:?} at the recorded \
                 {FUNCTION_URL_SUBSECOND_DIGITS}-digit subsecond width, got {text:?}"
            );
            let parsed = ::aws_smithy_types::DateTime::from_str(
                &text,
                ::aws_smithy_types::date_time::Format::DateTime,
            );
            assert!(
                parsed.is_ok(),
                "case {case:?}: a strict ISO-8601 reader must parse {text:?}, got {parsed:?}"
            );
            rendered.push((case, text));
        }
        // The truncation is what makes the text order the instant order: a remainder below
        // the reported width renders as the instant below it, never above it, so the rows
        // (which run from the earliest instant to the latest) render in that same order.
        for window in rendered.windows(2) {
            let (before, after) = (&window[0], &window[1]);
            assert!(
                before.1 <= after.1,
                "case {:?} then {:?}: the text must order as the instants do, got {:?} then \
                 {:?}",
                before.0,
                after.0,
                before.1,
                after.1
            );
        }
    }

    /// A page marker round-trips under the key that minted it, and no value another store
    /// minted or a caller assembled names a position at all.
    #[test]
    fn a_page_marker_round_trips_and_names_no_position_under_another_key() {
        let key = PageTokenKey::new();
        let other = PageTokenKey::new();
        // The qualifiers a function URL can sit on: the unpublished version, and alias
        // names spanning the lengths and characters the model's pattern admits.
        for qualifier in [VERSION_LATEST, "a", "live", "Blue_green-2"] {
            let marker = function_url_marker(&key, qualifier);
            assert_eq!(
                function_url_marker_cursor(&key, &marker).as_deref(),
                Some(qualifier),
                "case {qualifier:?}: expected the marker to name the position it was \
                 minted for, got {:?}",
                function_url_marker_cursor(&key, &marker)
            );
            assert!(
                marker != qualifier && marker.bytes().all(|byte| byte.is_ascii_hexdigit()),
                "case {qualifier:?}: a marker is a hexadecimal token of this store's own, \
                 never the position it continues after, got {marker:?}"
            );
            for (case, value) in [
                ("another store's key", function_url_marker(&other, qualifier)),
                ("the bare qualifier", qualifier.to_string()),
                (
                    "a token shaped like a minted one",
                    ::hex::encode(
                        [
                            &[0_u8; ::service_common::page_tokens::AUTHENTICATOR_BYTES][..],
                            qualifier.as_bytes(),
                        ]
                        .concat(),
                    ),
                ),
                ("not a hexadecimal token at all", format!("{marker}!!")),
            ] {
                assert_eq!(
                    function_url_marker_cursor(&key, &value),
                    None,
                    "case {qualifier:?} / {case}: expected no position from {value:?}"
                );
            }
        }
    }

    /// A host reads as a function URL endpoint exactly when it is shaped like the one this
    /// service answers for: the url id, the plane's own label, the Region, and one of the zones
    /// such a host can lead here in — the one AWS serves function URLs in and the loopback zone.
    /// The rows span what the reading generalises over: the minted form, a host carrying a
    /// port and userinfo, the announced loopback form with and without a port, the region
    /// label, and every way the shape can fail — including a host under another AWS service's
    /// zone and one under a zone this service announces nothing in.
    #[test]
    fn a_function_url_host_names_its_url_id() {
        let minted = function_url(DEFAULT_REGION, "0123456789abcdef0123456789abcdef");
        let host = minted
            .strip_prefix("https://")
            .and_then(|url| url.split('/').next())
            .expect("the minted URL carries a host");
        let cases: &[(&str, Option<&str>)] = &[
            (host, Some("0123456789abcdef0123456789abcdef")),
            ("abc.lambda-url.us-west-2.on.aws", Some("abc")),
            ("abc.lambda-url.us-west-2.on.aws:443", Some("abc")),
            ("user@abc.lambda-url.eu-west-3.on.aws", Some("abc")),
            // The documented form in the loopback zone, which a consumer may address a URL by
            // because such a name does lead back to this process.
            ("abc.lambda-url.us-west-2.localhost", Some("abc")),
            ("abc.lambda-url.us-west-2.localhost:39313", Some("abc")),
            // Not a function URL endpoint at all.
            ("abc.lambda-urlx.us-west-2.on.aws", None),
            ("lambda-url.us-west-2.on.aws", None),
            ("abc.lambda-url..on.aws", None),
            ("abc.lambda-url.us-west-2.amazonaws.com", None),
            ("abc.lambda-url.us-west-2.example.test", None),
            ("lambda.us-east-1.amazonaws.com", None),
            ("127.0.0.1:9297", None),
        ];
        for (host, expected) in cases {
            let read = function_url_id_of_host(host);
            assert_eq!(
                read, *expected,
                "case {host:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: what the handler is told about the endpoint it was reached at is the HOST of the
    /// announced address — its name alone, carrying no port and no userinfo, because a
    /// function URL is published as an HTTPS endpoint whose authority is a bare host — and a
    /// stored value naming no address at all falls back to the documented host of that url
    /// id, so a handler is never told about something that is no endpoint.
    ///
    /// The rows span the address forms an announced value takes: the documented host, a
    /// loopback literal with a port and a path, a loopback NAME with a port, a bracketed
    /// IPv6 literal with a port (whose own colons are inside the brackets), a host carrying
    /// userinfo, an address with no port at all, and the values that name no authority.
    #[test]
    fn the_announced_host_is_the_published_name_without_its_port() {
        let url_id = "0123456789abcdef0123456789abcdef";
        let documented = format!("{url_id}.{FUNCTION_URL_LABEL}.{DEFAULT_REGION}.on.aws");
        // (case, the stored announced value, the endpoint the handler is told about)
        let rows: &[(&str, String, String)] = &[
            (
                "the documented host",
                function_url(DEFAULT_REGION, url_id),
                documented.clone(),
            ),
            (
                "a loopback literal with a port, carrying the url id in its path",
                format!("https://127.0.0.1:9297/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "127.0.0.1".to_string(),
            ),
            (
                "a loopback NAME with a port",
                format!("https://localhost:39355/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "localhost".to_string(),
            ),
            (
                "a bracketed IPv6 literal with a port",
                format!("https://[::1]:39355/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "[::1]".to_string(),
            ),
            (
                "an address carrying userinfo",
                format!("https://user@127.0.0.1:9297/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "127.0.0.1".to_string(),
            ),
            (
                "an address with no port at all",
                format!("https://127.0.0.1/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "127.0.0.1".to_string(),
            ),
            (
                "a stored value naming no authority",
                "https:///nowhere".to_string(),
                documented.clone(),
            ),
            (
                "a stored value that is no URL at all",
                String::new(),
                documented.clone(),
            ),
        ];
        for (case, announced, expected) in rows {
            let told = announced_host(announced, DEFAULT_REGION, url_id);
            assert_eq!(
                told, *expected,
                "case {case:?}: expected the handler to be told {expected:?}, got {told:?}"
            );
            assert!(
                !told.contains('@'),
                "case {case:?}: an endpoint carries no userinfo, got {told:?}"
            );
            assert_eq!(
                told,
                ::service_common::data_plane_addressing::host_only(&told),
                "case {case:?}: the host a function URL is published under carries no port, \
                 got {told:?}"
            );
        }
    }

    /// RULE: what the event states as the HOST the request addressed is the AUTHORITY of the
    /// announced address — its host together with the port a client dials, when the published
    /// address names one — carrying no userinfo, and a stored value naming no address at all
    /// falls back to the documented host of that url id, which is an authority with no port.
    ///
    /// The rows span the same address forms as the host's, because what differs between the
    /// two readings is only whether the port is kept: the documented host, a loopback literal
    /// with a port, a loopback NAME with a port, a bracketed IPv6 literal with a port, a host
    /// carrying userinfo, an address with no port at all, and the values that name no
    /// authority.
    #[test]
    fn the_announced_authority_is_the_published_address_a_client_dials() {
        let url_id = "0123456789abcdef0123456789abcdef";
        let documented = format!("{url_id}.{FUNCTION_URL_LABEL}.{DEFAULT_REGION}.on.aws");
        // (case, the stored announced value, the authority a request states)
        let rows: &[(&str, String, String)] = &[
            (
                "the documented host",
                function_url(DEFAULT_REGION, url_id),
                documented.clone(),
            ),
            (
                "a loopback literal with a port, carrying the url id in its path",
                format!("https://127.0.0.1:9297/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "127.0.0.1:9297".to_string(),
            ),
            (
                "a loopback NAME with a port",
                format!("https://localhost:39355/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "localhost:39355".to_string(),
            ),
            (
                "a bracketed IPv6 literal with a port",
                format!("https://[::1]:39355/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "[::1]:39355".to_string(),
            ),
            (
                "an address carrying userinfo",
                format!("https://user@127.0.0.1:9297/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "127.0.0.1:9297".to_string(),
            ),
            (
                "an address with no port at all",
                format!("https://127.0.0.1/_aws/{FUNCTION_URL_LABEL}/{url_id}/"),
                "127.0.0.1".to_string(),
            ),
            (
                "a stored value naming no authority",
                "https:///nowhere".to_string(),
                documented.clone(),
            ),
            (
                "a stored value that is no URL at all",
                String::new(),
                documented.clone(),
            ),
        ];
        for (case, announced, expected) in rows {
            let stated = announced_authority(announced, DEFAULT_REGION, url_id);
            assert_eq!(
                stated, *expected,
                "case {case:?}: expected the request to state {expected:?}, got {stated:?}"
            );
            assert!(
                !stated.contains('@'),
                "case {case:?}: a Host carries no userinfo, got {stated:?}"
            );
            // The two readings of one endpoint: the authority is the host, plus the port the
            // published address names.
            let host = announced_host(announced, DEFAULT_REGION, url_id);
            assert!(
                stated == host || stated.starts_with(&format!("{host}:")),
                "case {case:?}: the authority must be the host {host:?} with the published \
                 port, got {stated:?}"
            );
        }
    }

    /// RULE: an announced address identifies its function URL by its AUTHORITY ALONE only when
    /// that address is an authority with the endpoint's own root as its path. An address that
    /// names the url id in its PATH does not, because such an authority can be the emulator's
    /// own shared endpoint — which serves this service's whole control plane and is nobody's
    /// function URL.
    ///
    /// The rows span the announced forms: the documented host, the marked path on the
    /// emulator's own endpoint, the marked path on a URL's own listener port, a value naming an
    /// authority and no path at all, and a stored value naming no address.
    #[test]
    fn only_an_authority_sized_announced_address_identifies_a_url_by_its_authority() {
        let url_id = "0123456789abcdef0123456789abcdef";
        let marked = format!("/_aws/{FUNCTION_URL_LABEL}/{url_id}/");
        let documented = format!("{url_id}.{FUNCTION_URL_LABEL}.{DEFAULT_REGION}.on.aws");
        // (case, the stored announced value, the authority that alone names this URL)
        let rows: &[(&str, String, Option<String>)] = &[
            (
                "the documented host",
                function_url(DEFAULT_REGION, url_id),
                Some(documented.clone()),
            ),
            (
                "the marked path on the emulator's own shared endpoint",
                format!("https://127.0.0.1:9297{marked}"),
                None,
            ),
            (
                "the marked path on this URL's own listener port",
                format!("https://127.0.0.1:41209{marked}"),
                None,
            ),
            (
                "an authority carrying no path at all",
                "https://127.0.0.1:9297".to_string(),
                Some("127.0.0.1:9297".to_string()),
            ),
            (
                "a stored value naming no address",
                String::new(),
                Some(documented.clone()),
            ),
        ];
        for (case, announced, expected) in rows {
            let identifying = identifying_announced_authority(announced, DEFAULT_REGION, url_id);
            assert_eq!(
                identifying, *expected,
                "case {case:?}: expected {expected:?} to be the authority that alone names \
                 this URL, got {identifying:?}"
            );
        }
    }
}
