// SPDX-License-Identifier: CC0-1.0

//! A PRIVATE integration of an HTTP api: how the request a route whose integration connects
//! through a VPC LINK reaches the backend behind that link, and what the caller reads.
//!
//! `Integration$ConnectionType` gives `VPC_LINK` as "for private connections between API
//! Gateway and resources in a VPC", `Integration$ConnectionId` as "the ID of the VPC link for
//! a private integration", and an `HTTP_PROXY` integration as the type that passes "the client
//! request … through as-is" and answers with the endpoint's own response. So a route of this
//! shape is a DELIVERY rather than a redirect: the gateway carries the client's message
//! through the link to the backend the integration names, and the backend's status, headers
//! and body are what the client is answered with.
//!
//! # Which backend, and how it is reached
//!
//! `IntegrationUri` names that backend by ARN for a private integration — the listener of an
//! Application or Network Load Balancer the link's subnets reach — so WHERE it is reached is
//! not something this configuration states and not something this service holds: a listener is
//! Elastic Load Balancing's resource, and the address its load balancer answers on is what
//! that service publishes for it (`LoadBalancer$DNSName`, "the public DNS name of the load
//! balancer"). It is therefore ASKED there, the way this crate reaches every other service —
//! over the in-process callback ([`smithy_server_runtime::OperationContext::callback`]), with
//! the client below — so no socket is opened and nothing leaves this process. Nothing is
//! cached: a listener created a moment ago resolves at once, and one just deleted stops
//! resolving at once.
//!
//! Two preconditions hold before anything is delivered, each read where it is OWNED:
//!
//! 1. the VPC LINK the `ConnectionId` names is this service's own record, and it carries
//!    traffic only in the status it is available in ([`crate::state::VpcLink::status`]) — a
//!    link the account does not hold, and one still coming up, reaches no VPC;
//! 2. the LISTENER the `IntegrationUri` names, and the load balancer it belongs to, are
//!    Elastic Load Balancing's, read through `DescribeListeners` and `DescribeLoadBalancers`.
//!
//! The request is then delivered to the address that load balancer publishes, over the SAME
//! in-process transport, and what answers is the load balancer's own data plane — its
//! listener's rules, its default action and the target it forwards to — so the status and the
//! bytes the caller reads are the backend's and nothing is invented here. This is not the open
//! hop an `HTTP_PROXY` integration naming a public URI would be ([`super::http_proxy`], which
//! sends the caller there instead): the destination is an ARN of this account resolved through
//! the service that owns it, never a host a configuration spelled, so a delivery can reach
//! nothing but a resource of this emulator.
//!
//! A precondition that does not hold, a backend that answers nothing and an address nothing in
//! this emulator serves are all the same thing to the caller: the integration produced no
//! response, which is the class `super::dispatch` answers `500` for — never a status invented
//! for a delivery that was not made.
//!
//! Nothing here writes to any store: it only reads what a create persisted.

use ::aws_smithy_runtime_api::client::http::HttpConnector as _;
use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::smithy_server_runtime::OperationContext;

use super::proxy_event::ProxyRequest;
use crate::state::Integration;

/// The AWS service the listeners of an account are described from, and the vendor field their
/// ARNs carry: both are `elasticloadbalancing` for either Elastic Load Balancing API
/// (`smithy_query(query="service_info")` on that service's model reports `endpointPrefix`,
/// `arnNamespace` and the sigv4 name alike).
const LOAD_BALANCING_VENDOR: &str = "elasticloadbalancing";

/// The `ProtocolEnum` values of a listener that TERMINATES TLS, which is what decides the
/// scheme the delivery is addressed over: "HTTPS" for an Application Load Balancer's and "TLS"
/// for a Network Load Balancer's (`Listener$Protocol`). Every other listener of either family
/// carries its traffic in the clear.
const ENCRYPTED_LISTENER_PROTOCOLS: &[&str] = &["HTTPS", "TLS"];

/// The scheme a delivery to a listener that terminates TLS is addressed over, and the one
/// every other listener is addressed over.
const ENCRYPTED_SCHEME: &str = "https";
const PLAINTEXT_SCHEME: &str = "http";

/// Whether this integration connects through a VPC link — "the ID of the VPC link for a
/// private integration" is what such an integration names — which is what makes it a DELIVERY
/// rather than the open hop of an integration naming a URI the caller can reach.
pub(super) fn is_private(integration: &Integration) -> bool {
    integration.connection_type == crate::state::VPC_LINK_CONNECTION_TYPE
}

