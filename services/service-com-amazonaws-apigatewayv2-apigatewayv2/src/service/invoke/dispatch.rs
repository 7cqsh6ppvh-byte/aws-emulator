// SPDX-License-Identifier: CC0-1.0

//! Step 7 of an invoke: the route's INTEGRATION.
//!
//! `super::invoke` resolves the api, the stage, the deployment, the route and its
//! authorization, and then the route's integration decides the response. This module is
//! that last step.
//!
//! What each `IntegrationType` an HTTP api admits is:
//!
//! * `AWS_PROXY` naming no `IntegrationSubtype` is the LAMBDA PROXY integration — "for
//!   integrating the route or method request with the Lambda function-invoking action with
//!   the client request passed through as-is" (`Integration$IntegrationType`). The client
//!   request is passed through as the event the function's payload format defines
//!   ([`super::proxy_event`]), the function is RUN ([`super::lambda`]) through Lambda's own
//!   modelled `Invoke` over the in-process transport `OperationContext::callback` hands a
//!   handler, and its answer is read back as the response that format defines
//!   ([`super::proxy_response`]);
//! * `AWS_PROXY` naming an `IntegrationSubtype` is a first-class SERVICE ACTION ("Specifies
//!   the AWS service action to invoke"), which is not a function to run: the gateway itself
//!   calls that action, with the parameters the integration's `RequestParameters` map out of
//!   the request and under the role its `CredentialsArn` names
//!   ([`super::service_action`]);
//! * `HTTP_PROXY` is "for integrating the route or method request with an HTTP endpoint,
//!   with the client request passed through as-is", so it is a HOP ([`super::http_proxy`]):
//!   the gateway builds a request of its own at that endpoint, carrying the client's method,
//!   body, query string and headers, with the hop-identifying fields the gateway itself states
//!   — its own `Via`, and none of the client's `X-Forwarded-For` claim — and the endpoint's
//!   answer is what the client reads. The hop is performed where THIS plane serves that
//!   endpoint itself ([`super::serves_this_plane`]), by handing the request back to this
//!   plane's own serving, which opens no connection and dials no address a stored
//!   configuration named. Every other endpoint is a URI the CALLER can reach, and this
//!   emulator makes no request of its own to one — a forward target a `CreateIntegration`
//!   chooses is exactly what must not become a request this process makes, and the caller's
//!   own credential must not travel to one — so the caller is sent there instead:
//!   `307 Temporary Redirect` to the upstream, the redirect that preserves the request's
//!   method and body (RFC 7231 §6.4.7), so the client makes exactly the request the gateway
//!   would have forwarded and nothing about that endpoint's answer is invented;
//! * `AWS`, `HTTP` and `MOCK` are not an HTTP api's: `MOCK` "is not permitted for APIs with
//!   a protocol type of HTTP", and the two non-proxy types take request and response
//!   templates a WebSocket api's integration carries.
//!
//! # The statuses this step answers
//!
//! * the backend's own, for a backend that answered;
//! * `500` `{"message":"Internal Server Error"}` for the whole class "the integration
//!   produced no response" — a function that raised, a function the gateway could not
//!   invoke, a function whose own resource policy admits the gateway no invocation, an answer
//!   the payload format cannot be read as, a route with nothing behind it, or an integration
//!   this emulator cannot perform. The reason is logged, never told to the caller, which is
//!   what API Gateway does;
//! * `503` `{"message":"Service Unavailable"}` for an integration that RAN and had not
//!   answered within its own `TimeoutInMillis` — "custom timeout … between 50 and 30,000
//!   milliseconds for HTTP APIs" — which is a different class from one that answered badly
//!   and is why the deadline is applied to the run itself.
//!
//! * the ANSWER OF THE SERVICE for a first-class service action that service refused — its
//!   own status, the error shape it named and the text it stated, relayed: such an
//!   integration is the caller reaching that service through the api, so a refusal it earned
//!   is told to it as the service stated it ([`super::service_action`]);
//! * `429` `{"message":"Too Many Requests"}` for a request the serving stage's
//!   `RouteSettings` throttle ([`throttle`], [`crate::state::route_throttle`]);
//! * `400` `{"message":"Bad Request"}` for a request that does not carry what a first-class
//!   service-action integration's mapping selects for a parameter its action REQUIRES: the
//!   mapping is the api's own configuration and the request is what failed to satisfy it, so
//!   the refusal is the caller's rather than the "produced no response" class, and no action
//!   is performed for it;
//! * the `307` above for an `HTTP_PROXY` upstream this emulator serves nothing at, which is
//!   the caller's to reach.
//!
//! The stage's own variables are interpolated into the integration's `IntegrationUri`
//! before the backend is addressed, for EVERY type: "you can use API Gateway stage variables
//! … as part of an HTTP integration URL" and as part of the function a Lambda integration
//! names, which is what lets one api reach a different backend per stage. A reference the
//! stage carries no variable for names no backend at all, so it is the "produced no
//! response" class rather than a call to a URI carrying an unresolved reference.
//!
//! Beside the answer, this step reports what only the step that CALLED the backend can know
//! ([`Reported`]): how long that backend took to answer the invocation the gateway relayed to
//! it — the one the stage's backend-latency series is published from
//! ([`super::request_metrics`]) — the status the call to it answered with, and what an
//! authorizer in front of the route published about the caller. The stage's access-log record
//! reports all three ([`super::access_logs`]).
//!
//! The answer a BACKEND gave is then transformed by the integration's own
//! `ResponseParameters` before the client reads it ([`response_parameters`]) — "you use
//! response parameters to transform the HTTP response from a backend integration before
//! returning the response to clients" — which is why that step is applied where a backend
//! answered and not to a refusal the gateway itself decided.
//!
//! The REQUEST a backend receives is transformed the same way, by the integration's own
//! `RequestParameters` ([`request_parameters`]) — "a key-value map specifying how to transform
//! HTTP requests before sending them to the backend" — applied once, here, so the event a
//! Lambda proxy integration is handed and the message an `HTTP_PROXY` integration forwards
//! both state the mapped request.

