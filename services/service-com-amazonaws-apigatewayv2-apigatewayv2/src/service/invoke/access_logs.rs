// SPDX-License-Identifier: CC0-1.0

//! What a stage LOGS about a request it served: the access-log record its own
//! `AccessLogSettings` ask for.
//!
//! `Stage$AccessLogSettings` carries the `DestinationArn` ("the ARN of the CloudWatch Logs
//! log group to receive access logs") and the `Format` ("a single line format of the access
//! logs of data, as specified by selected `$context` variables. The format must include at
//! least `$context.requestId`"), so a stage carrying both writes ONE record per request a
//! ROUTE of it served — the request's own `$context.routeKey` is part of the record — into
//! the group that ARN names. A request that matched no route of the deployment the stage
//! serves is refused by the api ahead of its routing, so no route served it and no record is
//! written for it; a request a route DID serve is recorded whatever it was answered with,
//! including one the api itself refused after routing it.
//!
//! The rendering and the write are `service_common`'s: the REST plane of API Gateway
//! configures and renders access logging the same way, so one format cannot be rendered two
//! ways. What this module owns is the one thing that plane cannot know — which `$context`
//! values an HTTP api's records produce for a call ([`context_of`]).
//!
//! An HTTP api needs no account-level CloudWatch role for this: that role is the REST
//! plane's own account setting (`apigateway`'s `Account$cloudwatchRoleArn`), and an HTTP
//! api's stage delivers through the service-linked role AWS creates for it, so the stage's
//! own configuration is the whole condition here.
//!
//! The record names the request by the id the RESPONSE reported ([`super::serve`] mints it
//! and the invocation's own event carries it), which is what lets a client join the answer
//! it holds to the record of it.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use super::{RtRequest, RtResponse};
use smithy_server_runtime::OperationContext;

/// The lowest status that IS an error, which is what `$context.error.message` is about: the
/// 4xx and 5xx classes RFC 9110 defines as the client-error and server-error classes.
///
/// Shared with the WEBSOCKET plane's own records
/// ([`crate::service::websocket::access_logs`]): one reading of which statuses carry an error
/// to name, for both planes' records.
pub(crate) const FIRST_ERROR_STATUS: u16 = 400;

/// The request header the caller's user agent travels in, which `$context.identity.userAgent`
/// reports.
const USER_AGENT_HEADER: &str = "user-agent";

/// The address a request reached this emulator from — the ONE owner of that reading for this
/// data plane ([`super::proxy_event::LOOPBACK_SOURCE_IP`], which the invocation's own event
/// reports), so a stage's record and the event it served cannot drift apart.
use super::proxy_event::LOOPBACK_SOURCE_IP;

/// Deliver the access-log record the stage this request reached asks for.
///
/// Called from the ONE seam that serves this data plane with the response in hand: a record
/// is about a request that was ANSWERED, so its status, its size and the latency of
/// answering it are part of the record and cannot be known before then.
///
/// Nothing here can fail the request: the stage has already answered, so a delivery that
/// could not be made is traced by `service_common` and nothing else.
pub(super) async fn delivered<Eng: Send + Sync + 'static>(
    engine: &Eng,
    req: &RtRequest,
    ctx: &OperationContext<'_>,
    request_id: &str,
    response: &RtResponse,
    latency: Duration,
    reported: &super::dispatch::Reported,
) {
    let Some(planned) = planned(engine, req, request_id, response, latency, reported) else {
        return;
    };
    ::service_common::api_gateway_access_logs::delivered(
        ctx,
        &planned.region,
        &planned.log_group,
        &planned.log_stream,
        std::slice::from_ref(&planned.record),
    )
    .await;
}

/// One record to deliver: where it goes and what it says.
#[derive(Debug)]
struct Planned {
    /// The Region the api's own endpoint names, which is where its log groups live.
    region: String,
    log_group: String,
    log_stream: String,
    record: String,
}

