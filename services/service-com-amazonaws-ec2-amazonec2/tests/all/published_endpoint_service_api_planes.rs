// SPDX-License-Identifier: CC0-1.0

//! Why a service's API PLANES are separate endpoint services, driven over the wire this service
//! speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST answered with XML
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! THE RULE: a service whose API is split over planes publishes ONE endpoint service per plane,
//! and each is an endpoint service in its own right — its own `ServiceId` and its own
//! `BaseEndpointDnsNames` — so a request naming one plane reports that plane alone and never a
//! sibling of the same service. Which planes a Region's catalogue holds, and what each
//! publishes as its default public DNS name, are the rules of
//! [`super::published_endpoint_service_catalog`] and
//! [`super::published_endpoint_service_zones_and_private_dns`]; this suite asserts only that
//! the planes do not collapse into one another.
//!
//! The groups span what the rule generalises over: services with two planes and with three,
//! dotted plane labels whose prefix is shared, and services from different parts of the
//! catalogue — the source of each label being the Amazon Web Services PrivateLink User Guide's
//! list of the services that integrate with PrivateLink.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, emulator, indexed};
use super::wire::{child, child_text, document, set_items};

/// The read path this suite drives.
const ACTION: &str = "DescribeVpcEndpointServices";

/// One group: the Region to ask in, and the labels of every plane one service publishes.
type Group = (&'static str, &'static [&'static str]);

/// `deadline` publishes a management and a scheduling plane; `sagemaker` a control plane, a
/// metrics plane and an inference runtime; `codeartifact` an API and a repository plane;
/// `airflow` three planes of its own.
const GROUPS: &[Group] = &[
    ("us-west-2", &["deadline.management", "deadline.scheduling"]),
    (
        "us-east-1",
        &["sagemaker.api", "sagemaker.metrics", "sagemaker.runtime"],
    ),
    (
        "eu-west-1",
        &["codeartifact.api", "codeartifact.repositories"],
    ),
    (
        "ap-northeast-1",
        &["airflow.api", "airflow.env", "airflow.ops"],
    ),
];

/// The endpoint service name of `label` in `region`, as Amazon Web Services spells it.
fn service_name(region: &str, label: &str) -> String {
    format!("com.amazonaws.{region}.{label}")
}

/// What one plane reports: the name, the id and the base endpoint DNS names of every service
/// the body `DescribeVpcEndpointServices` answers for exactly that plane's name.
async fn described(
    case: &str,
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
) -> Vec<(String, String, Vec<String>)> {
    let (status, body) = call(router, region, ACTION, &indexed("ServiceName", &[name])).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 for {name}, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let Some(set) = child(parsed.root_element(), "serviceDetailSet") else {
        return Vec::new();
    };
    set.children()
        .filter(|node| node.is_element() && node.tag_name().name() == "item")
        .map(|item| {
            (
                child_text(item, "serviceName").unwrap_or_default(),
                child_text(item, "serviceId").unwrap_or_default(),
                set_items(item, "baseEndpointDnsNameSet")
                    .into_iter()
                    .map(|entry| entry.text().unwrap_or_default().to_string())
                    .collect(),
            )
        })
        .collect()
}

/// Rule: a request naming one plane reports that plane alone, with an id and a base endpoint
/// DNS name no sibling plane of the same service shares.
#[tokio::test]
async fn each_plane_of_one_service_is_an_endpoint_service_of_its_own() {
    let router = emulator().0;

    for (region, labels) in GROUPS {
        let mut ids: Vec<String> = Vec::new();
        let mut hosts: Vec<String> = Vec::new();
        for label in *labels {
            let name = service_name(region, label);
            let case = format!("{name} described in {region}");
            let reported = described(&case, &router, region, &name).await;

            // Only the plane asked for: a sibling plane is a different service.
            let names: Vec<String> = reported.iter().map(|(name, ..)| name.clone()).collect();
            assert_eq!(
                names,
                vec![name.clone()],
                "case {case:?}: expected only the requested plane, got {names:?}"
            );
            let (_, id, dns_names) = &reported[0];
            assert_eq!(
                dns_names.len(),
                1,
                "case {case:?}: expected one base endpoint DNS name, got {dns_names:?}"
            );
            assert!(
                !ids.contains(id),
                "case {case:?}: the plane's id {id:?} is already a sibling plane's, got {ids:?}"
            );
            assert!(
                !hosts.contains(&dns_names[0]),
                "case {case:?}: the plane's base endpoint DNS name {:?} is already a sibling \
                 plane's, got {hosts:?}",
                dns_names[0]
            );
            ids.push(id.clone());
            hosts.push(dns_names[0].clone());
        }
        assert_eq!(
            ids.len(),
            labels.len(),
            "case {region:?}: every plane of the service must report an id, got {ids:?}"
        );
    }
}