/// The serving stage's throttle, metered around the answer this step produces.
mod throttle;

use std::time::Duration;

use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::Value;
use smithy_server_runtime::OperationContext;

use super::super::data_plane::{
    json_response, resolve_path_variables, resolve_stage_variables, UNPLACEABLE_STATUS,
};
use super::lambda::{self, Unreached};
use super::proxy_event::{self, Invocation, ProxyRequest};
use super::proxy_response;
use super::request_authorizer::{self, Outcome};
use super::request_parameters;
use super::response_parameters;
use super::service_action::{self, Unperformed};
use super::{http_proxy, private_integration, INTERNAL_MESSAGE};
use crate::state::route_throttle::Limits;
use crate::state::{Authorizer, Integration};

/// The status an integration that ran and did not answer in time is refused with, and the
/// sentence it carries — the status's own reason phrase (RFC 7231 §6.6.4), the convention
/// every sentence this endpoint answers follows.
const UNAVAILABLE_STATUS: u16 = 503;
const UNAVAILABLE_MESSAGE: &str = "Service Unavailable";

/// The status a request that cannot satisfy its route's own parameter mapping is refused
/// with, and the sentence it carries — the same reason-phrase convention (RFC 7231 §6.5.1).
const BAD_REQUEST_STATUS: u16 = 400;
const BAD_REQUEST_MESSAGE: &str = "Bad Request";

/// Everything step 7 needs, read out of the store while it was locked: the request as the
/// backend will see it, the invocation's own facts, the integration to perform, and the
/// authorizer whose decision is still owed.
/// It is OWNED rather than borrowed because the integration is performed with no store lock
/// held: one caller's backend must not stall another caller's request.
pub struct Dispatch {
    /// The request, as the event or the forwarded message states it.
    pub request: ProxyRequest,
    /// What the gateway knows about this invocation.
    pub invocation: Invocation,
    /// The integration the matched route targets, or `None` for a route that targets none —
    /// which has nothing to call at all.
    pub integration: Option<Integration>,
    /// The `REQUEST` authorizer in front of the route and the identity-source values its
    /// decision is about, for a route one gates.
    pub authorizer: Option<(Authorizer, Vec<String>)>,
    /// The throttle the serving stage's `RouteSettings` meter this route with, for a route
    /// the stage states a limit for.
    pub throttle: Option<Limits>,
    /// The route key, for the log lines below.
    pub route_key: String,
}

/// What only the step that CALLED the backend can report about one invoke, beside the answer
/// itself.
///
/// Every member is `None`/absent for a request that did not get that far, which is what a
/// reader of it reports as the value it has none for: a stage's access-log record renders an
/// unresolved `$context` variable as the placeholder rather than as a value invented for it.
#[derive(Debug, Clone, Default)]
pub struct Reported {
    /// How long the backend took to answer, for a request one answered.
    ///
    /// `None` for a request whose backend ANSWERED NOTHING — one refused before any backend
    /// was reached (the authorizer's decision, the stage's throttle, a mapping the request
    /// cannot satisfy), one whose route names an `HTTP_PROXY` upstream this emulator serves
    /// nothing at, so the caller is sent there and no backend of this process was reached at
    /// all, and one whose backend was invoked and never answered. That is the reading
    /// `IntegrationLatency` is published by
    /// ([`crate::service::metrics::INTEGRATION_LATENCY_METRIC`]): it measures the time between
    /// the gateway relaying the request and the backend's answer reaching it, so only a
    /// relayed invocation the backend answered has one.
    pub integration_latency: Option<Duration>,
    /// The status the CALL to the backend was answered with, for a request one answered.
    ///
    /// It is the status of the call the gateway made, not of what the gateway then answers the
    /// client: for a Lambda proxy integration it is the status `Invoke` answered the gateway
    /// with — Lambda answered the invocation, whatever the function's own payload asks the
    /// gateway to answer the client with — and for an integration that relays another
    /// endpoint's answer it is the status that endpoint gave. `None` for every request no
    /// backend answered, exactly as the latency beside it is.
    pub integration_status: Option<u16>,
    /// The id the service that PERFORMED the integration reported for the call the gateway
    /// made to it — for a Lambda proxy integration the request id Lambda answered the
    /// invocation under, and for a hop into an endpoint of this plane the id that endpoint
    /// named its own request by.
    ///
    /// It is the id of THAT call, not of this request, which is what lets a client join a
    /// record of this api to the invocation record of its backend. `None` for a call whose
    /// backend reported no id, exactly as the two above are for a request no backend answered.
    pub integration_request_id: Option<String>,
    /// The `context` a `REQUEST` authorizer returned with its decision, for a request one
    /// decided, and the principal it identified.
    ///
    /// The same values the integration's own event carries ([`Invocation`]), because they are
    /// what that one authorizer published about this one request.
    pub authorizer_context: Option<Value>,
    pub authorizer_principal: Option<String>,
}

