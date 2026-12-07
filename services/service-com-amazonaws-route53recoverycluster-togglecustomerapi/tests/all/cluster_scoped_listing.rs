// SPDX-License-Identifier: CC0-1.0

//! WHICH routing controls a cluster endpoint of this API reports, end to end over both
//! planes.
//!
//! The rule under test: this is Route 53 ARC's CLUSTER data plane, and a client reaches it
//! at an endpoint of ONE cluster ("You access one of the endpoints for the cluster to get
//! or update the routing control state", "You must specify Regional endpoints when you
//! work with API cluster operations"), so a request is about the cluster whose endpoint it
//! was sent to: an unfiltered `ListRoutingControls` there "lists all the routing controls
//! in the cluster" — that cluster's and no other's — and a `ControlPanelArn` naming a
//! panel of another cluster is not a panel that endpoint serves
//! (`smithy_query(query="doc",shape="ListRoutingControls",model_path="services/service-com-amazonaws-route53recoverycluster-togglecustomerapi/smithy-model/com-amazonaws-route53recoverycluster-togglecustomerapi.json")`).
//! The same rule is what the batch update already holds a request to ("A cluster endpoint
//! only serves its own cluster"), so the two cannot disagree.
//!
//! Every call goes to the address the CONTROL plane published for the cluster
//! (`Cluster.ClusterEndpoints[].Endpoint`), which is how a client finds a cluster endpoint
//! at all, and over the wire the real SDK uses (`POST` with
//! `X-Amz-Target: ToggleCustomerAPI.<Op>` and an awsJson1_0 body).
//!
//! The rows span what the rule generalises over: three clusters, differing in how many
//! control panels they host (two, one, and only the panel a cluster is created with) and
//! how many routing controls (four, two, none at all); every page size from one to one
//! past the whole account's set, plus the call that names none; both path forms an SDK
//! sends a published endpoint under; every control panel of every cluster as a filter; and
//! the address that names no cluster, which is this emulator's own endpoint.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::common::{
    authorization, control_plane, create_cluster, create_control_panel, create_routing_control,
    emulator_at, encode_arn, error_code, error_message, listed_arns, Panel,
    DATA_PLANE_SIGNING_NAME, REGION, RESOURCE_NOT_FOUND_STATUS,
};

/// The base this emulator is reachable at for these rows: the published endpoints are
/// addresses on it, and the suite dials exactly what was published.
const BASE: &str = "https://127.0.0.1:39511";

/// One cluster of the fixture: its ARN, the address it publishes for this data plane, and
/// the control panels created on it with their routing controls.
struct Cluster {
    /// The name the cluster was created under, which names the case.
    name: &'static str,
    arn: String,
    /// The address `DescribeCluster` published for it.
    endpoint: String,
    panels: Vec<Panel>,
}

impl Cluster {
    /// Every routing control ARN this cluster hosts, in the ascending ARN order the
    /// listing reports them in.
    fn control_arns(&self) -> Vec<String> {
        let mut arns: Vec<String> = self
            .panels
            .iter()
            .flat_map(|panel| panel.controls.iter().map(|control| control.arn.clone()))
            .collect();
        arns.sort();
        arns
    }
}

