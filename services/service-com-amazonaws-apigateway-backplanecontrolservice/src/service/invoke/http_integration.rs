// SPDX-License-Identifier: CC0-1.0

//! The two integration types that name an HTTP ENDPOINT — `HTTP` and `HTTP_PROXY` — and the
//! integration request each of them makes of a method request.
//!
//! `IntegrationType` gives them as "`HTTP` for integrating an API method with an HTTP
//! backend" and "`HTTP_PROXY` for integrating with the HTTP proxy integration", and what
//! separates them is the MAPPING, in both directions:
//!
//! * a PROXY integration maps nothing. The caller's own request — its body, its headers and
//!   its query string — is re-addressed at the endpoint the `uri` names and passed on as it
//!   stands, and what came back IS the method response
//!   ([`AnswerMapping::Passed`]);
//! * the STANDARD integration maps both halves from the api's own records. The integration
//!   request carries the body the integration's `requestTemplates` render (or the method
//!   request's own, as `passthroughBehavior` says) and only the parameters its
//!   `requestParameters` map onto it — nothing of the caller's travels unmapped — and the
//!   backend's answer is an ANSWER TO MAP ([`AnswerMapping::Backend`]): the integration
//!   response whose `selectionPattern` matches the status it answered renders the body, and
//!   the method response's declared headers carry what that response's `responseParameters`
//!   map onto them. So a header the backend sent that nothing maps does not reach the caller,
//!   while through a proxy integration it does.
//!
//! Both are performed WITHOUT opening a connection. The address the `uri` names is only ever
//! reached in process: a stage of this same api plane is served by re-entering this module's
//! parent ([`PassedThrough::Request`]), and every other endpoint this emulator publishes over
//! the in-process transport ([`onward_endpoint`]). An address nothing in this emulator claims
//! reaches no backend at all and is answered as the integration this stage cannot perform,
//! with no status, header or body invented for a backend that never ran.
//!
//! Two things the integration states about its request are applied to whichever of the two it
//! is, because they are stated on the INTEGRATION rather than on its type: the FORM its body
//! is sent in, which `contentHandling` converts ([`content_handling`]), and the parameters its
//! request template OVERRODE, which replace what `requestParameters` mapped
//! ([`overridden`]).

use super::*;

/// Which of the two integration types that name an HTTP endpoint an integration is, and so
/// what its integration request carries and what becomes of the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HttpEndpoint {
    /// `HTTP_PROXY`: the caller's request is passed through as it stands and the backend's
    /// answer is the method response, mapped by nothing.
    Proxy,
    /// `HTTP`: the integration request is the api's own records' to build, and the backend's
    /// answer is mapped by the integration's own responses.
    Mapped,
}

/// Which of the two `integration` is, or `None` for an integration that names no HTTP
/// endpoint at all (`MOCK`, and the two types whose `uri` is an AWS integration ARN).
pub(super) fn http_endpoint(integration: &GetIntegrationOutput) -> Option<HttpEndpoint> {
    let declared = integration.r#type.as_deref()?;
    if declared == HTTP_PROXY_INTEGRATION_TYPE {
        return Some(HttpEndpoint::Proxy);
    }
    if declared == HTTP_INTEGRATION_TYPE {
        return Some(HttpEndpoint::Mapped);
    }
    None
}

/// What an integration naming an HTTP endpoint makes of this request.
#[derive(Debug)]
pub(super) enum PassedThrough {
    /// The integration request to serve against the endpoint the integration's `uri` names,
    /// which is a STAGE OF THIS API PLANE: it is handed back to this plane's own serving.
    ///
    /// Boxed: a whole request is far larger than the refusal beside it, and this value
    /// is returned by value from the resolution below.
    Request(Box<RtRequest>),
    /// The same integration request, addressed at an endpoint of this emulator that is NOT a
    /// stage of this api plane (a Lambda function URL, another service's data plane): it is
    /// carried over the in-process transport instead, and what that endpoint answered is the
    /// backend answer ([`onward_endpoint`]).
    Onward(Box<RtRequest>),
    /// The integration addresses a backend, or carries a mapping, this emulator cannot
    /// perform.
    Unserved(UnservedIntegration),
}