/// What step 7 produced: the answer the caller is told, and what the call to the route's
/// backend reported ([`Reported`]).
pub struct Performed {
    /// The answer, as the caller reads it.
    pub response: RtResponse,
    /// What the call to the backend reported.
    pub reported: Reported,
}

impl Performed {
    /// An answer this step decided WITHOUT a backend answering it, which has nothing of a
    /// backend's to report.
    pub fn gateway(response: RtResponse) -> Self {
        Self {
            response,
            reported: Reported::default(),
        }
    }
}

/// Perform the authorizer's decision and then the route's integration.
///
/// `hop` is how many `HTTP_PROXY` integrations of this plane's OWN endpoints this request has
/// already been forwarded through ([`super::FIRST_HOP`] for a request a client made), which is
/// what bounds a configuration that forwards in a circle ([`MAX_FORWARDED_HOPS`]).
pub async fn perform<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    dispatch: Dispatch,
    hop: u8,
) -> Performed {
    // What the backend reported is written by the ONE step that relayed the request to it and
    // read its answer, which is why it is written through here rather than returned up each of
    // the refusals below: every one of those is an answer no backend gave.
    let mut reported = Reported::default();
    let response = answered(engine, ctx, dispatch, hop, &mut reported).await;
    Performed { response, reported }
}

/// The answer itself, recording into `reported` what the call to the backend said.
async fn answered<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    mut dispatch: Dispatch,
    hop: u8,
    reported: &mut Reported,
) -> RtResponse {
    if let Some((authorizer, identity)) = dispatch.authorizer.clone() {
        let method = dispatch.request.method.clone();
        match request_authorizer::decide(
            engine,
            ctx,
            &authorizer,
            &dispatch.request,
            &dispatch.invocation,
            &identity,
            &method,
        )
        .await
        {
            Outcome::Refused(response) => return *response,
            Outcome::Allowed(decided) => {
                dispatch.invocation.authorizer_context = decided.context;
                dispatch.invocation.authorizer_principal = decided.principal_id;
                // What the authorizer published reaches the integration's event AND the
                // stage's record, so both report the one decision this request was admitted
                // by.
                reported.authorizer_context = dispatch.invocation.authorizer_context.clone();
                reported.authorizer_principal =
                    dispatch.invocation.authorizer_principal.clone();
            }
        }
    }
    let Some(integration) = dispatch.integration.clone() else {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "the matched route targets no integration of this api, so it has nothing to call"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    };
    // The throttle is metered once the route's authorization — including the authorizer's
    // own decision above — has admitted the request, and before anything the route fronts is
    // reached. The submission stays in flight for the rest of this function: the burst the
    // stage states is what the requests arriving TOGETHER at this route may draw ahead of its
    // rate, so what the throttle admits depends on which of them are still being answered.
    let submission = throttle::metered(engine, &dispatch);
    if let Some(refusal) = submission
        .as_ref()
        .and_then(throttle::Submission::refusal)
    {
        return refusal;
    }
    // A first-class service action names what it invokes ITSELF, so it is reached before a
    // backend URI is resolved: such an integration carries none at all.
    if let Some(subtype) = crate::state::service_action_subtype(
        &integration.integration_type,
        integration.integration_subtype.as_deref(),
    ) {
        return service_action(engine, ctx, &dispatch, &integration, subtype, reported).await;
    }
    let Some(upstream) = resolved_uri(&dispatch, &integration) else {
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    };
    // The request the BACKEND receives is this integration's own `RequestParameters` applied
    // to the one that arrived — "a key-value map specifying how to transform HTTP requests
    // before sending them to the backend" ([`request_parameters`]) — so both legs below state
    // the mapped request: the event a Lambda proxy integration is handed, and the message an
    // `HTTP_PROXY` integration forwards. The route was matched above, on the path the CLIENT
    // sent, so no mapping of it can change which route serves the request; a subtype
    // integration's parameters are a different language and were reached above.
    let mapped_path = request_parameters::transformed(
        &mut dispatch.request,
        &integration.request_parameters,
        &dispatch.invocation,
    );
    if crate::state::is_lambda_proxy_integration(
        &integration.integration_type,
        integration.integration_subtype.as_deref(),
    ) {
        return lambda_proxy(ctx, &dispatch, &integration, &upstream, reported).await;
    }
    if integration.integration_type == crate::state::HTTP_PROXY_INTEGRATION_TYPE {
        return http_proxy_hop(
            engine,
            ctx,
            &dispatch,
            &integration,
            &upstream,
            mapped_path.as_deref(),
            hop,
            reported,
        )
        .await;
    }
    ::tracing::warn!(
        api_id = %dispatch.request.api_id,
        stage = %dispatch.request.stage_name,
        route_key = %dispatch.route_key,
        integration_type = %integration.integration_type,
        integration_subtype = ?integration.integration_subtype,
        "the route's integration names a backend this emulator cannot call, so the request \
         is answered as an integration that produced no response"
    );
    json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None)
}

