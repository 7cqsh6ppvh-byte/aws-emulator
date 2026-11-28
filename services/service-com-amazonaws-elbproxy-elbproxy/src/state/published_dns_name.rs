// SPDX-License-Identifier: CC0-1.0

//! The NAME a proxy publishes as its `dnsName`.
//!
//! `CreateProxyResponse$dnsName` is "the DNS name of the proxy", and `GetProxy` and
//! `ListProxies` report the same value: it is the address a client would send the traffic
//! it wants proxied to. A name in a zone AWS serves resolves nowhere near this process or,
//! worse, at genuine AWS infrastructure, so the name is minted in the zone this emulator
//! may announce a name of its own in instead — the reading every data plane of this tree
//! shares (`service_common::data_plane_addressing`): the name the request reached this
//! emulator at, or the loopback zone for a request that reached an address.
//!
//! The name names WHICH proxy it belongs to — the proxy's own name and the id minted with
//! it, the same id its ARN carries — so two proxies never publish one name, and it is
//! stored on the proxy when it is created, so every later read reports the value the create
//! reported.
//!
//! Nothing serves Envoy traffic at that address: this slice of the service is its control
//! plane, and a socket that accepted a connection and spoke no protocol would be worse than
//! a name, so none is opened.

use ::smithy_server_runtime::OperationContext;

/// The label that says which endpoint a name belongs to, from the `endpointPrefix` this
/// model's own `aws.api#service` trait publishes (`elb-proxy`), which is the label the DNS
/// names in the model's own `CreateProxy`/`GetProxy` examples carry
/// (`my-proxy-….elb-proxy.<region>.on.aws`).
pub const ELB_PROXY_DNS_LABEL: &str = "elb-proxy";

/// The name proxy `name` with id `id` publishes in `region`:
/// `<name>-<id>.elb-proxy.<region>.<zone>`.
///
/// The shape is the one the model's own examples report, with the zone AWS serves its
/// endpoints in replaced by `zone`, the zone this emulator may announce a name of its own in
/// ([`announced_zone`]): the fixed text is [`ELB_PROXY_DNS_LABEL`] and the separating dots,
/// and the variable parts are the proxy's own name, the id minted for it, the Region it was
/// created in, and that zone.
///
/// The caller's name is written as ONE DNS label
/// (`service_common::data_plane_addressing::dns_label`), so a name carrying a host or path
/// delimiter cannot make the published value name an authority the caller chose.
#[must_use]
pub fn published_dns_name(region: &str, name: &str, id: &str, zone: &str) -> String {
    let label = ::service_common::data_plane_addressing::dns_label(name);
    format!("{label}-{id}.{ELB_PROXY_DNS_LABEL}.{region}.{zone}")
}

/// The DNS zone this emulator may announce a name of its own in, for the request in `ctx`.
///
/// The workspace's one reading of that question
/// (`service_common::data_plane_addressing::announced_zone_of_authority`), applied to the
/// address this request reached this emulator at: the reached name itself for a request
/// that reached one of this emulator's own names, and the loopback zone — which a resolver
/// answers with the interface the core binds on — for a request that reached an address or
/// that this emulator has no endpoint of its own to name.
#[must_use]
pub fn announced_zone(ctx: &OperationContext<'_>) -> String {
    let base = ctx.endpoint();
    let authority =
        ::service_common::data_plane_addressing::reached_emulator_endpoint_of_parts(ctx.parts())
            .or_else(|| {
                ::service_common::data_plane_addressing::served_endpoint_authority(base.as_str())
            });
    match authority {
        Some(authority) => {
            ::service_common::data_plane_addressing::announced_zone_of_authority(&authority)
        }
        None => ::service_common::data_plane_addressing::LOOPBACK_ZONE.to_string(),
    }
}
