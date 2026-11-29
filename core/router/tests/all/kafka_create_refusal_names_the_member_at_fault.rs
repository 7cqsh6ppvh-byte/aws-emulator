// SPDX-License-Identifier: CC0-1.0

//! WHICH member an Amazon MSK create blames, when more than one thing about the request could
//! be wrong.
//!
//! RULE: an admission gate refuses only a value the service's OWN published catalog does not
//! offer for the request as made — so every Apache Kafka version the catalog publishes as
//! offered to the broker category the request's `InstanceType` names is admitted — and the
//! refusal a create answers names the member that really is at fault. A create whose client
//! subnets the account's Amazon EC2 inventory holds none of is therefore refused
//! `BadRequestException` (HTTP 400) naming `brokerNodeGroupInfo`, in Amazon MSK's own fixed
//! sentence for a client subnet it could not resolve, WHATEVER offered version the request
//! names: a gate that refused an offered version would preempt that resolution and steer the
//! client at a member it must not change, which it would then retry with a placement the
//! service has still never checked.
//!
//! The counterpart holds too: where the version really is one the category is not offered, the
//! refusal names `kafkaVersion` — that fault is answered from the REQUEST alone, ahead of
//! anything resolved against another service's inventory.
//!
//! This suite lives beside the router because the subnets are Amazon EC2's: the VPC and the
//! subnets an accepted row is placed in are minted by the real EC2 operations on the SAME
//! engine that serves Amazon MSK, so every refusal here is grounded in what EC2 actually
//! answered rather than in silence.
//!
//! The rows differ along what the rule generalises over: the broker CATEGORY and its instance
//! family (the standard `kafka.*` families and the Express `express.*` one), the VERSION the
//! request names — every version the catalog publishes as offered, read off the wire, plus
//! deprecated rows of the same catalog and a value it publishes no row for — and the create
//! that carries the placement (`CreateCluster`'s own body and `CreateClusterV2`'s provisioned
//! one).
//!
//! Error source: `smithy_query(query="operation", operation="CreateCluster,CreateClusterV2")`
//! on the kafka model — `BadRequestException`, `errorKind` client, `httpError` 400, with
//! members `invalidParameter` and `message`.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// What Amazon MSK answers a create whose client subnets EC2 holds none of: one fixed
/// sentence (its apostrophe is U+2019), with no value of the request in it. Written out here
/// rather than read from the service's own constant, so the wording is pinned by this suite
/// instead of by the code under test.
const SUBNETS_ABSENT_MESSAGE: &str =
    "One or more of the specified client subnets don\u{2019}t exist.";

/// The member a refusal names when the placement is at fault: the request member that CARRIES
/// the placement, not the list inside it.
const PLACEMENT_MEMBER: &str = "brokerNodeGroupInfo";

/// The member a refusal names when the Apache Kafka version is at fault.
const VERSION_MEMBER: &str = "kafkaVersion";

/// How many brokers an accepted row asks for: one per Availability Zone the placement spans,
/// which is how Amazon MSK lays a cluster's brokers out.
const BROKERS: u32 = 2;

/// Ids in Amazon EC2's two published id forms that EC2 holds no subnet for, whatever else the
/// request says.
const ABSENT_SUBNETS: [&str; 2] = ["subnet-0f1e2d3c4b5a69780", "subnet-1a2b3c4d"];

/// The broker categories a provisioned cluster's brokers come in, with an instance type of
/// each: the standard families are the `kafka.*` ones and the Express family is `express.*`
/// (`BrokerNodeGroupInfo$InstanceType`).
const CATEGORIES: [(&str, &str); 2] = [
    ("standard", "kafka.m5.large"),
    ("express", "express.m7g.large"),
];

/// The name of the Express category above, which is the one the lines below are offered to.
const EXPRESS: &str = "express";