/// The answer for an invoke served from a seam that carries no in-process transport: the
/// Lambda proxy integration cannot be performed from there, so the class it falls into is
/// reported.
///
/// A route whose authorization is still OWED is refused here whatever it fronts: the decision
/// a `REQUEST` authorizer owes is the only credential check in front of such a route, and it
/// is a call this seam has no transport to make — so the request is answered as an invoke
/// nothing could be performed for, rather than served past a gate nothing evaluated. Every
/// other route is unchanged: the throttle is metered, and an `HTTP_PROXY` upstream is answered
/// with the `307` that sends the caller there, which from here is the answer for EVERY upstream
/// — forwarding the request into this plane's own serving performs the route's integration,
/// which is what this seam has no transport for.
pub fn unperformable<Eng: Send + Sync + 'static>(engine: &Eng, dispatch: &Dispatch) -> Performed {
    if dispatch.authorizer.is_some() {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "refusing an invoke of a route a REQUEST authorizer gates: this seam carries no \
             transport to ask the authorizer for its decision, so the request is not served"
        );
        return Performed::gateway(json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None));
    }
    let submission = throttle::metered(engine, dispatch);
    if let Some(refusal) = submission
        .as_ref()
        .and_then(throttle::Submission::refusal)
    {
        return Performed::gateway(refusal);
    }
    if dispatch.authorizer.is_some() {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "this invoke is being served from a seam that carries no in-process transport, so \
             the route's authorizer could not decide about it and nothing of the route is \
             answered"
        );
        return Performed::gateway(json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None));
    }
    if let Some(integration) = dispatch.integration.as_ref() {
        if integration.integration_type == crate::state::HTTP_PROXY_INTEGRATION_TYPE {
            if let Some(upstream) = resolved_uri(dispatch, integration) {
                return Performed::gateway(http_proxy::sent_to_the_upstream(&upstream));
            }
        }
    }
    ::tracing::warn!(
        api_id = %dispatch.request.api_id,
        stage = %dispatch.request.stage_name,
        route_key = %dispatch.route_key,
        "this invoke is being served from a seam that carries no in-process transport, so \
         the route's integration was not performed"
    );
    Performed::gateway(json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None))
}

/// The integration's `IntegrationUri` resolved FOR THIS REQUEST: THIS stage's variables
/// interpolated and the matched route's path parameters substituted, or `None` when it names
/// a variable the stage does not carry (or resolves past the length the member may hold),
/// which names no backend at all. `None` also for an integration carrying no URI, which
/// likewise names none.
///
/// The two references are different languages and are resolved by their own readers: the
/// stage's variables are `${stageVariables.<name>}` — the api's configuration of which
/// backend each stage reaches — and the route's path variables are `{<name>}`, so a URI
/// naming one reaches the backend path the REQUEST's own path names. A URI carrying neither
/// — a Lambda function's ARN, a plain endpoint — resolves to itself.
fn resolved_uri(dispatch: &Dispatch, integration: &Integration) -> Option<String> {
    let uri = integration
        .integration_uri
        .as_deref()
        .map(str::trim)
        .filter(|uri| !uri.is_empty())?;
    let resolved = resolve_stage_variables(uri, &dispatch.request.stage_variables);
    if resolved.is_none() {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "this route's integration URI names a stage variable this stage does not carry, \
             or resolves past the length its member may hold, so it resolves to no backend"
        );
    }
    let addressed =
        resolve_path_variables(resolved.as_deref()?, &dispatch.request.path_parameters());
    if addressed.is_none() {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "this route's integration URI resolves past the length its member may hold once \
             the request's path parameters are substituted, so it resolves to no backend"
        );
    }
    addressed
}

/// The deadline the integration gives its backend: its own `TimeoutInMillis`, which the
/// create and update of an integration bound to the window the member declares, so the
/// stored value is always a duration.
fn deadline(integration: &Integration) -> Duration {
    Duration::from_millis(u64::try_from(integration.timeout_in_millis.max(0)).unwrap_or_default())
}