/// The record this request leaves behind, read under ONE shared read of the store, which is
/// RELEASED before the delivery is made: a write into another service is a call, and no lock
/// of this service's is held while another service answers.
///
/// `None` when nothing is logged at all: a request that reached no stage of an api this
/// service holds, a stage carrying no `AccessLogSettings`, a destination that names no
/// log group (a Kinesis Data Firehose delivery stream), and a request that matched no ROUTE
/// of the deployment the stage serves — the api refused that one ahead of its routing, so no
/// route of the stage served it and the stage leaves no record of it.
fn planned<Eng: Send + Sync + 'static>(
    engine: &Eng,
    req: &RtRequest,
    request_id: &str,
    response: &RtResponse,
    latency: Duration,
    reported: &super::dispatch::Reported,
) -> Option<Planned> {
    let state = crate::state::service_state(engine)?;
    let store = state.lock();
    let resolved = super::resolve(&store, &super::Addressed::of_request(req))?;
    let api = resolved.api;
    let (stage, route) = super::routed_target(api, &resolved.invoke_path)?;
    let settings = stage.access_log_settings.as_ref()?;
    let destination = settings.destination_arn.as_deref()?;
    let format = settings.format.as_deref()?;
    let log_group = ::service_common::api_gateway_access_logs::destination_log_group(destination)?;
    // WHICH route of the deployment served the request, which is both `$context.routeKey`
    // and the condition for a record existing at all: a record is about a request a route of
    // the stage SERVED, so a request that matched none leaves none.
    let route_key = stage
        .deployment_id
        .as_deref()
        .and_then(|deployment_id| api.deployments.get(deployment_id))
        .and_then(|deployment| {
            super::matching_route(
                &deployment.configuration.routes,
                req.method(),
                &route,
            )
        })
        .map(|route| route.route_key.clone())?;
    let context = context_of(
        api,
        &stage.stage_name,
        // WHAT the front door this request arrived at was addressed at, which is what
        // `$context.path` reports — the same value the invocation's own event carries
        // ([`super::reported_path`]): the stage's invoke path for a request made on the api's
        // own endpoint, and the path the client wrote for one made on a custom domain name. The
        // target the request ARRIVED on is not it — a client that cannot resolve the api's
        // endpoint carries the api id, the local marker or the domain name in the path instead
        // ([`super::resolve`]), and none of that is part of the path the front door was
        // addressed at.
        &super::reported_path(stage, &route, resolved.arrived_at),
        &route_key,
        req,
        request_id,
        response,
        latency,
        reported,
    );
    Some(Planned {
        region: super::api_region(api),
        log_group: log_group.to_string(),
        log_stream: log_stream_name(&api.api_id, &stage.stage_name),
        record: ::service_common::api_gateway_access_logs::rendered(format, &context),
    })
}

/// The stream a stage's records of one UTC day are written into: that day, the stage and the
/// api, so the records of one stage of one api accumulate in one stream per day and two
/// stages pointed at ONE destination still write two streams.
///
/// The day is taken from the one timestamp rendering this service has — the date half of the
/// `date-time` form — rather than from a second calendar here.
///
/// Shared with the WEBSOCKET plane's own records ([`crate::service::websocket::access_logs`]):
/// API Gateway names the stream a stage's access log goes to the same way whichever plane the
/// stage belongs to.
pub(crate) fn log_stream_name(api_id: &str, stage: &str) -> String {
    let stamp = ::aws_smithy_types::DateTime::from(SystemTime::now())
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .unwrap_or_default();
    let day = stamp.split('T').next().unwrap_or_default().to_string();
    format!("{day}/[{stage}]{api_id}")
}