/// The endpoint `DescribeCluster` publishes for `region`, failing the case when the cluster
/// publishes none for it: the address a client that follows the documented discovery path
/// sends its routing-control calls to.
async fn published_endpoint(router: &MultiServiceRouter, cluster_arn: &str, case: &str) -> String {
    let (status, body) = control_plane(
        router,
        "GET",
        &format!("/cluster/{}", encode_arn(cluster_arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: expected DescribeCluster 200, got {status} with {body}"
    );
    let entries = body["Cluster"]["ClusterEndpoints"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    entries
        .iter()
        .find(|entry| entry["Region"].as_str() == Some(REGION))
        .and_then(|entry| entry["Endpoint"].as_str())
        .unwrap_or_else(|| {
            panic!("case {case}: the cluster must publish an endpoint for {REGION}, got {entries:?}")
        })
        .to_string()
}

/// One data-plane call sent to `endpoint`, exactly as a client configured with that
/// published address sends it: the request is addressed to the host and the path the
/// endpoint names. `suffix` is what an SDK appends to the endpoint's own path (nothing, or
/// the bare `/` of this protocol's request URI).
async fn call_at(
    router: &MultiServiceRouter,
    endpoint: &str,
    suffix: &str,
    operation: &str,
    body: &Value,
    case: &str,
) -> (u16, Value) {
    let base = endpoint.trim_end_matches('/');
    let authority = base.split_once("://").map_or(base, |(_scheme, rest)| rest);
    let authority = authority.split('/').next().unwrap_or(authority);
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("{base}{suffix}"))
        .header("host", authority)
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("ToggleCustomerAPI.{operation}"))
        .header("authorization", authorization(DATA_PLANE_SIGNING_NAME))
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "case {case}: {operation} at {endpoint} answered a body that is not JSON \
                 ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// Page through `ListRoutingControls` at `endpoint`, following `NextToken`, and answer
/// every `RoutingControl` reported in order.
///
/// `bound` is one page more than the account's whole set can need, so a token that never
/// terminates fails the case instead of hanging.
async fn list_all_at(
    router: &MultiServiceRouter,
    endpoint: &str,
    suffix: &str,
    control_panel_arn: Option<&str>,
    max_results: Option<u32>,
    bound: usize,
    case: &str,
) -> Vec<Value> {
    let mut collected = Vec::new();
    let mut next_token: Option<String> = None;
    for _ in 0..(bound + 2) {
        let mut request = serde_json::Map::new();
        if let Some(panel) = control_panel_arn {
            request.insert("ControlPanelArn".to_string(), json!(panel));
        }
        if let Some(size) = max_results {
            request.insert("MaxResults".to_string(), json!(size));
        }
        if let Some(token) = &next_token {
            request.insert("NextToken".to_string(), json!(token));
        }
        let (status, body) = call_at(
            router,
            endpoint,
            suffix,
            "ListRoutingControls",
            &Value::Object(request),
            case,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case}: expected ListRoutingControls 200, got {status} with {body}"
        );
        let page = body
            .get("RoutingControls")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case}: RoutingControls is required, got {body}"))
            .clone();
        if let Some(size) = max_results {
            assert!(
                page.len() <= size as usize,
                "case {case}: a page must not exceed MaxResults, got {} entries",
                page.len()
            );
        }
        collected.extend(page);
        next_token = body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if next_token.is_none() {
            return collected;
        }
    }
    panic!("case {case}: ListRoutingControls kept issuing a NextToken past the end of the set");
}