/// How many `HTTP_PROXY` integrations of THIS plane's own endpoints one invoke may be
/// forwarded through.
///
/// An integration whose upstream names the very stage it is reached at — or two that name
/// each other — would otherwise re-enter this plane's serving for ever, so the chain is cut
/// once it reaches this many hops, as the "produced no response" class every other
/// integration this gateway cannot perform falls into. API Gateway publishes no hop count, so
/// this is the emulator's own bound and is deliberately small: a front api in front of a
/// backend one is one hop. The bound is checked where the hop would be MADE, because that is
/// where the circle would be closed.
pub(super) const MAX_FORWARDED_HOPS: u8 = 4;

/// Serve the route with its `HTTP_PROXY` integration — "for integrating the route or method
/// request with an HTTP endpoint, with the client request passed through as-is".
///
/// Where this plane itself serves the upstream the integration resolved
/// ([`super::serves_this_plane`]), the hop is PERFORMED: the message the gateway forwards
/// carries the client's request with the gateway's own hop fields on it
/// ([`http_proxy::forwarded_request`]) and is handed back to this plane's own serving
/// ([`super::served_hop`]) — no connection is opened, no name is resolved and no address a
/// stored configuration named is dialled — so what the client reads is the answer that
/// upstream's own records produced, and the integration's `ResponseParameters` transform it
/// like any other backend's answer.
///
/// `mapped_path` is the path an `overwrite:path` entry of the integration's own
/// `RequestParameters` put on the request ([`request_parameters`]), which is the path the
/// forwarded message is addressed at in place of the one the upstream names.
///
/// Every OTHER upstream is a URI the CALLER can reach and this emulator makes no request of
/// its own to one, so the caller is sent there instead ([`http_proxy::sent_to_the_upstream`]).
/// The same answer covers a stored upstream that names no address a request can be made at,
/// where there is no hop to perform at all.
#[allow(clippy::too_many_arguments)]
async fn http_proxy_hop<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    dispatch: &Dispatch,
    integration: &Integration,
    upstream: &str,
    mapped_path: Option<&str>,
    hop: u8,
    reported: &mut Reported,
) -> RtResponse {
    // A PRIVATE integration is not an open hop at all: what it names is a resource of this
    // account behind a VPC link, so the request is DELIVERED to the address the service that
    // owns that resource publishes for it and the backend's own answer is what the caller
    // reads ([`private_integration`]).
    if private_integration::is_private(integration) {
        return private_delivery(
            engine, ctx, dispatch, integration, upstream, mapped_path, hop, reported,
        )
        .await;
    }
    let Some(forwarded) =
        http_proxy::forwarded_request(&dispatch.request, integration, upstream, mapped_path)
            .filter(|forwarded| super::serves_this_plane(engine, forwarded))
    else {
        ::tracing::info!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "sending the caller to this route's HTTP_PROXY upstream: this emulator serves \
             nothing at that address, so it makes no request of its own to it"
        );
        return http_proxy::sent_to_the_upstream(upstream);
    };
    if hop >= MAX_FORWARDED_HOPS {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            hops = MAX_FORWARDED_HOPS,
            "this request has been forwarded through as many HTTP_PROXY integrations of this \
             emulator's own endpoints as one invoke may be, so it is not forwarded further"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    }
    // MEASURED from the hop being made: the upstream ANSWERED, whatever its answer was worth,
    // while an upstream that had not answered when the integration's own deadline elapsed has
    // no latency to report — the same reading every other backend of this plane is measured
    // by.
    let relayed = ::std::time::Instant::now();
    let answered = ::tokio::time::timeout(
        deadline(integration),
        super::served_hop(engine, &forwarded, ctx, hop.saturating_add(1)),
    )
    .await;
    let Ok(answered) = answered else {
        ::tracing::info!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "refusing an invoke: this route's HTTP_PROXY upstream did not answer within the \
             integration's timeout"
        );
        return json_response(UNAVAILABLE_STATUS, UNAVAILABLE_MESSAGE, None);
    };
    reported.integration_latency = Some(relayed.elapsed());
    // The status the UPSTREAM answered the forwarded request with, read before the
    // integration's own `ResponseParameters` transform it: the integration's status is the
    // answer that endpoint gave this gateway, and the id it named its own request by is the
    // id of the call this integration made.
    reported.integration_status = Some(answered.status().as_u16());
    reported.integration_request_id = answered
        .headers()
        .get(super::GATEWAY_REQUEST_ID_HEADER)
        .map(str::to_string);
    response_parameters::transformed(
        answered,
        &integration.response_parameters,
        &response_parameters::Call {
            request: &dispatch.request,
            invocation: &dispatch.invocation,
        },
    )
}