/// The Apache Kafka lines Amazon MSK offers the EXPRESS brokers ALONE: the catalog publishes
/// them as offered, yet a create naming one with a `kafka.*` instance type is refused.
///
/// Source: the Amazon MSK Developer Guide's "Supported Apache Kafka versions"
/// (<https://docs.aws.amazon.com/msk/latest/developerguide/supported-kafka-versions.html>),
/// where the newest KRaft line is listed for the Express brokers only. WRITTEN OUT here rather
/// than read from the service, so what this suite expects a create to admit is pinned by the
/// published catalog plus this one documented narrowing and never by the gate under test.
const EXPRESS_ONLY_VERSIONS: [&str; 1] = ["4.2.x.kraft"];

/// Whether a create whose brokers are of `category` must be ADMITTED on `version`: the catalog
/// publishes that version as offered ([`published_catalog`]) and, for the standard brokers, it
/// is not one of the lines above.
fn must_be_admitted(category: &str, version: &str, catalog: &[(String, bool)]) -> bool {
    let offered = catalog
        .iter()
        .any(|(published, offered)| published == version && *offered);
    offered && (category == EXPRESS || !EXPRESS_ONLY_VERSIONS.contains(&version))
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request to that service; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One answer: its HTTP status and its body as JSON (`Value::Null` when it is not JSON).
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    /// The wire error code (`__type` of the restJson1 error envelope), or `""` on success.
    fn error_code(&self) -> &str {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The error envelope's message, or `""` when there is none.
    fn message(&self) -> &str {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The member the refusal names at fault, or `""` when it names none.
    fn invalid_parameter(&self) -> &str {
        self.body
            .get("invalidParameter")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

/// Call one Amazon MSK operation over its restJson1 wire.
async fn kafka(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Reply {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("serialize the request body"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("kafka.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("kafka"))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    Reply { status, body }
}

/// One ec2Query action that must succeed, answered with its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with {text}"
    );
    text
}

/// One emulator carrying Amazon EC2 and Amazon MSK over ONE shared engine, as the production
/// router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kafka_kafka::EmulatedService::new(
        engine,
    ));
    router
}

/// The subnets an accepted row is placed in: one per Availability Zone, minted by EC2 itself,
/// so an accepted create is placed in subnets the account really has.
async fn ec2_subnets(router: &MultiServiceRouter) -> Vec<String> {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.90.0.0/16")]).await,
        "vpcId",
    );
    let mut subnets = Vec::new();
    for (cidr, zone) in [("10.90.1.0/24", "us-west-2a"), ("10.90.2.0/24", "us-west-2b")] {
        subnets.push(element(
            &ec2(
                router,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", cidr),
                    ("AvailabilityZone", zone),
                ],
            )
            .await,
            "subnetId",
        ));
    }
    subnets
}

/// Every version `ListKafkaVersions` publishes, each once in published order, together with
/// whether the catalog publishes it as OFFERED — read off the wire, so this suite's view of
/// the catalog is the one a client gets.
async fn published_catalog(router: &MultiServiceRouter) -> Vec<(String, bool)> {
    let reply = kafka(router, "GET", "/v1/kafka-versions", None).await;
    assert_eq!(
        reply.status, 200,
        "setup: ListKafkaVersions must succeed, got {} with {}",
        reply.status, reply.body
    );
    let rows = reply
        .body
        .get("kafkaVersions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| panic!("setup: expected a kafkaVersions list, got {}", reply.body));
    let mut catalog: Vec<(String, bool)> = Vec::new();
    for row in rows {
        let version = row
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("setup: a published row without a version: {row}"))
            .to_string();
        // A version the catalog publishes on more than one row is offered whenever any of
        // those rows says so, which is what the service's own reader of the catalog does.
        let offered = row.get("status").and_then(Value::as_str) == Some("ACTIVE");
        match catalog.iter_mut().find(|(known, _)| *known == version) {
            Some((_, already)) => *already = *already || offered,
            None => catalog.push((version, offered)),
        }
    }
    assert!(
        !catalog.is_empty(),
        "setup: the catalog must publish at least one version"
    );
    catalog
}