/// One control panel of the fixture's layout: its name and the routing controls created in
/// it, so the layout stays readable as a table.
type PanelLayout = (&'static str, &'static [&'static str]);

/// One cluster of the fixture's layout: its name and its control panels.
type ClusterLayout = (&'static str, &'static [PanelLayout]);

/// The fixture: three clusters created through the CONTROL plane — the only way a routing
/// control exists — each with the address it publishes for this data plane.
///
/// They differ in how much they host: two panels with four controls between them, one
/// panel with two, and a cluster whose only panel is the one it was created with, hosting
/// nothing. Control names repeat across clusters, so nothing can be told apart by name.
async fn fixture(router: &MultiServiceRouter) -> Vec<Cluster> {
    let layout: &[ClusterLayout] = &[
        (
            "alpha",
            &[
                ("alpha-panel-one", &["control-a", "control-b", "control-c"]),
                ("alpha-panel-two", &["control-a"]),
            ],
        ),
        ("beta", &[("beta-panel-one", &["control-a", "control-b"])]),
        ("gamma", &[]),
    ];

    let mut clusters = Vec::new();
    for (name, panels) in layout {
        let arn = create_cluster(router, &format!("scoped-{name}")).await;
        let mut created = Vec::new();
        for (panel_name, control_names) in *panels {
            let mut panel = create_control_panel(router, &arn, panel_name).await;
            for control_name in *control_names {
                let control = create_routing_control(router, &panel, control_name).await;
                panel.controls.push(control);
            }
            created.push(panel);
        }
        let endpoint = published_endpoint(router, &arn, name).await;
        clusters.push(Cluster {
            name,
            arn,
            endpoint,
            panels: created,
        });
    }
    clusters
}

/// RULE: an unfiltered `ListRoutingControls` sent to a cluster's own published endpoint
/// reports exactly the routing controls that cluster hosts, in ARN order, whatever page
/// size it is walked with — never a routing control of another cluster.
#[tokio::test]
async fn an_unfiltered_listing_reports_the_routing_controls_of_the_cluster_addressed() {
    let router = emulator_at(BASE);
    let clusters = fixture(&router).await;
    let account_total: usize = clusters
        .iter()
        .map(|cluster| cluster.control_arns().len())
        .sum();

    // The page sizes: every one from 1 to one past the whole ACCOUNT's set — so a size
    // bigger than the cluster's own set is covered — plus the call that names none, which
    // takes the modelled default of 500.
    let mut page_sizes: Vec<Option<u32>> = (1..=(account_total as u32 + 1)).map(Some).collect();
    page_sizes.push(None);

    // The path forms an SDK sends a published endpoint under: the endpoint's own path, and
    // that path with this protocol's bare `/` request URI appended to it.
    let suffixes = ["", "/"];

    for cluster in &clusters {
        let expected = cluster.control_arns();
        for suffix in suffixes {
            for max_results in &page_sizes {
                let case = format!(
                    "cluster {} at {}{suffix} with MaxResults {max_results:?}",
                    cluster.name, cluster.endpoint
                );
                let listed = list_all_at(
                    &router,
                    &cluster.endpoint,
                    suffix,
                    None,
                    *max_results,
                    account_total + 1,
                    &case,
                )
                .await;
                let arns = listed_arns(&listed);
                assert_eq!(
                    arns, expected,
                    "case {case}: the cluster endpoint must report exactly the routing \
                     controls that cluster hosts, got {arns:?}"
                );

                // Every entry is a control of one of THIS cluster's panels: the hosting
                // panel it reports is the join the control plane's registry backs.
                let panels: Vec<&str> = cluster
                    .panels
                    .iter()
                    .map(|panel| panel.arn.as_str())
                    .collect();
                for entry in &listed {
                    let panel = entry["ControlPanelArn"].as_str().unwrap_or_default();
                    assert!(
                        panels.contains(&panel),
                        "case {case}: every entry must name a control panel of this \
                         cluster, got {panel:?} outside {panels:?}"
                    );
                }
            }
        }
    }
}

/// RULE: a `ControlPanelArn` at a cluster's endpoint reports that panel's routing controls
/// when the panel is one that cluster hosts, and is not found when it belongs to another
/// cluster — the endpoint serves its own cluster, so another cluster's panel is as unknown
/// there as one no control-plane resource was minted for.
#[tokio::test]
async fn a_control_panel_filter_is_served_only_at_its_own_clusters_endpoint() {
    let router = emulator_at(BASE);
    let clusters = fixture(&router).await;

    for cluster in &clusters {
        // Its own panels: the filter narrows the cluster's set to that panel.
        for panel in &cluster.panels {
            let case = format!(
                "cluster {} at {} filtered by its own {}",
                cluster.name, cluster.endpoint, panel.name
            );
            let mut expected: Vec<String> = panel
                .controls
                .iter()
                .map(|control| control.arn.clone())
                .collect();
            expected.sort();
            let listed = list_all_at(
                &router,
                &cluster.endpoint,
                "",
                Some(&panel.arn),
                Some(1),
                expected.len() + 1,
                &case,
            )
            .await;
            let arns = listed_arns(&listed);
            assert_eq!(
                arns, expected,
                "case {case}: a filter by a panel of this cluster must report that \
                 panel's controls, got {arns:?}"
            );
        }

        // Every panel of every OTHER cluster, which this endpoint does not serve.
        for other in &clusters {
            if other.arn == cluster.arn {
                continue;
            }
            for panel in &other.panels {
                let case = format!(
                    "cluster {} at {} filtered by {}'s {}",
                    cluster.name, cluster.endpoint, other.name, panel.name
                );
                let (status, body) = call_at(
                    &router,
                    &cluster.endpoint,
                    "",
                    "ListRoutingControls",
                    &json!({ "ControlPanelArn": panel.arn }),
                    &case,
                )
                .await;
                assert_eq!(
                    status, RESOURCE_NOT_FOUND_STATUS,
                    "case {case}: a panel of another cluster is not served here, got \
                     {status} with {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "ResourceNotFoundException",
                    "case {case}: expected the not-found class, got {body}"
                );
                assert_eq!(
                    error_message(&body),
                    format!("Control panel not found: '{}'", panel.arn),
                    "case {case}: expected the control-panel not-found sentence, got {body}"
                );
                assert_eq!(
                    body["resourceType"].as_str(),
                    Some("ControlPanel"),
                    "case {case}: the refusal reports the kind of resource looked up, got \
                     {body}"
                );
            }
        }
    }
}

/// RULE: the cluster a listing is about comes from the ADDRESS it was sent to, so a
/// request that names no cluster — one addressed to this emulator's own endpoint, which is
/// no cluster's — is held to no cluster and is answered the account's whole set.
#[tokio::test]
async fn an_address_that_names_no_cluster_is_held_to_none() {
    let router = emulator_at(BASE);
    let clusters = fixture(&router).await;

    let mut expected: Vec<String> = clusters
        .iter()
        .flat_map(|cluster| cluster.control_arns())
        .collect();
    expected.sort();

    let case = format!("the emulator's own endpoint {BASE}");
    let listed = list_all_at(
        &router,
        BASE,
        "/",
        None,
        Some(2),
        expected.len() + 1,
        &case,
    )
    .await;
    let arns = listed_arns(&listed);
    assert_eq!(
        arns, expected,
        "case {case}: an address naming no cluster reports the account's whole set, got \
         {arns:?}"
    );

    // And the set it reports is strictly bigger than any one cluster's, so the rows above
    // are not vacuous: the clusters really do hold different routing controls.
    for cluster in &clusters {
        let own = cluster.control_arns();
        assert!(
            own.len() < expected.len(),
            "case cluster {}: the fixture must host less than the account's whole set, \
             got {} of {}",
            cluster.name,
            own.len(),
            expected.len()
        );
    }
}