/// Serve the route with its PRIVATE integration: the client's message delivered through the
/// VPC link its `ConnectionId` names to the backend its `IntegrationUri` names, and that
/// backend's own answer out.
///
/// `ConnectionType` `VPC_LINK` is "for private connections between API Gateway and resources
/// in a VPC", and an `HTTP_PROXY` integration passes "the client request … through as-is" and
/// answers with the endpoint's own response — so such a route is a DELIVERY: where the backend
/// is reached is resolved through the service that owns the resource the URI names
/// ([`private_integration::backend_url`]), the message the gateway would forward is carried
/// there over the in-process transport, and the status, headers and body the caller reads are
/// the backend's.
///
/// The three ways a delivery produces nothing are the classes every other integration of this
/// plane has: a precondition the configuration does not satisfy — a link the account does not
/// hold, one that carries no traffic yet, a listener nothing resolves — and a backend that
/// answered nothing at all are the "produced no response" class; one that had not answered
/// when the integration's own `TimeoutInMillis` elapsed is the timeout.
///
/// `hop` counts the forwards this request has already been through, and the delivery is bound
/// by the same [`MAX_FORWARDED_HOPS`] an open hop is: a backend of this emulator that led back
/// to an api of this plane would otherwise re-enter its serving with nothing counting the
/// circle.
#[allow(clippy::too_many_arguments)]
async fn private_delivery<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    dispatch: &Dispatch,
    integration: &Integration,
    upstream: &str,
    mapped_path: Option<&str>,
    hop: u8,
    reported: &mut Reported,
) -> RtResponse {
    if hop >= MAX_FORWARDED_HOPS {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            hops = MAX_FORWARDED_HOPS,
            "this request has been forwarded through as many integrations of this emulator's \
             own endpoints as one invoke may be, so it is not delivered further"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    }
    let backend =
        private_integration::backend_url(engine, ctx, &dispatch.request, integration, upstream)
            .await;
    let Some(forwarded) = backend.as_deref().and_then(|backend| {
        http_proxy::forwarded_request(&dispatch.request, integration, backend, mapped_path)
    }) else {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "this route's private integration reaches no backend, so the request is answered \
             as an integration that produced no response"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    };
    // MEASURED from the delivery being made, exactly as every other backend of this plane is.
    let relayed = ::std::time::Instant::now();
    let answered = ::tokio::time::timeout(
        deadline(integration),
        private_integration::delivered(ctx, forwarded, hop.saturating_add(1)),
    )
    .await;
    let Ok(answered) = answered else {
        ::tracing::info!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            "refusing an invoke: this route's private integration did not answer within the \
             integration's timeout"
        );
        return json_response(UNAVAILABLE_STATUS, UNAVAILABLE_MESSAGE, None);
    };
    let Some(answered) = answered else {
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    };
    reported.integration_latency = Some(relayed.elapsed());
    // The status the BACKEND answered the delivered request with, read before the
    // integration's own `ResponseParameters` transform it.
    reported.integration_status = Some(answered.status().as_u16());
    reported.integration_request_id = answered
        .headers()
        .get(super::GATEWAY_REQUEST_ID_HEADER)
        .map(str::to_string);
    response_parameters::transformed(
        answered,
        &integration.response_parameters,
        &response_parameters::Call {
            request: &dispatch.request,
            invocation: &dispatch.invocation,
        },
    )
}

/// Serve the route with its Lambda proxy integration: the event in, the function run, its
/// answer out.
async fn lambda_proxy(
    ctx: &OperationContext<'_>,
    dispatch: &Dispatch,
    integration: &Integration,
    upstream: &str,
    reported: &mut Reported,
) -> RtResponse {
    let payload_format = integration
        .payload_format_version
        .as_deref()
        .map(str::trim)
        .filter(|version| !version.is_empty())
        .unwrap_or(proxy_event::PAYLOAD_FORMAT_2_0)
        .to_string();
    if !proxy_response::is_known_format(&payload_format) {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            route_key = %dispatch.route_key,
            payload_format = %payload_format,
            "this route's integration names a payload format version this gateway cannot \
             state an event in"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    }
    let Some(target) = lambda::function_target(upstream) else {
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            route_key = %dispatch.route_key,
            "this route's AWS_PROXY integration names no Lambda function to invoke"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    };
    let event = if payload_format == proxy_event::PAYLOAD_FORMAT_2_0 {
        proxy_event::event_2_0(&dispatch.request, &dispatch.invocation)
    } else {
        proxy_event::event_1_0(&dispatch.request, &dispatch.invocation)
    };
    // The gateway invokes the function as ITS OWN service principal, so the grant that
    // admits the invocation is the function's resource-based policy, narrowed to the route
    // this request was served by. An invocation it does not admit is never made, and the
    // route falls into the "produced no response" class — which is what makes a stripped
    // `lambda:InvokeFunction` permission fail the route closed instead of serving it.
    let source_arn = request_authorizer::route_arn(&dispatch.request, &dispatch.request.method);
    if !lambda::invocation_admitted(ctx.callback(), &target, &source_arn).await {
        ::tracing::info!(
            api_id = %dispatch.request.api_id,
            stage = %dispatch.request.stage_name,
            route_key = %dispatch.route_key,
            function = %target.arn,
            "refusing an invoke: this route's function allows the gateway no invocation for \
             it, so none was made"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    }
    let payload = match serde_json::to_vec(&event) {
        Ok(payload) => payload,
        Err(error) => {
            ::tracing::warn!(
                api_id = %dispatch.request.api_id,
                route_key = %dispatch.route_key,
                %error,
                "the proxy event for this request could not be stated, so the function was \
                 not invoked"
            );
            return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
        }
    };
    // MEASURED from the invocation being relayed to the function: a run that ANSWERED has a
    // latency to report, whatever its answer was worth — a handler that raised answered with
    // Lambda's own error document, and a reply this payload format cannot be read as is still
    // a reply the backend gave — while a function the invocation never reached, and one that
    // had not answered when the integration's deadline elapsed, have none.
    let relayed = ::std::time::Instant::now();
    let ran = match lambda::invoke_function(ctx.callback(), &target, payload, deadline(integration))
        .await
    {
        Ok(ran) => {
            reported.integration_latency = Some(relayed.elapsed());
            // The status LAMBDA answered the invocation with, which is what
            // `$context.integrationStatus` reports for a Lambda proxy integration: it is the
            // status of the call the gateway made, so a run that answered carries it whatever
            // the function's own payload then asks the client to be told. The id Lambda named
            // that invocation by is the integration's own request id.
            reported.integration_status = ran.status;
            reported.integration_request_id = ran.request_id.clone();
            ran
        }
        Err(unreached) => return unanswered(dispatch, unreached),
    };
    if ran.failed() {
        // "An unhandled error is still HTTP 200" to Lambda's own caller, so the signal is
        // what tells a run that ended in an error from one that answered: the payload is
        // Lambda's error document, not a response to map.
        ::tracing::warn!(
            api_id = %dispatch.request.api_id,
            route_key = %dispatch.route_key,
            function_error = ?ran.function_error,
            "this route's function ended in an unhandled error, so the integration produced \
             no response"
        );
        return json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None);
    }
    match proxy_response::map(&ran.payload, &payload_format) {
        // The backend ANSWERED, so the integration's own `ResponseParameters` transform that
        // answer before the client reads it ([`response_parameters`]).
        Ok(response) => response_parameters::transformed(
            response,
            &integration.response_parameters,
            &response_parameters::Call {
                request: &dispatch.request,
                invocation: &dispatch.invocation,
            },
        ),
        Err(malformed) => {
            ::tracing::warn!(
                api_id = %dispatch.request.api_id,
                route_key = %dispatch.route_key,
                payload_format = %payload_format,
                reason = %malformed.reason,
                "this route's function answered something this payload format cannot be \
                 read as, so the integration produced no response"
            );
            json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None)
        }
    }
}