/// A cluster name built from the parts of a case: a name carries letters, digits and hyphens,
/// so every other character becomes one.
fn cluster_name(parts: &[&str]) -> String {
    parts
        .join("-")
        .chars()
        .map(|character| match character.is_ascii_alphanumeric() {
            true => character,
            false => '-',
        })
        .collect()
}

/// A `CreateCluster` body asking for `version` on brokers of `instance_type`, placed in
/// `subnets`.
fn v1_body(name: &str, version: &str, instance_type: &str, subnets: &[String]) -> Value {
    json!({
        "clusterName": name,
        "kafkaVersion": version,
        "numberOfBrokerNodes": BROKERS,
        "brokerNodeGroupInfo": {
            "instanceType": instance_type,
            "clientSubnets": subnets,
        },
    })
}

/// The same configuration in `CreateClusterV2`'s provisioned body.
fn v2_body(name: &str, version: &str, instance_type: &str, subnets: &[String]) -> Value {
    json!({
        "clusterName": name,
        "provisioned": {
            "kafkaVersion": version,
            "numberOfBrokerNodes": BROKERS,
            "brokerNodeGroupInfo": {
                "instanceType": instance_type,
                "clientSubnets": subnets,
            },
        },
    })
}

/// The two creates that carry a provisioned placement: the operation's name, the URI it is
/// bound to, and the body builder for it.
type Create = (
    &'static str,
    &'static str,
    fn(&str, &str, &str, &[String]) -> Value,
);
const CREATES: [Create; 2] = [
    ("CreateCluster", "/v1/clusters", v1_body),
    ("CreateClusterV2", "/api/v2/clusters", v2_body),
];

/// Every cluster name `ListClustersV2` reports, over every page.
async fn listed_cluster_names(router: &MultiServiceRouter) -> Vec<String> {
    let mut names = Vec::new();
    let mut uri = "/api/v2/clusters".to_string();
    loop {
        let reply = kafka(router, "GET", &uri, None).await;
        assert_eq!(
            reply.status, 200,
            "a cluster listing must answer 200, got {} with {}",
            reply.status, reply.body
        );
        for cluster in reply
            .body
            .get("clusterInfoList")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if let Some(name) = cluster.get("clusterName").and_then(Value::as_str) {
                names.push(name.to_string());
            }
        }
        match reply.body.get("nextToken").and_then(Value::as_str) {
            Some(token) => uri = format!("/api/v2/clusters?nextToken={}", form_encode(token)),
            None => break,
        }
    }
    names
}

/// Assert `reply` refuses with the modelled `BadRequestException`, naming `parameter` at fault
/// and carrying `message`.
fn assert_refused(reply: &Reply, case: &str, parameter: &str, message: Option<&str>) {
    assert_eq!(
        (reply.status, reply.error_code()),
        (400, "BadRequestException"),
        "case {case:?}: expected a 400 BadRequestException, got {} with {}",
        reply.status,
        reply.body
    );
    assert_eq!(
        reply.invalid_parameter(),
        parameter,
        "case {case:?}: expected the refusal to name {parameter:?} at fault, got {}",
        reply.body
    );
    if let Some(expected) = message {
        assert_eq!(
            reply.message(),
            expected,
            "case {case:?}: expected the sentence {expected:?}, got {:?}",
            reply.message()
        );
    }
}