/// The integration request `integration` makes of this request, or `None` when it addresses
/// no HTTP endpoint at all — so the call is performed from the api's own records instead
/// ([`perform_integration`]).
///
/// A `uri` naming an `execute-api` INVOKE ENDPOINT is a stage of THIS api plane, so the
/// request is handed back to [`serve_resolved`] in process — no connection is opened, no name
/// is resolved and no address the caller chose is dialled. The endpoint's own records then
/// decide the answer — which api, which stage, which method, and that api's resource policy —
/// exactly as they would for a client that addressed the endpoint directly, so no backend
/// answer is ever assembled here.
///
/// A `uri` naming ANY OTHER endpoint is carried just the same, over the in-process transport,
/// because this emulator publishes data planes other than this one — a Lambda function URL is
/// an HTTP endpoint an integration names — and the answer is whichever service CLAIMS that
/// endpoint ([`onward_endpoint`]), or the refusal of an integration this stage cannot perform
/// when nothing claims it at all. The two differ only in how the request is carried: one
/// re-enters this plane's own serving, the other crosses the transport, and neither invents a
/// backend answer.
///
/// The endpoint the request is addressed at, and what the api names ITSELF to that endpoint,
/// are the integration's own: the `uri`'s authority is the `Host` the integration request
/// carries and the api's id travels in [`INTEGRATION_API_ID_HEADER`], both of which replace
/// whatever the caller sent under those names.
///
/// WHAT ELSE the integration request carries is where the two types part, as
/// [`HttpEndpoint`] says: a proxy integration carries the caller's own body, headers and
/// query string, and the standard one carries the body its `requestTemplates` render and
/// nothing of the caller's that its `requestParameters` do not map.
///
/// The integration's own `requestParameters` are applied for both: each entry maps "a method
/// request parameter value or static value" onto a header, a path parameter or a query-string
/// parameter of the integration request, the three locations that member names, and the
/// `uri`'s own `{name}` placeholders are addressed from the path ones ([`expanded_uri`]). An
/// entry whose KEY names none of those three locations, one whose VALUE is in neither
/// documented form, and a `uri` placeholder no mapping names are each stated as an
/// integration this call cannot perform rather than silently dropped. A mapping whose SOURCE
/// the request simply does not carry is a different thing from one written in a form that is
/// not read: the parameter is left off, and the request is still made ([`MappedParameter`]).
///
/// `hop` is how many integrations of this emulator's own endpoints this request has already
/// been carried through, and it is checked HERE, before any onward request is built: an
/// integration whose `uri` names the very endpoint it is reached at — or two that name each
/// other — would otherwise re-enter the serving path for ever, so the chain is refused once
/// it reaches [`MAX_PASSED_THROUGH_HOPS`]. The bound sits at the construction site because
/// that is where the loop would be made: nothing can pass a request on without passing it.
pub(super) fn onward_request(
    integration: &GetIntegrationOutput,
    req: &RtRequest,
    hop: u8,
    call: &MethodRequest,
    api_id: &str,
) -> Option<PassedThrough> {
    let carried = http_endpoint(integration)?;
    let path_parameters = &call.inputs.path;
    if hop >= MAX_PASSED_THROUGH_HOPS {
        return Some(PassedThrough::Unserved(UnservedIntegration {
            refusal: API_CONFIGURATION_ERROR,
            reason: format!(
                "the request has been passed through {MAX_PASSED_THROUGH_HOPS} integrations \
                 of this emulator's own endpoints and this one passes it on again, so it is \
                 not followed further"
            ),
        }));
    }
    let uri = integration.uri.as_deref().unwrap_or_default();
    // A `uri` with no authority at all addresses nothing, so nothing is passed on for it.
    // Asked here, before any mapping is read: an integration naming no endpoint is one this
    // plane passes no request through, whatever its parameters map.
    authority_of(uri)?;

    // The PAYLOAD the integration request carries, which is where the two types part: a
    // proxy integration passes the caller's own body on as it stands, and the standard one
    // carries what the integration's `requestTemplates` make of it — the same rendering a
    // `MOCK` answers with ([`perform_integration`]), applied to the body the backend is
    // called with.
    //
    // Rendered FIRST, before the mappings below, because a request template may state a
    // parameter of the integration request as well as its body
    // ([`mapping_template::Overrides`]): the overrides are what the mappings are then
    // overridden by, and the PATH ones decide the address itself.
    let MappedBody {
        payload,
        overrides,
        carried_in,
    } = match carried {
        HttpEndpoint::Proxy => MappedBody {
            payload: request_payload(req),
            overrides: mapping_template::Overrides::default(),
            carried_in: integration.content_handling.as_deref(),
        },
        HttpEndpoint::Mapped => match mapped_payload(integration, call) {
            Ok(rendered) => rendered,
            Err(unserved) => return Some(PassedThrough::Unserved(unserved)),
        },
    };
    // The FORM the body is sent in, which is the integration's own `contentHandling` over the
    // form the method request's own media type names ([`content_handling`]): a payload it
    // cannot convert is an integration this call cannot be performed through.
    let payload = match content_handling::converted(
        payload,
        carried_in,
        &call.media_type,
        Some(&call.media_type),
        &call.proxy.binary_media_types,
        content_handling::THE_INTEGRATION_REQUEST,
    ) {
        Ok(converted) => converted,
        Err(unserved) => return Some(PassedThrough::Unserved(unserved)),
    };

    // What `requestParameters` maps onto the integration request, read BEFORE anything is
    // built from it: the PATH parameters decide the address itself, so the mappings are
    // resolved first and the request is addressed from them.
    let mut mapped = MappedRequest::default();
    for (key, value) in integration.request_parameters.iter().flatten() {
        let Some((location, name)) = integration_request_parameter(key) else {
            return Some(PassedThrough::Unserved(UnservedIntegration {
                refusal: API_CONFIGURATION_ERROR,
                reason: format!(
                    "the integration maps {key}, which is not a parameter of the integration \
                     request's header, path or query string, so the mapping is not applied \
                     and the request is not sent"
                ),
            }));
        };
        let value = match mapped_request_parameter(value, req, path_parameters) {
            MappedParameter::Value(mapped) => mapped,
            // The source names a location this emulator reads and the request carries
            // nothing there, so the mapping maps nothing: the backend is called without
            // that parameter, which is what it would be called with on AWS.
            MappedParameter::SourceAbsent => continue,
            MappedParameter::NotRead => {
                return Some(PassedThrough::Unserved(UnservedIntegration {
                    refusal: API_CONFIGURATION_ERROR,
                    reason: format!(
                        "the integration maps {key} from {value}, which is neither a static \
                         value in single quotes nor a method request parameter this emulator \
                         reads"
                    ),
                }));
            }
        };
        match location {
            ParameterIn::Header => mapped.headers.push((name.to_string(), value)),
            ParameterIn::Path => {
                mapped.path.insert(name.to_string(), value);
            }
            ParameterIn::Query => mapped.querystring.push((name.to_string(), value)),
        }
    }
    // What the request template STATED about these same parameters has the last word over
    // what the mappings above produced: that is what overriding one means, and it is applied
    // once per parameter, so a name the template overrode carries the overriding value and
    // not the mapped one as well.
    overridden(&mut mapped, &overrides);

    // The address the backend is called at: the `uri`, with each `{name}` placeholder
    // replaced by the path parameter the integration maps onto that name, and then the
    // query string the call carries onward. A placeholder still left after that names a
    // path parameter the integration maps nothing onto, so the address is unknown.
    let addressed = expanded_uri(uri, &mapped.path);
    if addressed.contains('{') {
        return Some(PassedThrough::Unserved(UnservedIntegration {
            refusal: API_CONFIGURATION_ERROR,
            reason: "the integration's uri carries a placeholder its requestParameters map \
                     no path parameter onto: no request is passed on to a guessed-at address"
                .to_string(),
        }));
    }
    // The endpoint the request is passed on to, read off the ADDRESS it is passed on at and
    // not off the stored spelling: a `{name}` placeholder is filled from a value the CALLER
    // controls ([`mapped_request_parameter`]), so the two can name different endpoints, and
    // what decides this is the address the request is actually made at.
    //
    // An endpoint that is a stage of THIS plane is served by re-entering it, and any other is
    // reached over the in-process transport. A stage of this plane is named in EITHER of the
    // two addressings this plane publishes for one: the `execute-api` endpoint host AWS gives
    // it, and the prefixed path-style address this emulator announces it at
    // ([`announced_address`], `/_aws/execute-api/{api-id}/{stage}/…`) — which is the invoke
    // URL a client of an emulator holds, and so the one an integration naming a stage of this
    // plane carries. Both re-enter this plane's own serving rather than crossing the transport
    // to come back in through the claim: re-entry is what carries `hop`, the count this
    // function is bounded by, and what lets what THIS plane did with the request — the
    // endpoint it delivered it through — travel with it as an argument rather than on the
    // wire. So the question is put below, once the request is built, against the host and
    // path it will be CLAIMED under.
    //
    // ONE reading answers both that question and the value the request STATES for the
    // endpoint (`service_common::data_plane_addressing::stated_authority_of_url`, applied
    // below), so the address this plane decides the delivery by and the address it tells the
    // backend about cannot disagree: an address that reader names none of is an endpoint this
    // integration cannot be performed through at all, rather than one passed on under an
    // authority no client would write.
    let Some(stated) = ::service_common::data_plane_addressing::stated_authority_of_url(&addressed)
    else {
        return Some(PassedThrough::Unserved(UnservedIntegration {
            refusal: API_CONFIGURATION_ERROR,
            reason: "the integration's uri names no endpoint once its path parameters are \
                     applied, so there is no address to pass the request on to"
                .to_string(),
        }));
    };
    // The PAYLOAD the integration request carries was rendered and converted above, before
    // the mappings it may override; what is left is to send it.
    let declares_media_type = carried == HttpEndpoint::Mapped && !payload.is_empty();
    let mut passed = RtRequest::new(SdkBody::from(payload));
    // The caller's own query string travels only where the request is PASSED THROUGH; a
    // standard integration carries the pairs its `requestParameters` map onto the integration
    // request and no others, which is what mapping a parameter explicitly means. An empty
    // request URI carries no pair of the caller's.
    let caller_query = match carried {
        HttpEndpoint::Proxy => req.uri(),
        HttpEndpoint::Mapped => "",
    };
    if passed
        .set_uri(onward_uri(&addressed, caller_query, &mapped.querystring).as_str())
        .is_err()
    {
        return Some(PassedThrough::Unserved(UnservedIntegration {
            refusal: API_CONFIGURATION_ERROR,
            reason: "the integration's uri is not a URI a request can be addressed at"
                .to_string(),
        }));
    }
    // "Specifies the integration's HTTP method type" (`Integration$httpMethod`): the verb
    // the backend is called with, which is the caller's own where the integration names
    // none — and where it names the `ANY` catch-all, which is a verb no backend is called
    // with but the stand-in for every one of them, exactly as it is on a method.
    let verb = integration
        .http_method
        .as_deref()
        .filter(|declared| !declared.eq_ignore_ascii_case(ANY_METHOD))
        .unwrap_or_else(|| req.method());
    if passed.set_method(verb).is_err() {
        return Some(PassedThrough::Unserved(UnservedIntegration {
            refusal: API_CONFIGURATION_ERROR,
            reason: "the integration's httpMethod is not an HTTP method a request can be \
                     made with"
                .to_string(),
        }));
    }
    // Everything the caller sent travels on where the request is PASSED THROUGH, which is
    // what "the client request passed through as-is" means; a standard integration carries
    // nothing of the caller's unmapped, so the loop is skipped for it and the body's own
    // media type is declared instead.
    if carried == HttpEndpoint::Proxy {
        for (name, value) in req.headers().iter() {
            if HEADERS_NOT_PASSED_THROUGH.contains(&name.to_ascii_lowercase().as_str()) {
                continue;
            }
            // `append`, not `insert`: `iter` yields one entry per value, so a repeated header
            // reaches the backend with every value it arrived with. Through the FALLIBLE form:
            // these are bytes the caller chose, and one the HTTP layer cannot represent must
            // leave the header off rather than abort the request.
            if let Err(refused) = passed
                .headers_mut()
                .try_append(name.to_string(), value.to_string())
            {
                tracing::warn!(
                    header = %name,
                    error = %refused,
                    "the caller's header cannot be carried onward and is left off the request \
                     the integration passes on"
                );
            }
        }
    } else if declares_media_type {
        // The media type the integration request's own body is keyed by: the key of the
        // template that rendered it, which is the type the method request declared
        // ([`request_mapping`] selects a template by it), and the method request's own type
        // where the body was passed through unmapped. A body with no media type is one the
        // backend cannot read.
        if let Err(refused) = passed
            .headers_mut()
            .try_insert(CONTENT_TYPE_HEADER, call.media_type.clone())
        {
            tracing::warn!(
                error = %refused,
                media_type = %call.media_type,
                "the media type of the integration request's body is not one a header can \
                 carry, so the backend is called without it"
            );
        }
    }
    // The endpoint the request is addressed at is the one the `uri` names, so that is the
    // host the integration request carries — the header a client sets from the URL it dials,
    // which is the `stated` authority resolved above: the host and its port, without the
    // userinfo a `Host` excludes and without a port the `uri`'s own scheme already defaults
    // to. Set before the integration's own mapped headers, so a mapping onto `host` still has
    // the last word.
    if let Err(refused) = passed.headers_mut().try_insert("host", stated.clone()) {
        tracing::warn!(
            host = %stated,
            error = %refused,
            "the endpoint the integration's uri names is not a host a request can carry"
        );
    }
    // The api the request came through, which API Gateway names to the endpoint it passes
    // the request on to ([`INTEGRATION_API_ID_HEADER`]). It is the api's own record rather
    // than anything the caller sent, so it REPLACES a header of that name the caller
    // carried.
    if let Err(refused) = passed
        .headers_mut()
        .try_insert(INTEGRATION_API_ID_HEADER, api_id.to_string())
    {
        tracing::warn!(
            api_id = %api_id,
            error = %refused,
            "the api id is not a value a header can carry, so the integration request does \
             not name the api"
        );
    }
    for (name, value) in mapped.headers {
        // A mapped header REPLACES what the caller sent under that name, which is what a
        // mapping onto it declares; a value the wire cannot carry is stated rather than
        // dropped, because the backend would then be called without it.
        if passed
            .headers_mut()
            .try_insert(name.clone(), value)
            .is_err()
        {
            return Some(PassedThrough::Unserved(UnservedIntegration {
                refusal: API_CONFIGURATION_ERROR,
                reason: format!(
                    "the value the integration maps onto \
                     {INTEGRATION_REQUEST_HEADER_PREFIX}{name} is not one a header can carry"
                ),
            }));
        }
    }
    // The endpoint a mapping onto `host` named is where the request is going, so the request
    // this plane re-enters is ADDRESSED there as well: which resource a request addresses is
    // read off its own target before the header it carries
    // (`service_common::data_plane_addressing::addressed_authority`), so a target still
    // naming the `uri`'s host would resolve to no api of this plane. A mapped host this
    // emulator publishes nothing on is NOT re-addressed: a mapping onto `host` states the
    // header the backend reads, and where the request is delivered stays the endpoint the
    // `uri` names.
    let claimed_host = passed
        .headers()
        .get("host")
        .unwrap_or(stated.as_str())
        .to_string();
    if endpoint_labels(&claimed_host).is_some() && claimed_host != stated {
        let re_addressed = re_addressed(passed.uri(), &claimed_host);
        if passed.set_uri(re_addressed).is_err() {
            return Some(PassedThrough::Unserved(UnservedIntegration {
                refusal: API_CONFIGURATION_ERROR,
                reason: "the host the integration maps onto the request is not an address a \
                         request can be made at"
                    .to_string(),
            }));
        }
    }
    // WHICH of the two the request is passed on as, decided on the address the request is
    // DELIVERED by — read the one way the claim reads it
    // ([`::service_common::data_plane_addressing::addressed_authority`]: an absolute-form
    // target's own authority first, the `Host` header second), off the request as it stands
    // once the mappings and the re-addressing above have had their say. A request delivered to
    // a stage of THIS plane re-enters this plane's own serving, where `hop` travels with it
    // ([`MAX_PASSED_THROUGH_HOPS`] bounds the chain); reading the header instead would call a
    // request whose TARGET still names this plane an onward one, and the transport would
    // deliver it back in through the claim with the count reset — a chain nothing then bounds.
    let delivered_to = ::service_common::data_plane_addressing::addressed_authority(
        passed.uri(),
        passed.headers().get("host"),
    )
    .unwrap_or_default()
    .to_string();
    let within_this_plane = endpoint_labels(&delivered_to).is_some()
        || split_execute_api_prefix(path_of(passed.uri())).is_some();
    Some(if within_this_plane {
        PassedThrough::Request(Box::new(passed))
    } else {
        // Passed on over the IN-PROCESS transport, which dispatches it back into this same
        // emulator ([`onward_endpoint`]): no socket is opened, no name is resolved and no
        // address this configuration named is dialled, so the endpoint the `uri` names is
        // reached only if a service of this emulator CLAIMS it.
        PassedThrough::Onward(Box::new(passed))
    })
}