/// Serve the route with its first-class service-action integration: the mapped parameters
/// in, the action called under the integration's role, its own answer out
/// ([`super::service_action`]).
///
/// The classes an unperformed action falls into are the ones every other integration has,
/// plus the two only a CALLED service and a MAPPED request can report: an action that was
/// called and did not answer within the integration's own deadline is the timeout; one that
/// service ANSWERED a refusal for is that answer, relayed, because the call was served and
/// its answer is what the gateway has to report; one the REQUEST carried no required
/// parameter for is a bad request, because the mapping is the api's own and the request is
/// what failed to satisfy it; and everything else — a subtype this emulator cannot perform, a
/// mapping the action cannot be called with, a call that reached no service — is the
/// "produced no response" class. The reason is logged, never told to the caller.
async fn service_action<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    dispatch: &Dispatch,
    integration: &Integration,
    subtype: &str,
    reported: &mut Reported,
) -> RtResponse {
    // MEASURED from the action being called, like every other backend this plane relays a
    // request to: the service ANSWERED both the call it performed and the call it refused, so
    // both have a latency to report, while a call that did not answer within the integration's
    // deadline, one the request carried no required parameter for (nothing was called at all)
    // and one that reached no service have none.
    let called = ::std::time::Instant::now();
    let performed = service_action::perform(
        engine,
        ctx,
        dispatch,
        integration,
        subtype,
        deadline(integration),
    )
    .await;
    if matches!(
        &performed,
        Ok(_) | Err(Unperformed::Answered(_))
    ) {
        reported.integration_latency = Some(called.elapsed());
    }
    let unperformed = match performed {
        Ok(answered) => {
            // The status the SERVICE answered the action with, which is the status of the call
            // this integration made.
            reported.integration_status = Some(answered.status().as_u16());
            return answered;
        }
        Err(unperformed) => unperformed,
    };
    let reason = unperformed.reason();
    match &unperformed {
        Unperformed::TimedOut(_) => {
            ::tracing::info!(
                api_id = %dispatch.request.api_id,
                route_key = %dispatch.route_key,
                integration_subtype = %subtype,
                reason = %reason,
                "refusing an invoke: this route's service-action integration did not answer \
                 within its timeout"
            );
            json_response(UNAVAILABLE_STATUS, UNAVAILABLE_MESSAGE, None)
        }
        Unperformed::Answered(answered) => {
            ::tracing::info!(
                api_id = %dispatch.request.api_id,
                route_key = %dispatch.route_key,
                integration_subtype = %subtype,
                reason = %reason,
                "the service serving this route's integration refused the action, so its own \
                 answer is what the caller is told"
            );
            let relayed = answered.relayed();
            // That refusal IS the answer the call got, so it is the integration's status.
            reported.integration_status = Some(relayed.status().as_u16());
            relayed
        }
        Unperformed::Unmappable(_) => {
            ::tracing::info!(
                api_id = %dispatch.request.api_id,
                route_key = %dispatch.route_key,
                integration_subtype = %subtype,
                reason = %reason,
                "refusing an invoke: this request carries no value for a parameter this \
                 route's service-action integration maps onto the action it requires it for"
            );
            json_response(BAD_REQUEST_STATUS, BAD_REQUEST_MESSAGE, None)
        }
        Unperformed::NotPerformed(_) => {
            ::tracing::warn!(
                api_id = %dispatch.request.api_id,
                route_key = %dispatch.route_key,
                integration_subtype = %subtype,
                reason = %reason,
                "refusing an invoke: this route's service-action integration produced no \
                 response"
            );
            json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None)
        }
    }
}

