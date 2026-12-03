// SPDX-License-Identifier: CC0-1.0

//! What the hosted zone of a Cloud Map PUBLIC DNS namespace answers — end to end across Cloud
//! Map and Route 53 on one assembled emulator.
//!
//! RULE under test, the same one the in-VPC reading is held to
//! (`cloud_map_private_namespace_in_vpc_dns`): the name of a Cloud Map service is answered with
//! the record of EVERY instance registered right then, because Cloud Map publishes one record
//! set per instance under `<service>.<namespace>` as the members of one routing group, and
//! "Route 53 returns the applicable value for up to eight instances" for the MULTIVALUE policy
//! (`DnsConfig$RoutingPolicy`) — while a WEIGHTED service's group answers with one member. A
//! name of the namespace no instance registers is a name the zone does not hold.
//!
//! A public DNS namespace IS a Route 53 public hosted zone ("`HostedZoneId` — The ID for the
//! Route 53 hosted zone that Cloud Map creates when you create a namespace",
//! `DnsProperties$HostedZoneId`), delegated to the four name servers its delegation set
//! publishes (`DelegationSet$NameServers`) — so the zone Cloud Map reports is read here through
//! Route 53's own operations, which is what a client following that delegation reaches.
//!
//! The rows differ along what the rule generalises over: the routing policy of the group (the
//! default and `WEIGHTED`), how many instances are registered (one, two, three) and the TTL the
//! service declares.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The `X-Amz-Target` prefix of Cloud Map's `awsJson1_1` operations.
const CLOUD_MAP_TARGET_PREFIX: &str = "Route53AutoNaming_v20170314";

/// The public DNS namespace every service below lives in. A name under the second-level domain
/// RFC 2606 §3 reserves for documentation, so no row names anything the public DNS delegates.
const NAMESPACE: &str = "cloudmappublic.example.com";

/// The response codes a zone answers a simulated query with (`DNSRCode`).
const NOERROR: &str = "NOERROR";
/// See [`NOERROR`].
const NXDOMAIN: &str = "NXDOMAIN";

/// How many name servers a hosted zone's delegation set publishes: "a delegation set, which is
/// a group of four Route 53 name servers" (`DelegationSet$NameServers`).
const DELEGATION_SET_SIZE: usize = 4;

/// The instance attribute an `A` record's value is read from (`RegisterInstance$Attributes`).
const ATTRIBUTE_IPV4: &str = "AWS_INSTANCE_IPV4";

/// How long a poll on an operation keeps looking before it gives up — generous, so how fast the
/// host runs never decides the outcome; the loop waits for the operation's own terminal status.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One emulator carrying Cloud Map and Route 53 over ONE shared engine, as the production router
/// mounts them: the zone Cloud Map creates is the zone Route 53 is asked about.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_servicediscovery_route53autonaming_v20170314::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request here; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// One Cloud Map call that must be served, answered with its body.
async fn cloud_map(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("servicediscovery.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("{CLOUD_MAP_TARGET_PREFIX}.{operation}"),
        )
        .header("authorization", authorization("servicediscovery"))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("serialize the request body"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected Cloud Map {operation} to answer 200, got {status} with \
         {answered}"
    );
    answered
}