/// The `$context` values of this call, keyed by the member path an access log format writes
/// after `$context.`.
///
/// Only what the api's own records, the request, the CALL the route's integration made and the
/// ANSWER say about the call: which api and stage served it, the route key it matched, the
/// path the api's own endpoint was addressed at and the verb it used, WHICH REQUEST it is and
/// WHEN it arrived, the protocol it arrived over, the account the api belongs to, the endpoint
/// it was addressed on, the address it came from, what an authorizer in front of the route
/// published about it, what the call to the backend answered, and what the stage answered.
/// A member no value here names is one the format renders as the unresolved placeholder,
/// rather than a value invented for it.
#[allow(clippy::too_many_arguments)]
fn context_of(
    api: &crate::state::Api,
    stage: &str,
    path: &str,
    route_key: &str,
    req: &RtRequest,
    request_id: &str,
    response: &RtResponse,
    latency: Duration,
    reported: &super::dispatch::Reported,
) -> BTreeMap<String, String> {
    let received = SystemTime::now();
    let status = response.status().as_u16();
    let body = response.body().bytes().unwrap_or_default();
    let domain_name = super::endpoint_host(api);
    let mut context: BTreeMap<String, String> = [
        ("accountId", ::engine::emulator_account_id().to_string()),
        ("apiId", api.api_id.clone()),
        ("domainName", domain_name),
        ("domainPrefix", api.api_id.clone()),
        ("httpMethod", req.method().to_string()),
        ("path", path.to_string()),
        // `$context.protocol` is "the request protocol": what CARRIED this request, which is
        // the one protocol this plane's front door serves — the same value the invocation's
        // own event reports as `requestContext.http.protocol`
        // ([`super::proxy_event::REQUEST_PROTOCOL`]), so a record and the event of one request
        // cannot disagree about it.
        (
            "protocol",
            crate::service::invoke::proxy_event::REQUEST_PROTOCOL.to_string(),
        ),
        ("requestId", request_id.to_string()),
        ("routeKey", route_key.to_string()),
        ("extendedRequestId", request_id.to_string()),
        (
            "requestTime",
            crate::service::invoke::proxy_event::common_log_time(received),
        ),
        ("requestTimeEpoch", epoch_millis(received).to_string()),
        ("stage", stage.to_string()),
        ("status", status.to_string()),
        ("responseLength", body.len().to_string()),
        ("responseLatency", latency.as_millis().to_string()),
        ("identity.sourceIp", source_ip()),
        // `$context.dataProcessed` is "the amount of data processed in bytes": the bytes this
        // stage moved for this one request ([`data_processed`]), which is what a stage is
        // metered on.
        ("dataProcessed", data_processed(req, response).to_string()),
    ]
    .into_iter()
    .map(|(member, value)| (member.to_string(), value))
    .collect();
    if let Some(agent) = req.headers().get(USER_AGENT_HEADER) {
        context.insert("identity.userAgent".to_string(), agent.to_string());
    }
    // What the CALL to the route's integration answered, for a request one answered:
    // `$context.integrationStatus` is the status that call got and `$context.integrationLatency`
    // is how long it took ([`super::dispatch::Reported`]). A request no backend answered — one
    // refused ahead of the integration, one whose route fronts nothing this gateway could call
    // — leaves both unresolved, where the format renders the placeholder rather than a status
    // nothing answered.
    if let Some(integration_status) = reported.integration_status {
        context.insert(
            "integrationStatus".to_string(),
            integration_status.to_string(),
        );
    }
    if let Some(integration_latency) = reported.integration_latency {
        context.insert(
            "integrationLatency".to_string(),
            integration_latency.as_millis().to_string(),
        );
    }
    // And WHICH call it was: `$context.integration.requestId` is the id the service that
    // performed the integration named that call by — Lambda's own request id for the
    // invocation — which is what joins this record to the record the backend left of the same
    // call.
    if let Some(integration_request_id) = reported.integration_request_id.as_deref() {
        context.insert(
            "integration.requestId".to_string(),
            integration_request_id.to_string(),
        );
    }
    // What the request's own AUTHORIZER published, under the `$context.authorizer.<member>`
    // paths a format reads it by: "a Lambda authorizer's returned context map" is addressable
    // per key, and the principal a policy-document authorizer identified is
    // `$context.authorizer.principalId`. The nesting is flattened into member paths by the ONE
    // reading this service has of that ([`super::proxy_event::flattened_context`]), so a
    // handler's `requestContext.authorizer` and the record of the same request name one set of
    // values. A request no authorizer decided publishes nothing, so such a reference stays
    // unresolved.
    if let Some(published) = reported.authorizer_context.as_ref() {
        context.extend(crate::service::invoke::proxy_event::flattened_context(
            &::serde_json::json!({ AUTHORIZER_MEMBER: published }),
        ));
    }
    if let Some(principal) = reported.authorizer_principal.as_deref() {
        context.insert(
            format!("{AUTHORIZER_MEMBER}.principalId"),
            principal.to_string(),
        );
    }
    // `$context.error.message` is the message a REFUSED call was answered with — every
    // refusal this data plane renders carries a `message` member in its body — so it is read
    // off the answer for a status that IS an error and left unset otherwise, where there is
    // no error to name. `$context.error.messageString` is that same text quoted.
    if status >= FIRST_ERROR_STATUS {
        if let Some(message) = ::serde_json::from_slice::<::serde_json::Value>(body)
            .ok()
            .as_ref()
            .and_then(|document| document.get("message"))
            .and_then(|message| message.as_str().map(str::to_string))
        {
            context.insert(
                "error.messageString".to_string(),
                ::serde_json::Value::String(message.clone()).to_string(),
            );
            context.insert("error.message".to_string(), message);
        }
    }
    context
}