/// The URL this emulator serves the private backend of `integration` at, or `None` when the
/// delivery cannot be made at all — which the caller answers as the integration that produced
/// no response, with the reason said at `warn` and never told to the caller.
///
/// `integration_uri` is the integration's own URI as this request resolved it
/// (`super::dispatch`), so a listener ARN written with a stage variable names the listener that
/// variable's value names; the `ConnectionId` is resolved the same way, since a link named
/// per stage is the same configuration read for this one.
pub(super) async fn backend_url<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    request: &ProxyRequest,
    integration: &Integration,
    integration_uri: &str,
) -> Option<String> {
    let link = carries_the_call(engine, request, integration)?;
    let listener_arn = integration_uri.trim();
    let region = ::service_common::arn::region_of(listener_arn, LOAD_BALANCING_VENDOR)
        .unwrap_or(request.region.as_str());
    let Some(client) = elastic_load_balancing(ctx, region) else {
        ::tracing::warn!(
            api_id = %request.api_id,
            "neither this integration's listener nor the request names a Region label, so \
             elastic load balancing cannot be asked where the private backend is reached"
        );
        return None;
    };
    let listener = described_listener(&client, listener_arn).await?;
    let (load_balancer_arn, protocol) = listener;
    let authority = published_address(&client, &load_balancer_arn).await?;
    let scheme = match ENCRYPTED_LISTENER_PROTOCOLS
        .iter()
        .any(|encrypted| protocol.eq_ignore_ascii_case(encrypted))
    {
        true => ENCRYPTED_SCHEME,
        false => PLAINTEXT_SCHEME,
    };
    ::tracing::debug!(
        api_id = %request.api_id,
        vpc_link = %link,
        "this route's private integration is delivered through the VPC link to the address \
         its backend's load balancer publishes"
    );
    // The PATH is the request's own within the stage: "for a private HTTP integration, the URI
    // is not used for routing" — it names the listener the delivery is made at — so what the
    // backend is asked for is the path the client addressed, exactly as a proxy integration
    // passes the request through.
    Some(format!("{scheme}://{authority}{}", request.route_path))
}

/// The VPC link that CARRIES this call, as this service holds it: the link the integration's
/// `ConnectionId` names, in the status a link carries traffic in. `None` — with the reason at
/// `warn` — for an integration that names no link, one the account does not hold, and one that
/// has not finished coming up or is going away, none of which reaches a VPC.
///
/// Read from this service's own store under its own guard, which is released before anything is
/// asked of another service: the guard is never held across a hop.
fn carries_the_call<Eng: Send + Sync + 'static>(
    engine: &Eng,
    request: &ProxyRequest,
    integration: &Integration,
) -> Option<String> {
    let declared = integration.connection_id.as_deref().map(str::trim);
    let connection_id = declared
        .filter(|id| !id.is_empty())
        .and_then(|id| {
            crate::service::data_plane::resolve_stage_variables(id, &request.stage_variables)
        })
        .filter(|id| !id.is_empty());
    let Some(connection_id) = connection_id else {
        ::tracing::warn!(
            api_id = %request.api_id,
            route_key = %request.route_key,
            "this route's private integration names no VPC link for this stage, so there is \
             no private connection to deliver the call over"
        );
        return None;
    };
    let state = crate::state::service_state(engine)?;
    let status = {
        let store = state.lock();
        store
            .vpc_links
            .get(&connection_id)
            .filter(|link| !link.is_deprovisioned())
            .map(|link| link.status().to_string())
    };
    match status {
        Some(status) if status == crate::state::VPC_LINK_STATUS_AVAILABLE => Some(connection_id),
        reported => {
            ::tracing::warn!(
                api_id = %request.api_id,
                route_key = %request.route_key,
                status = ?reported,
                "the VPC link this route's private integration names does not carry traffic, \
                 so the call is not delivered over it"
            );
            None
        }
    }
}

/// The load balancer one listener belongs to and the protocol it speaks, as Elastic Load
/// Balancing reports them: `(LoadBalancerArn, Protocol)`.
///
/// `None` for a listener that service does not hold, and for an answer that names no load
/// balancer — neither is an address a request can be delivered at, so nothing is delivered and
/// the reason is said at `warn`.
async fn described_listener(
    client: &::aws_sdk_elasticloadbalancingv2::Client,
    listener_arn: &str,
) -> Option<(String, String)> {
    let answered = match client
        .describe_listeners()
        .listener_arns(listener_arn)
        .send()
        .await
    {
        Ok(answered) => answered,
        Err(error) => {
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the listener this route's private integration names could not be resolved \
                 against elastic load balancing"
            );
            return None;
        }
    };
    let listener = answered.listeners().first()?;
    let load_balancer_arn = listener
        .load_balancer_arn()
        .filter(|arn| !arn.is_empty())?
        .to_string();
    let protocol = listener
        .protocol()
        .map(|protocol| protocol.as_str().to_string())
        .unwrap_or_default();
    Some((load_balancer_arn, protocol))
}

/// The `host:port` one load balancer answers on, as Elastic Load Balancing publishes it for a
/// client to send traffic to (`LoadBalancer$DNSName`).
///
/// `None` for a load balancer that service does not hold and for one it publishes no name for:
/// there is no address to deliver at, so nothing is delivered.
async fn published_address(
    client: &::aws_sdk_elasticloadbalancingv2::Client,
    load_balancer_arn: &str,
) -> Option<String> {
    let answered = match client
        .describe_load_balancers()
        .load_balancer_arns(load_balancer_arn)
        .send()
        .await
    {
        Ok(answered) => answered,
        Err(error) => {
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the load balancer behind this route's private integration could not be \
                 resolved against elastic load balancing"
            );
            return None;
        }
    };
    answered
        .load_balancers()
        .first()?
        .dns_name()
        .filter(|name| !name.is_empty())
        .map(ToString::to_string)
}