/// RULE: a create naming client subnets EC2 holds none of is refused on the PLACEMENT — in
/// MSK's fixed sentence, naming the member that carries it — for every version the catalog
/// publishes as offered to the request's broker category, while a version that category is
/// not offered is the fault the refusal names instead.
///
/// Which versions a category must ADMIT is decided by the published catalog and the one
/// documented narrowing above ([`must_be_admitted`]), never by the gate's own answer: a create
/// naming an offered version MUST be accepted when it is placed in EC2's own subnets, and MUST
/// be refused on the placement when it is not, so a gate that refused an offered version fails
/// the row rather than satisfying its other branch.
#[tokio::test]
async fn an_absent_placement_is_the_fault_named_for_every_offered_version() {
    let router = emulator();
    let subnets = ec2_subnets(&router).await;
    let absent: Vec<String> = ABSENT_SUBNETS.iter().map(|id| (*id).to_string()).collect();
    let catalog = published_catalog(&router).await;
    // The versions the rows walk: every version the catalog publishes as offered, and the
    // deprecated rows of the same catalog — a published version a create may NOT name, which
    // is what keeps the two halves of the rule apart — plus a value the catalog publishes no
    // row for at all.
    let mut candidates: Vec<String> = catalog
        .iter()
        .filter(|(_, offered)| *offered)
        .map(|(version, _)| version.clone())
        .collect();
    assert!(
        !candidates.is_empty(),
        "the catalog must publish at least one offered version"
    );
    let deprecated: Vec<String> = catalog
        .iter()
        .filter(|(_, offered)| !*offered)
        .map(|(version, _)| version.clone())
        .collect();
    assert!(
        !deprecated.is_empty(),
        "the catalog must publish at least one deprecated version"
    );
    // Three of the deprecated rows rather than all of them: the first published, the last, and
    // one in between, so the rows span that half of the catalog without walking it twice.
    for index in [0, deprecated.len() / 2, deprecated.len() - 1] {
        let version = deprecated[index].clone();
        if !candidates.contains(&version) {
            candidates.push(version);
        }
    }
    candidates.push("0.0.0-no-such-version".to_string());

    let mut accepted_names: Vec<String> = Vec::new();
    let mut refused_names: Vec<String> = Vec::new();
    let mut placement_refusals = 0usize;
    let mut admitted_rows = 0usize;
    for (category, instance_type) in CATEGORIES {
        for version in &candidates {
            for (operation, uri, body_of) in CREATES {
                // What this row requires of the create, decided ahead of either call from the
                // published catalog rather than from what the gate answers.
                let admitted = must_be_admitted(category, version, &catalog);
                // The SAME request, placed in EC2's own subnets.
                let accepted_name = cluster_name(&["placed", operation, category, version]);
                let case = format!("{operation} {category}/{version} placed in EC2's subnets");
                let accepted = kafka(
                    &router,
                    "POST",
                    uri,
                    Some(body_of(&accepted_name, version, instance_type, &subnets)),
                )
                .await;

                let refused_name = cluster_name(&["absent", operation, category, version]);
                let probe = format!("{operation} {category}/{version} placed in absent subnets");
                let refused = kafka(
                    &router,
                    "POST",
                    uri,
                    Some(body_of(&refused_name, version, instance_type, &absent)),
                )
                .await;

                if admitted {
                    admitted_rows += 1;
                    // A version the catalog publishes as offered to this category has to be
                    // taken: a create refused on it would steer the client at a member it must
                    // not change.
                    assert_eq!(
                        accepted.status, 200,
                        "case {case:?}: a version the catalog publishes as offered to the \
                         {category} brokers must be admitted, got {} with {}",
                        accepted.status, accepted.body
                    );
                    accepted_names.push(accepted_name.clone());
                    // So the placement is the only thing left wrong with the refused request —
                    // and that is what its refusal must say.
                    assert_refused(
                        &refused,
                        &probe,
                        PLACEMENT_MEMBER,
                        Some(SUBNETS_ABSENT_MESSAGE),
                    );
                    // The sentence is fixed text: it echoes neither the ids the request named
                    // nor the version it asked for.
                    for echoed in absent.iter().chain(std::iter::once(version)) {
                        assert!(
                            !refused.message().contains(echoed.as_str()),
                            "case {probe:?}: the refusal must carry no value of the request, \
                             got {:?}",
                            refused.message()
                        );
                    }
                    placement_refusals += 1;
                } else {
                    // The version is not one this category is offered, which is a fault in the
                    // request itself: it is named, and it is answered ahead of anything
                    // resolved against another service's inventory, so the same request with
                    // an absent placement is refused the same way.
                    assert_refused(&accepted, &case, VERSION_MEMBER, None);
                    assert_refused(&refused, &probe, VERSION_MEMBER, None);
                }
                refused_names.push(refused_name);
            }
        }
    }
    assert_eq!(
        placement_refusals, admitted_rows,
        "every row whose version the catalog offers must have reached the placement refusal, \
         got {placement_refusals} of {admitted_rows}"
    );
    assert!(
        admitted_rows >= candidates.len(),
        "the rows must span the offered catalog, got {admitted_rows} admitted row(s) across {} \
         candidate version(s)",
        candidates.len()
    );

    // And a refused create registered nothing, while every accepted one is enumerable: the
    // placement is resolved BEFORE anything is minted.
    let listed = listed_cluster_names(&router).await;
    for name in &accepted_names {
        assert!(
            listed.contains(name),
            "an accepted create must register {name:?}, got {listed:?}"
        );
    }
    for name in &refused_names {
        assert!(
            !listed.contains(name),
            "a refused create must register nothing, got {name:?} among {listed:?}"
        );
    }
}