/// `uri` with its authority replaced by `authority`, keeping its scheme, path and query: the
/// same request, addressed at another endpoint.
///
/// A URI carrying no `scheme://` names no authority to replace, so it is addressed at the new
/// one over the scheme an endpoint of this emulator is served on.
fn re_addressed(uri: &str, authority: &str) -> String {
    let (scheme, rest) = match uri.split_once("://") {
        Some((scheme, rest)) => (scheme, rest),
        None => return format!("https://{authority}{uri}"),
    };
    let after_authority = match rest.find(['/', '?', '#']) {
        Some(start) => &rest[start..],
        None => "",
    };
    format!("{scheme}://{authority}{after_authority}")
}

/// What the BODY of one integration request came to, before the request it travels in is
/// built: the bytes, what the template that rendered them stated about the integration
/// request's own parameters ([`mapping_template::Overrides`]), and the `contentHandling`
/// conversion those bytes are still to be carried in.
///
/// The third member is what keeps a conversion from being performed twice: a template reads
/// and renders TEXT, so a stated conversion into the text form was already performed over the
/// payload the template READ ([`content_handling::request_template_inputs`]) and is `None`
/// here, while the one into the binary form is the rendering's to carry
/// ([`content_handling::after_a_request_template`]).
struct MappedBody<'i> {
    /// The bytes the integration request carries.
    payload: Vec<u8>,
    /// What the request template stated about the integration request's parameters.
    overrides: mapping_template::Overrides,
    /// The conversion still to be applied to [`Self::payload`], as `Integration$contentHandling`
    /// spells it.
    carried_in: Option<&'i str>,
}