/// One Amazon Route 53 read over its restXml wire, answered with its document.
async fn route53(router: &MultiServiceRouter, uri: &str, case: &str) -> String {
    let request = http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", format!("route53.{REGION}.amazonaws.com"))
        .header("content-type", "application/xml")
        .header("authorization", authorization("route53"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from Route 53 at {uri}, got {status} with {payload}"
    );
    payload
}

/// The Cloud Map operation under `operation_id`, polled until it reaches a TERMINAL status — the
/// loop looks again for the CONDITION rather than waiting a span, the way a client does.
async fn settled_operation(router: &MultiServiceRouter, operation_id: &str, case: &str) -> Value {
    let started = Instant::now();
    loop {
        let read = cloud_map(
            router,
            "GetOperation",
            json!({ "OperationId": operation_id }),
            case,
        )
        .await;
        let operation = read["Operation"].clone();
        let status = operation["Status"].as_str().unwrap_or_default().to_string();
        if status == "SUCCESS" || status == "FAIL" {
            assert_eq!(
                status, "SUCCESS",
                "case {case:?}: expected the operation to succeed, got {operation}"
            );
            return operation;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected the operation to settle, last status {status:?} with \
             {operation}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// What a simulated query of the zone `zone_id` for `name` of `record_type` was answered with:
/// the response code, and the record data entries of the answer — "information similar to what
/// you would expect from the answer section of the dig command" (`TestDNSAnswer`), which is the
/// same reading the zone's own name servers answer a query over the wire with.
async fn answered(
    router: &MultiServiceRouter,
    zone_id: &str,
    name: &str,
    record_type: &str,
    case: &str,
) -> (String, Vec<String>) {
    let document = route53(
        router,
        &format!(
            "/2013-04-01/testdnsanswer?hostedzoneid={}&recordname={}&recordtype={record_type}",
            form_encode(zone_id),
            form_encode(name)
        ),
        case,
    )
    .await;
    let code = opt_element(&document, "ResponseCode").unwrap_or_else(|| {
        panic!("case {case:?}: expected a ResponseCode in {document}")
    });
    (code, elements(&document, "RecordDataEntry"))
}

/// One row: the Cloud Map service a case creates, the instances it registers and how many of
/// their records ONE answer carries.
struct Row {
    case: &'static str,
    service: &'static str,
    /// The `RoutingPolicy` the `DnsConfig` names, or `None` to leave the member out (the
    /// default, `MULTIVALUE`).
    routing_policy: Option<&'static str>,
    ttl: i64,
    /// The addresses registered, one instance each.
    addresses: &'static [&'static str],
    /// How many of them ONE answer carries: every one for a multivalue group, one for a weighted
    /// group.
    answers_per_query: usize,
}

const ROWS: &[Row] = &[
    Row {
        case: "two instances on the default routing policy",
        service: "web",
        routing_policy: None,
        ttl: 60,
        addresses: &["192.0.2.11", "192.0.2.12"],
        answers_per_query: 2,
    },
    Row {
        case: "three instances on MULTIVALUE named explicitly",
        service: "api",
        routing_policy: Some("MULTIVALUE"),
        ttl: 15,
        addresses: &["192.0.2.21", "192.0.2.22", "192.0.2.23"],
        answers_per_query: 3,
    },
    Row {
        case: "two instances on WEIGHTED, which answers with one of them",
        service: "weighted",
        routing_policy: Some("WEIGHTED"),
        ttl: 30,
        addresses: &["192.0.2.31", "192.0.2.32"],
        answers_per_query: 1,
    },
    Row {
        case: "a single instance",
        service: "solo",
        routing_policy: None,
        ttl: 10,
        addresses: &["192.0.2.41"],
        answers_per_query: 1,
    },
];

/// Create the public DNS namespace and answer the hosted zone id it reports.
async fn namespace_zone(router: &MultiServiceRouter) -> (String, String) {
    let case = "setup";
    let created = cloud_map(
        router,
        "CreatePublicDnsNamespace",
        json!({ "Name": NAMESPACE, "CreatorRequestId": "cloud-map-public-zone" }),
        case,
    )
    .await;
    let operation_id = created["OperationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {created}"))
        .to_string();
    let settled = settled_operation(router, &operation_id, case).await;
    let namespace = settled["Targets"]["NAMESPACE"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a NAMESPACE target, got {settled}"))
        .to_string();
    let read = cloud_map(router, "GetNamespace", json!({ "Id": namespace }), case).await;
    let zone_id = read["Namespace"]["Properties"]["DnsProperties"]["HostedZoneId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a HostedZoneId, got {read}"))
        .to_string();
    (namespace, zone_id)
}

#[tokio::test]
async fn a_public_namespaces_zone_answers_every_registered_instance_of_its_services() {
    let router = emulator();
    let (namespace, zone_id) = namespace_zone(&router).await;

    // The namespace's zone is a zone Route 53 HOLDS, delegated to the four name servers its
    // delegation set publishes — which is what a client following the delegation resolves.
    let read_zone = route53(
        &router,
        &format!("/2013-04-01/hostedzone/{zone_id}"),
        "the namespace's own zone",
    )
    .await;
    assert_eq!(
        element(&read_zone, "Name"),
        format!("{NAMESPACE}."),
        "expected the zone to carry the namespace's name, got {read_zone}"
    );
    let name_servers = elements(&read_zone, "NameServer");
    assert_eq!(
        name_servers.len(),
        DELEGATION_SET_SIZE,
        "expected {DELEGATION_SET_SIZE} name servers in the delegation set, got \
         {name_servers:?}"
    );
    let mut distinct = name_servers.clone();
    distinct.sort();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        name_servers.len(),
        "expected four name servers a client can tell apart, got {name_servers:?}"
    );

    for row in ROWS {
        let case = row.case;
        let mut dns_config = json!({ "DnsRecords": [{ "Type": "A", "TTL": row.ttl }] });
        if let Some(policy) = row.routing_policy {
            dns_config["RoutingPolicy"] = json!(policy);
        }
        let created = cloud_map(
            &router,
            "CreateService",
            json!({
                "Name": row.service,
                "NamespaceId": namespace.clone(),
                "DnsConfig": dns_config,
            }),
            case,
        )
        .await;
        let service_id = created["Service"]["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected the service's Id, got {created}"))
            .to_string();
        let name = format!("{}.{NAMESPACE}", row.service);

        // Nothing is registered yet, so the zone holds no name there at all.
        let (code, records) = answered(&router, &zone_id, &name, "A", case).await;
        assert_eq!(
            (code.as_str(), records.as_slice()),
            (NXDOMAIN, [].as_slice()),
            "case {case:?}: with no instance registered, {name} must be a name the zone does \
             not hold"
        );

        for (index, address) in row.addresses.iter().enumerate() {
            let registered = cloud_map(
                &router,
                "RegisterInstance",
                json!({
                    "ServiceId": service_id.clone(),
                    "InstanceId": format!("{}-{index}", row.service),
                    "Attributes": { ATTRIBUTE_IPV4: address },
                }),
                case,
            )
            .await;
            let operation_id = registered["OperationId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected an OperationId, got {registered}")
                })
                .to_string();
            settled_operation(&router, &operation_id, case).await;
        }

        let (code, records) = answered(&router, &zone_id, &name, "A", case).await;
        assert_eq!(
            code, NOERROR,
            "case {case:?}: expected {name} to be answered {NOERROR}, got {records:?}"
        );
        assert_eq!(
            records.len(),
            row.answers_per_query,
            "case {case:?}: expected {} record(s) for {name}, got {records:?}",
            row.answers_per_query
        );
        for record in &records {
            assert!(
                row.addresses.contains(&record.as_str()),
                "case {case:?}: expected a registered address among {:?} for {name}, got \
                 {record:?}",
                row.addresses
            );
        }
        if row.answers_per_query == row.addresses.len() {
            let mut answered_values = records.clone();
            answered_values.sort();
            let mut expected: Vec<String> =
                row.addresses.iter().map(|value| value.to_string()).collect();
            expected.sort();
            assert_eq!(
                answered_values, expected,
                "case {case:?}: expected {name} to be answered with every registered \
                 instance's address, got {answered_values:?}"
            );
        }

        // A name of the namespace no service of it registers is a name the zone does not hold,
        // whatever its siblings publish.
        let unregistered = format!("absent-{}.{NAMESPACE}", row.service);
        let (code, records) = answered(&router, &zone_id, &unregistered, "A", case).await;
        assert_eq!(
            (code.as_str(), records.as_slice()),
            (NXDOMAIN, [].as_slice()),
            "case {case:?}: expected {unregistered} to be a name the zone does not hold"
        );

        // Deregistering an instance takes its record out of the answer, and deregistering every
        // instance takes the name out of the zone.
        let gone = format!("{}-0", row.service);
        let removed = cloud_map(
            &router,
            "DeregisterInstance",
            json!({ "ServiceId": service_id.clone(), "InstanceId": gone }),
            case,
        )
        .await;
        let operation_id = removed["OperationId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {removed}"))
            .to_string();
        settled_operation(&router, &operation_id, case).await;
        let (code, records) = answered(&router, &zone_id, &name, "A", case).await;
        if row.addresses.len() == 1 {
            assert_eq!(
                (code.as_str(), records.as_slice()),
                (NXDOMAIN, [].as_slice()),
                "case {case:?}: with its only instance deregistered, {name} must be a name the \
                 zone does not hold"
            );
            continue;
        }
        assert_eq!(
            code, NOERROR,
            "case {case:?}: expected {name} to still be answered {NOERROR}, got {records:?}"
        );
        assert!(
            !records.contains(&row.addresses[0].to_string()),
            "case {case:?}: expected the deregistered instance's address to be gone from \
             {name}, got {records:?}"
        );
        for record in &records {
            assert!(
                row.addresses[1..].contains(&record.as_str()),
                "case {case:?}: expected an address still registered for {name}, got {record:?}"
            );
        }

        for index in 1..row.addresses.len() {
            let removed = cloud_map(
                &router,
                "DeregisterInstance",
                json!({
                    "ServiceId": service_id.clone(),
                    "InstanceId": format!("{}-{index}", row.service),
                }),
                case,
            )
            .await;
            let operation_id = removed["OperationId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {removed}"))
                .to_string();
            settled_operation(&router, &operation_id, case).await;
        }
        let (code, records) = answered(&router, &zone_id, &name, "A", case).await;
        assert_eq!(
            (code.as_str(), records.as_slice()),
            (NXDOMAIN, [].as_slice()),
            "case {case:?}: with every instance deregistered, {name} must be a name the zone \
             does not hold"
        );
    }
}