/// RULE, on the other half: the create a version the catalog offers is admitted on MINTS a
/// cluster, and that cluster runs the version the request named and is placed in the subnets it
/// named — so the admission is an admission to a real cluster rather than a 200 over nothing.
///
/// The rows differ along the broker category and along the version: the OLDEST version the
/// catalog publishes as offered and the newest, which is the span a create is admitted over.
/// Whether each must be admitted comes from the catalog and the documented narrowing
/// ([`must_be_admitted`]), so a refusal of an offered version fails the row.
#[tokio::test]
async fn an_admitted_create_mints_a_cluster_running_the_version_it_named() {
    let router = emulator();
    let subnets = ec2_subnets(&router).await;
    let catalog = published_catalog(&router).await;
    let offered: Vec<String> = catalog
        .iter()
        .filter(|(_, offered)| *offered)
        .map(|(version, _)| version.clone())
        .collect();
    let edges = [
        ("the oldest offered version", offered.first()),
        ("the newest offered version", offered.last()),
    ];

    for (case, version) in edges {
        let version = version
            .unwrap_or_else(|| panic!("case {case:?}: the catalog publishes an offered version"));
        for (category, instance_type) in CATEGORIES {
            let case = format!("{case} on the {category} brokers");
            let name = cluster_name(&["round-trip", category, version]);
            let created = kafka(
                &router,
                "POST",
                "/v1/clusters",
                Some(v1_body(&name, version, instance_type, &subnets)),
            )
            .await;
            // A category is not offered every published line: the line it is not offered is
            // refused on the version, and every other has to be taken.
            if !must_be_admitted(category, version, &catalog) {
                assert_refused(&created, &case, VERSION_MEMBER, None);
                continue;
            }
            assert_eq!(
                created.status, 200,
                "case {case:?}: a version the catalog publishes as offered to the {category} \
                 brokers must be admitted, got {} with {}",
                created.status, created.body
            );
            let arn = created
                .body
                .get("clusterArn")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: the create minted no clusterArn"))
                .to_string();
            let described = kafka(
                &router,
                "GET",
                &format!("/v1/clusters/{}", form_encode(&arn)),
                None,
            )
            .await;
            assert_eq!(
                described.status, 200,
                "case {case:?}: the minted cluster must be readable, got {} with {}",
                described.status, described.body
            );
            assert_eq!(
                described
                    .body
                    .pointer("/clusterInfo/currentBrokerSoftwareInfo/kafkaVersion")
                    .and_then(Value::as_str),
                Some(version.as_str()),
                "case {case:?}: the cluster must report the version it was created on, got {}",
                described.body
            );
            assert_eq!(
                described
                    .body
                    .pointer("/clusterInfo/brokerNodeGroupInfo/clientSubnets")
                    .and_then(Value::as_array)
                    .map(|ids| ids
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<String>>()),
                Some(subnets.clone()),
                "case {case:?}: the cluster must report the subnets it was placed in, got {}",
                described.body
            );
        }
    }
}