/// Deliver `forwarded` to the private backend and answer what it answered, or `None` when
/// nothing answered it at all.
///
/// The delivery goes over the transport `OperationContext::callback` hands this handler
/// (`ctx.callback().http_connector()`), so the backend's own data plane serves it IN PROCESS:
/// no socket is opened and no name is resolved. An address nothing in this emulator serves is
/// answered by the front door's own refusal, which is not the backend answering
/// ([`::service_common::in_process_refusal`]), so it is reported as no answer rather than
/// passed off as the backend's.
///
/// `hops` is how many forwards the request will have been through once this delivery is made,
/// and it travels WITH it ([`super::ForwardedHops`]): the request leaves this plane here, so a
/// backend that led back to an api of this plane re-enters its serving carrying the count
/// rather than starting again — which is what lets `super::dispatch`'s own bound cut a circle.
pub(super) async fn delivered(
    ctx: &OperationContext<'_>,
    forwarded: RtRequest,
    hops: u8,
) -> Option<RtResponse> {
    let mut forwarded = forwarded;
    forwarded.add_extension(super::ForwardedHops(hops));
    let answered = match ctx.callback().http_connector().call(forwarded).await {
        Ok(answered) => answered,
        Err(error) => {
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the private backend this route's integration names did not answer the \
                 request delivered to it"
            );
            return None;
        }
    };
    let refused = answered
        .body()
        .bytes()
        .is_some_and(::service_common::in_process_refusal::is_transport_refusal);
    if refused {
        ::tracing::warn!(
            "this route's private integration names an address nothing in this emulator \
             serves, so no backend answered the delivery"
        );
        return None;
    }
    Some(answered)
}

/// An AWS SDK client for Elastic Load Balancing v2 over the in-process callback into this same
/// emulator, built the way this crate's other peer-service clients are
/// (`crate::state::network`), which is where the convention and the reading of the Region are
/// stated.
///
/// `region` is the Region the listener's own ARN names, so the question is asked where the load
/// balancer lives. A Region read off a caller-supplied ARN ends up in an endpoint URL's
/// authority, so it is read as a Region LABEL (`::service_common::arn::region_label`, the one
/// place this tree states that grammar) instead of being interpolated as given: `None` for a
/// value that would name an authority the caller chose rather than the peer service this
/// emulator asks.
fn elastic_load_balancing(
    ctx: &OperationContext<'_>,
    region: &str,
) -> Option<::aws_sdk_elasticloadbalancingv2::Client> {
    let region = ::service_common::arn::region_label(region)?;
    let config = ::aws_sdk_elasticloadbalancingv2::Config::builder()
        .behavior_version(::aws_sdk_elasticloadbalancingv2::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_elasticloadbalancingv2::config::Region::new(
            region.to_string(),
        ))
        .endpoint_url(format!("https://{LOAD_BALANCING_VENDOR}.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or watch for a
        // stalled stream, and each of those would need a sleep implementation this client is
        // not given. The same goes for caching the identity: the credentials the callback
        // hands over are used directly.
        .retry_config(::aws_sdk_elasticloadbalancingv2::config::retry::RetryConfig::disabled())
        .timeout_config(
            ::aws_sdk_elasticloadbalancingv2::config::timeout::TimeoutConfig::disabled(),
        )
        .identity_cache(::aws_sdk_elasticloadbalancingv2::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_elasticloadbalancingv2::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    Some(::aws_sdk_elasticloadbalancingv2::Client::from_conf(config))
}

#[cfg(test)]
mod tests {
    //! The pure half of this module: which integration is a private one. What a private
    //! integration really delivers, over the three services that own its records, is pinned in
    //! `core/router/tests/all/apigatewayv2_private_integration_delivery.rs`.

    use super::*;

    /// One integration of `connection_type`, naming `connection_id`.
    fn integration(connection_type: &str, connection_id: Option<&str>) -> Integration {
        Integration {
            connection_type: connection_type.to_string(),
            connection_id: connection_id.map(str::to_string),
            ..Integration::default()
        }
    }

    /// RULE: an integration is a private one when it connects through a VPC link, whatever it
    /// names as the link and whatever else it carries.
    #[test]
    fn only_a_vpc_link_connection_is_a_private_integration() {
        let rows: &[(&str, &str, Option<&str>, bool)] = &[
            ("the public internet", "INTERNET", None, false),
            ("the public internet naming a link", "INTERNET", Some("abc123"), false),
            ("a private connection", "VPC_LINK", Some("abc123"), true),
            ("a private connection naming no link", "VPC_LINK", None, true),
            ("a connection type of neither", "", None, false),
        ];
        for (case, connection_type, connection_id, private) in rows {
            let answered = is_private(&integration(connection_type, *connection_id));
            assert_eq!(
                &answered, private,
                "case {case:?}: expected is_private to be {private}, got {answered}"
            );
        }
    }
}
