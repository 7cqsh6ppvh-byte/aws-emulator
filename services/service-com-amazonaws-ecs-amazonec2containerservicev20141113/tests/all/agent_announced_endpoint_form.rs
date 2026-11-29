// SPDX-License-Identifier: CC0-1.0

//! The FORM of every endpoint `DiscoverPollEndpoint` announces to the Amazon ECS container
//! agent, driven end to end over the shared wire harness in [`crate::ecs_wire`].
//!
//! The rule under test: each announced member (`endpoint`, `telemetryEndpoint`,
//! `serviceConnectEndpoint` — the three the model declares on
//! `DiscoverPollEndpointResponse`, each documented as "[t]he endpoint for the Amazon ECS agent
//! to poll", "[t]he telemetry endpoint for the Amazon ECS agent" and "[t]he endpoint for the
//! Amazon ECS agent to poll for Service Connect configuration") is a BASE address: the scheme and
//! authority of an address this deployment answers on, carrying no path segment of this service's
//! own. The agent appends the request path of the plane it is dialling to the value it was handed,
//! so any segment baked into a member would reappear in every URL the agent derives from it.
//!
//! The model constrains none of the three, so the base's exact spelling is recorded behaviour and
//! differs per member: the two agent-channel members are announced with the root `/` and the
//! Service Connect configuration member bare, with no path part at all. Either way what the agent
//! resolves against it lands at the root of this deployment's address, which is what the rows
//! below assert.
//!
//! The rows below move the base this emulator is served at along its forms (an unserved base, a
//! loopback address with a port, an IPv6 literal with a port, a host name) and the request along
//! the ways an agent may ask (its instance by id, by ARN, or unnamed; the cluster by name or by
//! ARN), since the rule generalises over both: the announced value is the address this process
//! is reached at and nothing of the request, the Region it was signed for or a host written into
//! this service.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cluster_with_capacity, ok, register_instance, service, string, ACCOUNT, SIGNED_REGION,
};

/// The cluster this suite's agent reports into.
const CLUSTER: &str = "announcedform";

/// The members `DiscoverPollEndpointResponse` declares, from
/// `smithy_query(query="operation",operation="DiscoverPollEndpoint")`, each with the path part of
/// the base it is recorded with: the root `/` for the two agent-channel members, nothing at all
/// for the Service Connect configuration member.
const ANNOUNCED_MEMBERS: [(&str, &str); 3] = [
    ("endpoint", "/"),
    ("telemetryEndpoint", "/"),
    ("serviceConnectEndpoint", ""),
];

/// Paths an agent appends to a base it discovered — the agent-communication poll, the telemetry
/// channel and the Service Connect configuration poll — used to check that resolving a path
/// against an announced value puts that path at the ROOT of the address and not under a segment
/// this service inserted.
const AGENT_RESOLVED_PATHS: [&str; 3] = ["v1/poll", "ws", "v1/service-connect/poll"];

/// The path a URL carries after its authority: everything from the first `/` of the part after
/// `scheme://`, or the empty string when the URL has no path at all.
fn path_of(url: &str) -> &str {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    match after_scheme.find('/') {
        Some(start) => &after_scheme[start..],
        None => "",
    }
}

/// A router holding one cluster with capacity and one registered container instance, whose ARN
/// is returned with it.
async fn fixture() -> (MultiServiceRouter, String) {
    let router = service();
    cluster_with_capacity(&router, CLUSTER, "fixture").await;
    let instance_arn = register_instance(&router, CLUSTER, "i-0a1b2c3d4e5f60718", "fixture").await;
    (router, instance_arn)
}

/// Ask `DiscoverPollEndpoint` and hand back its answer.
async fn discover(router: &MultiServiceRouter, request: Value, case: &str) -> Value {
    ok(router, "DiscoverPollEndpoint", request, case).await
}

#[tokio::test]
async fn discover_poll_endpoint_announces_every_plane_as_a_base_address_of_this_deployment() {
    let (mut router, instance_arn) = fixture().await;
    let instance_id = instance_arn
        .rsplit('/')
        .next()
        .expect("a container-instance ARN ends in its id")
        .to_string();

    let bases = [
        (
            "the unserved base",
            smithy_server_runtime::UNSERVED_URL_BASE.to_string(),
        ),
        ("a loopback address with a port", "https://127.0.0.1:44713".to_string()),
        ("an IPv6 literal with a port", "https://[::1]:9297".to_string()),
        ("a host name", "https://ecs.emulator.test".to_string()),
    ];
    let asked = [
        (
            "the instance by id",
            json!({ "cluster": CLUSTER, "containerInstance": instance_id.clone() }),
        ),
        (
            "the instance by ARN",
            json!({ "cluster": CLUSTER, "containerInstance": instance_arn.clone() }),
        ),
        (
            "the cluster by ARN",
            json!({
                "cluster": format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:cluster/{CLUSTER}"),
                "containerInstance": instance_id.clone(),
            }),
        ),
        ("no instance named", json!({ "cluster": CLUSTER })),
    ];

    for (served, base) in &bases {
        router.set_url_base(
            smithy_server_runtime::EndpointUrl::parse(base)
                .unwrap_or_else(|| panic!("case {served:?}: {base} is an endpoint base")),
        );
        for (request_form, request) in &asked {
            let case = format!("{request_form} while served at {served}");
            let case = case.as_str();
            let body = discover(&router, request.clone(), case).await;
            for (member, root) in &ANNOUNCED_MEMBERS {
                let answered = string(&body, member, case);

                // The form: the scheme and authority of the address this deployment answers on,
                // with the path part this member is recorded with and nothing else.
                assert_eq!(
                    answered,
                    format!("{base}{root}"),
                    "case {case:?}: expected {member} to be the base address \
                     {base:?}{root:?}, got {answered:?}"
                );
                assert_eq!(
                    path_of(&answered),
                    *root,
                    "case {case:?}: expected {member} to carry no path of this service's own, \
                     got {answered:?}"
                );

                // The reachability the form has to keep: the authority announced is the one this
                // emulator is served at, and never a host AWS publishes its own endpoints at.
                let authority = service_common::data_plane_addressing::url_authority(&answered)
                    .trim_end_matches('/');
                assert_eq!(
                    authority,
                    service_common::data_plane_addressing::url_authority(base),
                    "case {case:?}: expected {member} on this emulator's own authority, got \
                     {answered:?}"
                );
                assert!(
                    !service_common::data_plane_addressing::addresses_an_aws_endpoint(authority),
                    "case {case:?}: expected {member} not to name an AWS endpoint host, got \
                     {answered:?}"
                );

                // What the form is FOR: a path the agent appends to the value lands at the root
                // of that address, so the agent dials what it asked for and nothing under a
                // segment of ours.
                for plane_path in &AGENT_RESOLVED_PATHS {
                    let separator = if answered.ends_with('/') { "" } else { "/" };
                    let dialled = format!("{answered}{separator}{plane_path}");
                    assert_eq!(
                        path_of(&dialled),
                        format!("/{plane_path}"),
                        "case {case:?}: expected {plane_path:?} appended to {member} \
                         {answered:?} to address it at the root, got {dialled:?}"
                    );
                }
            }
        }
    }
}