/// The `$context` member every value an authorizer published sits under.
const AUTHORIZER_MEMBER: &str = "authorizer";

/// How many bytes this stage PROCESSED for one request, which `$context.dataProcessed`
/// reports: the measure this plane derives from the two messages of the exchange.
///
/// Derived from the messages themselves — the request's method and target, the answer's
/// status, each header field as the `name: value` line it is sent as, and each body — rather
/// than from a figure estimated for the call, and from BOTH directions of the exchange, since
/// that is what a stage is metered on. It is not the byte-exact wire length of the two
/// messages: the parts of the framing neither message carries a value for (the request line's
/// version, the status line's reason phrase, the blank line that ends a header block) are not
/// counted.
///
/// The sums SATURATE, so a figure this large is reported as the largest count there is rather
/// than wrapping: the quota on what one request may carry
/// ([`crate::state::MAX_HTTP_API_PAYLOAD_BYTES`]) keeps a real call far below that, and a count
/// is never a negative or a wrapped number.
fn data_processed(req: &RtRequest, response: &RtResponse) -> usize {
    let request_bytes = req
        .method()
        .len()
        .saturating_add(req.uri().len())
        .saturating_add(header_bytes(req.headers().iter()))
        .saturating_add(req.body().bytes().map_or(0, <[u8]>::len));
    let answer_bytes = response
        .status()
        .as_u16()
        .to_string()
        .len()
        .saturating_add(header_bytes(response.headers().iter()))
        .saturating_add(response.body().bytes().map_or(0, <[u8]>::len));
    request_bytes.saturating_add(answer_bytes)
}

/// How many bytes these header fields carry: each one is sent as `name: value` followed by the
/// line break that ends a field (RFC 9112 §5), so that framing is counted with it.
fn header_bytes<'a>(fields: impl Iterator<Item = (&'a str, &'a str)>) -> usize {
    const FIELD_FRAMING_BYTES: usize = ": \r\n".len();
    fields.fold(0usize, |carried, (name, value)| {
        carried
            .saturating_add(name.len())
            .saturating_add(value.len())
            .saturating_add(FIELD_FRAMING_BYTES)
    })
}

/// The address this call came from, as `$context.identity.sourceIp` reports it: the address
/// of the CONNECTION the request was read from, which for this emulator's front door is the
/// loopback address — the same reading an invocation's own event takes
/// ([`super::proxy_event::ProxyRequest::source_ip`]), and never a value the request claimed in
/// a forwarded header, so a caller cannot choose the address its call is logged under.
fn source_ip() -> String {
    LOOPBACK_SOURCE_IP.to_string()
}

/// `at` in milliseconds since the epoch, which is the unit `requestTimeEpoch` reports.
fn epoch_millis(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or_default()
}