/// The refusal for an invocation that produced no answer: the timeout class for a run that
/// overran the integration's own deadline, and the "produced no response" class for every
/// other way the function was not reached.
fn unanswered(dispatch: &Dispatch, unreached: Unreached) -> RtResponse {
    let timed_out = matches!(unreached, Unreached::TimedOut(_));
    let reason = unreached.reason();
    if timed_out {
        ::tracing::info!(
            api_id = %dispatch.request.api_id,
            route_key = %dispatch.route_key,
            reason = %reason,
            "refusing an invoke: this route's integration did not answer within its timeout"
        );
        return json_response(UNAVAILABLE_STATUS, UNAVAILABLE_MESSAGE, None);
    }
    ::tracing::warn!(
        api_id = %dispatch.request.api_id,
        route_key = %dispatch.route_key,
        reason = %reason,
        "refusing an invoke: this route's integration produced no response"
    );
    json_response(UNPLACEABLE_STATUS, INTERNAL_MESSAGE, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `REQUEST` authorizer in front of a route and the identity-source values its
    /// decision is about, as a [`Dispatch`] carries them.
    type Gate = (Authorizer, Vec<String>);

    /// A dispatch of one `HTTP_PROXY` route, fronted by `authorizer` or by nothing.
    fn dispatch(authorizer: Option<Gate>) -> Dispatch {
        Dispatch {
            request: ProxyRequest {
                method: "GET".to_string(),
                raw_path: "/orders".to_string(),
                route_path: "/orders".to_string(),
                route_segments: vec!["orders".to_string()],
                raw_query_string: String::new(),
                headers: crate::service::data_plane::FieldValues::new(),
                query_parameters: crate::service::data_plane::FieldValues::new(),
                body: Vec::new(),
                route_key: "GET /orders".to_string(),
                api_id: "gated".to_string(),
                stage_name: "$default".to_string(),
                stage_variables: ::std::collections::BTreeMap::new(),
                region: "us-east-1".to_string(),
                domain_name: "gated.execute-api.us-east-1.amazonaws.com".to_string(),
            },
            invocation: Invocation {
                account_id: "000000000000".to_string(),
                request_id: "0000000000000001".to_string(),
                received: ::std::time::SystemTime::UNIX_EPOCH,
                authorizer_context: None,
                authorizer_principal: None,
                admitted_jwt: None,
                iam_caller: None,
            },
            integration: Some(Integration {
                integration_type: crate::state::HTTP_PROXY_INTEGRATION_TYPE.to_string(),
                integration_uri: Some("https://origin.example.test/orders".to_string()),
                ..Integration::default()
            }),
            authorizer,
            throttle: None,
            route_key: "GET /orders".to_string(),
        }
    }

    /// RULE: a seam that cannot obtain the route's authorizer decision admits nothing — the
    /// invoke is answered as the integration that produced no response, and the upstream the
    /// integration names is not disclosed.
    #[test]
    fn a_seam_with_no_transport_answers_nothing_of_an_authorizer_gated_route() {
        let engine = engine::InMemoryEngine::new();
        // The rows differ along whether a `REQUEST` authorizer fronts the route, which is the
        // one thing this seam cannot weigh: its decision is itself an invocation.
        let gate = (
            Authorizer {
                authorizer_type: crate::state::AUTHORIZER_TYPE_REQUEST.to_string(),
                ..Authorizer::default()
            },
            vec!["opaque-token".to_string()],
        );
        let cases: [(&str, Option<Gate>, u16); 2] = [
            ("a route a REQUEST authorizer fronts", Some(gate), UNPLACEABLE_STATUS),
            // The control: an open route is still sent to its upstream from here.
            ("an open route", None, 307),
        ];
        for (case, authorizer, expected) in cases {
            let performed = unperformable(&engine, &dispatch(authorizer));
            let status = performed.response.status().as_u16();
            assert_eq!(
                status, expected,
                "case {case:?}: expected {expected}, got {status}"
            );
            let location = performed.response.headers().get("location");
            let disclosed = if expected == UNPLACEABLE_STATUS {
                None
            } else {
                Some("https://origin.example.test/orders")
            };
            assert_eq!(
                location, disclosed,
                "case {case:?}: expected the upstream {disclosed:?} in Location, got \
                 {location:?}"
            );
        }
    }
}