/// The body a STANDARD (non-proxy) integration request carries, and what the template that
/// rendered it STATED about the integration request's own parameters: what the integration's
/// `requestTemplates` and `passthroughBehavior` make of the method request's own payload.
///
/// `requestTemplates` is "a map of Velocity templates that are applied on the request payload
/// based on the value of the Content-Type header sent by the client", so the template this
/// call selects IS the integration request's body ([`request_mapping`] is the one reading of
/// that selection, shared with the `MOCK` integration that answers the same rendering). A
/// content type no template maps travels on unmapped, or earns the `415` the behaviour
/// documents — "rejects the method request with an HTTP 415 Unsupported Media Type response"
/// — and a template this emulator does not render is an integration this call cannot be
/// performed through rather than a backend called with a body built by guesswork.
///
/// A body no template rendered states nothing: an override is something a TEMPLATE says, so a
/// request whose body was passed through unmapped carries the parameters its mappings produced
/// and no others.
///
/// Answered with the conversion that body is still to be carried in: a template reads and
/// renders TEXT, so a stated conversion into the text form is performed over the payload the
/// template READS and not again over its rendering
/// ([`content_handling::after_a_request_template`]). See [`MappedBody`] for the three parts.
fn mapped_payload<'i>(
    integration: &'i GetIntegrationOutput,
    call: &MethodRequest,
) -> Result<MappedBody<'i>, UnservedIntegration> {
    let stated = integration.content_handling.as_deref();
    match request_mapping(integration, call) {
        RequestMapping::Mapped(template) => {
            let inputs = content_handling::request_template_inputs(stated, call);
            rendered_mapping_template(template, &inputs)
                .map(|rendering| MappedBody {
                    payload: rendering.text.into_bytes(),
                    overrides: rendering.request,
                    carried_in: content_handling::after_a_request_template(stated),
                })
                .map_err(|reason| {
                    // AWS's own sentence reaches the caller's log; the detail is traced.
                    ::tracing::warn!(
                        content_type = %call.media_type,
                        bytes = template.len(),
                        %reason,
                        "the integration request's mapping template is not one this emulator \
                         renders"
                    );
                    UnservedIntegration {
                        refusal: unrenderable_request_refusal(&inputs),
                        reason: super::UNABLE_TO_TRANSFORM_REQUEST.to_string(),
                    }
                })
        }
        RequestMapping::PassedThrough => Ok(MappedBody {
            payload: call.inputs.payload.clone().unwrap_or_default(),
            overrides: mapping_template::Overrides::default(),
            carried_in: stated,
        }),
        RequestMapping::Unsupported => Err(UnservedIntegration {
            refusal: UNSUPPORTED_MEDIA_TYPE,
            reason: format!(
                "no integration request template maps {}, and the integration's \
                 passthroughBehavior does not pass an unmapped body through",
                call.media_type
            ),
        }),
    }
}

/// `mapped` with everything the request template STATED about the integration request's
/// parameters applied over it.
///
/// An override is final: it REPLACES whatever the integration's own `requestParameters` mapped
/// onto that name — a header the caller's request had mapped onto it carries the overriding
/// value alone — and a name nothing mapped is carried by the override on its own. The three
/// locations are the ones an override names, and they are the same three
/// `Integration$requestParameters` maps onto, so an overridden parameter travels exactly where
/// a mapped one does: a header name is compared case-insensitively, as a header name is, and a
/// query-string name as it is written.
fn overridden(mapped: &mut MappedRequest, overrides: &mapping_template::Overrides) {
    for (name, value) in &overrides.header {
        mapped
            .headers
            .retain(|(carried, _)| !carried.eq_ignore_ascii_case(name));
        mapped.headers.push((name.clone(), value.clone()));
    }
    for (name, value) in &overrides.querystring {
        mapped.querystring.retain(|(carried, _)| carried != name);
        mapped.querystring.push((name.clone(), value.clone()));
    }
    for (name, value) in &overrides.path {
        mapped.path.insert(name.clone(), value.clone());
    }
}
