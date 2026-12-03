// SPDX-License-Identifier: CC0-1.0

//! What the Route 53 Resolver of a VPC answers for a Cloud Map PRIVATE DNS namespace — end to
//! end across Amazon EC2, Cloud Map, Route 53 and Route 53 Resolver on one assembled emulator.
//!
//! RULE under test: a query answered out of a private hosted zone associated with the VPC is
//! answered from the record sets of the ROUTING GROUP standing at the queried name and type, as
//! that group's own policy selects them — EVERY member of a multivalue group ("Route 53 responds
//! to DNS queries with up to eight healthy records", `ResourceRecordSet$MultiValueAnswer`) and
//! the single member a weighted group selects ("Route 53 then responds to queries based on the
//! ratio of a resource's weight to the total", `ResourceRecordSet$Weight`) — never the group's
//! first member alone. Cloud Map publishes one record set per registered instance under
//! `<service>.<namespace>`, all sharing that name and type and told apart by `SetIdentifier`
//! ("If you want Cloud Map to create a CNAME record … `RoutingPolicy` … MULTIVALUE: … Route 53
//! returns the applicable value for up to eight instances", `DnsConfig$RoutingPolicy`), so a
//! client inside the VPC resolving a Cloud Map service is answered with the record of every
//! instance registered right then: a deregistered instance's record is gone, and the name is
//! answered `NXDOMAIN` once the last instance is deregistered.
//!
//! Only an assembled emulator can pin it: the VPC and its subnet are Amazon EC2's records, the
//! namespace's hosted zone and its record sets are Route 53's — written by Cloud Map's own
//! `RegisterInstance`/`DeregisterInstance` — and which addresses answer DNS inside the VPC and
//! out of which zones is Route 53 Resolver's reading, the same one it hands every component that
//! carries a query from inside a VPC.
//!
//! The rows differ along what the rule generalises over: the record type the Cloud Map service
//! declares (`A`, `AAAA`, `SRV`, `CNAME`), the routing policy of the group (the default,
//! `MULTIVALUE` named explicitly, and `WEIGHTED`), how many instances are registered (one, two,
//! three) and the TTL the service declares.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_route53resolver_route53resolver::state::{
    Answer, Resolution, ResponseCode, StoredVpcDns,
};

use crate::query_wire::{element, form_encode};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The `X-Amz-Target` prefix of Cloud Map's `awsJson1_1` operations.
const CLOUD_MAP_TARGET_PREFIX: &str = "Route53AutoNaming_v20170314";

/// The network the namespace is visible inside, and the subnet of it the client sits in.
const VPC_CIDR: &str = "10.77.0.0/16";
/// See [`VPC_CIDR`].
const SUBNET_CIDR: &str = "10.77.1.0/24";

/// The VPC's own resolver: "the IP address of the DNS server is the base of the VPC network
/// range plus two" (Amazon VPC DNS), which is the address the rows query.
const VPC_RESOLVER: &str = "10.77.0.2";

/// The address inside the VPC the queries come from.
const CLIENT_ADDRESS: &str = "10.77.1.50";

/// The private DNS namespace every service below lives in.
const NAMESPACE: &str = "cloudmapvpc.internal";

/// The transport the queries are carried over, as a rule on an interface states one.
const PROTOCOL_UDP: &str = "udp";

/// The instance attributes a record's value is read from (`RegisterInstance$Attributes`).
const ATTRIBUTE_IPV4: &str = "AWS_INSTANCE_IPV4";
/// See [`ATTRIBUTE_IPV4`].
const ATTRIBUTE_IPV6: &str = "AWS_INSTANCE_IPV6";
/// See [`ATTRIBUTE_IPV4`].
const ATTRIBUTE_CNAME: &str = "AWS_INSTANCE_CNAME";
/// See [`ATTRIBUTE_IPV4`].
const ATTRIBUTE_PORT: &str = "AWS_INSTANCE_PORT";

/// How long a poll on an operation keeps looking before it gives up — generous, so how fast the
/// host runs never decides the outcome; the loop waits for the operation's own terminal status.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long the poll waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One emulator carrying Amazon EC2, Route 53, Route 53 Resolver and Cloud Map over ONE shared
/// engine, as the production router mounts them, with the engine kept beside it: the in-VPC
/// reading below is taken off that engine the way a component carrying a query takes it.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_route53resolver_route53resolver::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_servicediscovery_route53autonaming_v20170314::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    Emulator { router, engine }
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
    emulator: &Emulator,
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
    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    assert_eq!(
        status, 200,
        "case {case:?}: expected Cloud Map {operation} to answer 200, got {status} with \
         {answered}"
    );
    answered
}

/// One ec2Query action that must succeed, answered with its XML body.
async fn ec2(emulator: &Emulator, action: &str, params: &[(&str, &str)]) -> String {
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
    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with {text}"
    );
    text
}

/// The Cloud Map operation under `operation_id`, polled until it reaches a TERMINAL status — the
/// loop looks again for the CONDITION rather than waiting a span, the way a client does.
async fn settled_operation(emulator: &Emulator, operation_id: &str, case: &str) -> Value {
    let started = Instant::now();
    loop {
        let read = cloud_map(
            emulator,
            "GetOperation",
            json!({ "OperationId": operation_id }),
            case,
        )
        .await;
        let operation = read["Operation"].clone();
        // `OperationStatus`: SUBMITTED and PENDING are the statuses an operation is still
        // running in, SUCCESS and FAIL the terminal ones.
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

/// One instance a row registers: the id it is registered under and the attributes it carries.
struct Registered {
    instance_id: &'static str,
    attributes: Value,
}

/// One row: the Cloud Map service a case creates, the instances it registers and what the VPC's
/// resolver must answer for `<service>.<namespace>`.
struct Row {
    case: &'static str,
    /// The service's own name, which is the leftmost label of the name queried.
    service: &'static str,
    /// The record type the service declares, which is also the type the rows query.
    record_type: &'static str,
    /// The `RoutingPolicy` the `DnsConfig` names, or `None` to leave the member out (the
    /// default, `MULTIVALUE`).
    routing_policy: Option<&'static str>,
    /// The TTL the declared record carries.
    ttl: i64,
    /// The instances registered, in registration order.
    instances: Vec<Registered>,
    /// The record values each registered instance contributes, in the same order.
    values: Vec<String>,
    /// How many of those values ONE answer carries: every member for a multivalue group, one for
    /// a weighted one.
    answers_per_query: usize,
}

/// The `SRV` record data `DnsRecord$Type` fixes for one instance: "priority weight port
/// service-hostname", with "the values of `priority` and `weight` … both set to `1`" and the
/// service-hostname "a concatenation of … `InstanceId` …, the name of the service [and] the name
/// of the namespace".
fn srv_value(instance_id: &str, service: &str, port: &str) -> String {
    format!("1 1 {port} {instance_id}.{service}.{NAMESPACE}")
}

/// The fully qualified name a Cloud Map service answers at, as a zone holds a name.
fn service_name(service: &str) -> String {
    format!("{service}.{NAMESPACE}.")
}

/// The rows, built once: every one of them stands up its own Cloud Map service in the one
/// namespace.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an A service with two instances, on the default routing policy",
            service: "web",
            record_type: "A",
            routing_policy: None,
            ttl: 10,
            instances: vec![
                Registered {
                    instance_id: "web-1",
                    attributes: json!({ ATTRIBUTE_IPV4: "10.77.0.11" }),
                },
                Registered {
                    instance_id: "web-2",
                    attributes: json!({ ATTRIBUTE_IPV4: "10.77.0.12" }),
                },
            ],
            values: vec!["10.77.0.11".to_string(), "10.77.0.12".to_string()],
            answers_per_query: 2,
        },
        Row {
            case: "an A service with three instances, on MULTIVALUE named explicitly",
            service: "api",
            record_type: "A",
            routing_policy: Some("MULTIVALUE"),
            ttl: 60,
            instances: vec![
                Registered {
                    instance_id: "api-1",
                    attributes: json!({ ATTRIBUTE_IPV4: "10.77.2.21" }),
                },
                Registered {
                    instance_id: "api-2",
                    attributes: json!({ ATTRIBUTE_IPV4: "10.77.2.22" }),
                },
                Registered {
                    instance_id: "api-3",
                    attributes: json!({ ATTRIBUTE_IPV4: "10.77.2.23" }),
                },
            ],
            values: vec![
                "10.77.2.21".to_string(),
                "10.77.2.22".to_string(),
                "10.77.2.23".to_string(),
            ],
            answers_per_query: 3,
        },
        Row {
            case: "an AAAA service with two instances",
            service: "sixweb",
            record_type: "AAAA",
            routing_policy: None,
            ttl: 30,
            instances: vec![
                Registered {
                    instance_id: "six-1",
                    attributes: json!({ ATTRIBUTE_IPV6: "2001:db8::11" }),
                },
                Registered {
                    instance_id: "six-2",
                    attributes: json!({ ATTRIBUTE_IPV6: "2001:db8::12" }),
                },
            ],
            values: vec!["2001:db8::11".to_string(), "2001:db8::12".to_string()],
            answers_per_query: 2,
        },
        Row {
            case: "an SRV service with two instances carrying a port and an address",
            service: "broker",
            record_type: "SRV",
            routing_policy: None,
            ttl: 10,
            instances: vec![
                Registered {
                    instance_id: "broker-1",
                    attributes: json!({
                        ATTRIBUTE_IPV4: "10.77.3.31",
                        ATTRIBUTE_PORT: "9092",
                    }),
                },
                Registered {
                    instance_id: "broker-2",
                    attributes: json!({
                        ATTRIBUTE_IPV4: "10.77.3.32",
                        ATTRIBUTE_PORT: "9093",
                    }),
                },
            ],
            values: vec![
                srv_value("broker-1", "broker", "9092"),
                srv_value("broker-2", "broker", "9093"),
            ],
            answers_per_query: 2,
        },
        Row {
            case: "a WEIGHTED A service with two instances, which answers with one of them",
            service: "weighted",
            record_type: "A",
            routing_policy: Some("WEIGHTED"),
            ttl: 10,
            instances: vec![
                Registered {
                    instance_id: "weighted-1",
                    attributes: json!({ ATTRIBUTE_IPV4: "10.77.4.41" }),
                },
                Registered {
                    instance_id: "weighted-2",
                    attributes: json!({ ATTRIBUTE_IPV4: "10.77.4.42" }),
                },
            ],
            values: vec!["10.77.4.41".to_string(), "10.77.4.42".to_string()],
            answers_per_query: 1,
        },
        Row {
            // "If you want Cloud Map to create a CNAME record … RoutingPolicy … WEIGHTED"
            // (`DnsConfig$RoutingPolicy`), so a single-instance group is what a CNAME service is.
            case: "a WEIGHTED CNAME service with one instance",
            service: "alias",
            record_type: "CNAME",
            routing_policy: Some("WEIGHTED"),
            ttl: 20,
            instances: vec![Registered {
                instance_id: "alias-1",
                attributes: json!({ ATTRIBUTE_CNAME: "origin.example.com" }),
            }],
            values: vec!["origin.example.com".to_string()],
            answers_per_query: 1,
        },
    ]
}

/// Stand up the VPC, its subnet and the private DNS namespace inside it, answering the VPC id
/// and the namespace id.
async fn network_and_namespace(emulator: &Emulator) -> (String, String) {
    let case = "setup";
    let vpc = element(
        &ec2(emulator, "CreateVpc", &[("CidrBlock", VPC_CIDR)]).await,
        "vpcId",
    );
    ec2(
        emulator,
        "CreateSubnet",
        &[
            ("VpcId", vpc.as_str()),
            ("CidrBlock", SUBNET_CIDR),
            ("AvailabilityZone", &format!("{REGION}a")),
        ],
    )
    .await;
    let created = cloud_map(
        emulator,
        "CreatePrivateDnsNamespace",
        json!({ "Name": NAMESPACE, "Vpc": vpc }),
        case,
    )
    .await;
    let operation_id = created["OperationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {created}"))
        .to_string();
    let settled = settled_operation(emulator, &operation_id, case).await;
    let namespace = settled["Targets"]["NAMESPACE"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a NAMESPACE target, got {settled}"))
        .to_string();
    (vpc, namespace)
}

/// Create the Cloud Map service a row declares and answer its id.
async fn create_service(emulator: &Emulator, namespace: &str, row: &Row) -> String {
    let mut dns_config = json!({
        "DnsRecords": [{ "Type": row.record_type, "TTL": row.ttl }],
    });
    if let Some(policy) = row.routing_policy {
        dns_config["RoutingPolicy"] = json!(policy);
    }
    let created = cloud_map(
        emulator,
        "CreateService",
        json!({
            "Name": row.service,
            "NamespaceId": namespace,
            "DnsConfig": dns_config,
        }),
        row.case,
    )
    .await;
    created["Service"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: expected the service's Id, got {created}", row.case))
        .to_string()
}

/// Register `instance` into `service_id`, waiting for the registration's own operation to settle.
async fn register(emulator: &Emulator, service_id: &str, instance: &Registered, case: &str) {
    let registered = cloud_map(
        emulator,
        "RegisterInstance",
        json!({
            "ServiceId": service_id,
            "InstanceId": instance.instance_id,
            "Attributes": instance.attributes.clone(),
        }),
        case,
    )
    .await;
    let operation_id = registered["OperationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {registered}"))
        .to_string();
    settled_operation(emulator, &operation_id, case).await;
}

/// Deregister `instance_id` from `service_id`, waiting for the deregistration's own operation.
async fn deregister(emulator: &Emulator, service_id: &str, instance_id: &str, case: &str) {
    let removed = cloud_map(
        emulator,
        "DeregisterInstance",
        json!({ "ServiceId": service_id, "InstanceId": instance_id }),
        case,
    )
    .await;
    let operation_id = removed["OperationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {removed}"))
        .to_string();
    settled_operation(emulator, &operation_id, case).await;
}

/// What the VPC's own resolver answers a client inside the VPC for `name` of `record_type`: the
/// reading Route 53 Resolver hands every component that carries such a query, taken off the
/// shared engine the services above wrote.
fn answered(emulator: &Emulator, vpc: &str, name: &str, record_type: &str, case: &str) -> Answer {
    let plane = StoredVpcDns::of(&*emulator.engine)
        .unwrap_or_else(|| panic!("case {case:?}: the engine must vend the Resolver plane"));
    let view = plane.view_for_client(vpc, CLIENT_ADDRESS, &[]);
    match view.answer(VPC_RESOLVER, name, record_type, PROTOCOL_UDP) {
        Resolution::Answered(answer) => answer,
        other => panic!(
            "case {case:?}: expected the resolver at {VPC_RESOLVER} to answer a query for \
             {name} {record_type}, got {other:?}"
        ),
    }
}

/// The values of an answer, in the order the answer section carries them.
fn values_of(answer: &Answer) -> Vec<String> {
    answer
        .records
        .iter()
        .map(|record| record.value.clone())
        .collect()
}

/// Assert the answer is the authoritative one a private zone of the VPC gives, that it carries
/// `expected_count` records, that every record stands at `name`, carries `record_type` and a TTL
/// no greater than `ttl`, and that its values are drawn from `allowed` without repeating one.
fn assert_answer(
    case: &str,
    answer: &Answer,
    name: &str,
    record_type: &str,
    ttl: i64,
    allowed: &[String],
    expected_count: usize,
) {
    assert_eq!(
        answer.code,
        ResponseCode::NoError,
        "case {case:?}: expected {name} {record_type} to be answered NOERROR, got {answer:?}"
    );
    assert!(
        answer.authoritative,
        "case {case:?}: a private zone of the VPC is the authority for {name}, so the answer \
         must be authoritative, got {answer:?}"
    );
    let values = values_of(answer);
    assert_eq!(
        values.len(),
        expected_count,
        "case {case:?}: expected {expected_count} record(s) for {name} {record_type}, got \
         {values:?}"
    );
    for record in &answer.records {
        assert_eq!(
            record.name, name,
            "case {case:?}: expected every record to stand at {name}, got {record:?}"
        );
        assert_eq!(
            record.record_type, record_type,
            "case {case:?}: expected every record to be a {record_type}, got {record:?}"
        );
        assert!(
            record.ttl > 0 && record.ttl <= ttl,
            "case {case:?}: expected a TTL in 1..={ttl} on {name}, got {record:?}"
        );
        assert!(
            allowed.contains(&record.value),
            "case {case:?}: expected a value among {allowed:?} on {name}, got {record:?}"
        );
    }
    let mut unique = values.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        values.len(),
        "case {case:?}: expected each instance to be answered once for {name}, got {values:?}"
    );
}

#[tokio::test]
async fn the_vpc_resolver_answers_every_registered_instance_of_a_cloud_map_service() {
    let emulator = emulator();
    let (vpc, namespace) = network_and_namespace(&emulator).await;

    for row in rows() {
        let case = row.case;
        let service_id = create_service(&emulator, &namespace, &row).await;
        let name = service_name(row.service);

        // Before anything is registered the service publishes nothing, so the name is one the
        // zone holds no record at.
        let empty = answered(&emulator, &vpc, &name, row.record_type, case);
        assert_eq!(
            empty.code,
            ResponseCode::NxDomain,
            "case {case:?}: with no instance registered, {name} must be answered NXDOMAIN, got \
             {empty:?}"
        );

        for instance in &row.instances {
            register(&emulator, &service_id, instance, case).await;
        }

        // Every registered instance is one answer of the group: a multivalue group answers with
        // all of them, a weighted one with a single member.
        let full = answered(&emulator, &vpc, &name, row.record_type, case);
        assert_answer(
            case,
            &full,
            &name,
            row.record_type,
            row.ttl,
            &row.values,
            row.answers_per_query,
        );
        if row.answers_per_query == row.values.len() {
            let mut answered_values = values_of(&full);
            answered_values.sort();
            let mut expected = row.values.clone();
            expected.sort();
            assert_eq!(
                answered_values, expected,
                "case {case:?}: expected {name} to be answered with every registered \
                 instance's record, got {answered_values:?}"
            );
        }

        // An instance that is deregistered is no longer an answer, and the ones still
        // registered still are.
        let gone = row.instances[0].instance_id;
        deregister(&emulator, &service_id, gone, case).await;
        let remaining: Vec<String> = row.values[1..].to_vec();
        if remaining.is_empty() {
            let last = answered(&emulator, &vpc, &name, row.record_type, case);
            assert_eq!(
                last.code,
                ResponseCode::NxDomain,
                "case {case:?}: with the last instance deregistered, {name} must be answered \
                 NXDOMAIN, got {last:?}"
            );
            continue;
        }
        let after = answered(&emulator, &vpc, &name, row.record_type, case);
        assert_answer(
            case,
            &after,
            &name,
            row.record_type,
            row.ttl,
            &remaining,
            row.answers_per_query.min(remaining.len()),
        );
        assert!(
            !values_of(&after).contains(&row.values[0]),
            "case {case:?}: expected the deregistered instance's record to be gone from {name}, \
             got {after:?}"
        );

        // With every instance deregistered the name is gone from the zone altogether.
        for instance in &row.instances[1..] {
            deregister(&emulator, &service_id, instance.instance_id, case).await;
        }
        let empty = answered(&emulator, &vpc, &name, row.record_type, case);
        assert_eq!(
            empty.code,
            ResponseCode::NxDomain,
            "case {case:?}: with every instance deregistered, {name} must be answered NXDOMAIN, \
             got {empty:?}"
        );
    }
}

#[tokio::test]
async fn an_srv_instances_own_hostname_answers_its_address_inside_the_vpc() {
    // "If you specify values for AWS_INSTANCE_IPV4 … Cloud Map automatically creates A …
    // records that have the same name as the value of service-hostname in the SRV record"
    // (`RegisterInstance$Attributes`). That name holds ONE instance's address, so it is a single
    // record set rather than a group — the other half of the rule: a name a group does not stand
    // at is answered with the one record set there.
    let emulator = emulator();
    let (vpc, namespace) = network_and_namespace(&emulator).await;
    let case = "an SRV instance's own hostname";
    let row = Row {
        case,
        service: "hostnames",
        record_type: "SRV",
        routing_policy: None,
        ttl: 15,
        instances: vec![
            Registered {
                instance_id: "host-1",
                attributes: json!({ ATTRIBUTE_IPV4: "10.77.5.51", ATTRIBUTE_PORT: "8080" }),
            },
            Registered {
                instance_id: "host-2",
                attributes: json!({ ATTRIBUTE_IPV4: "10.77.5.52", ATTRIBUTE_PORT: "8081" }),
            },
        ],
        values: vec![
            srv_value("host-1", "hostnames", "8080"),
            srv_value("host-2", "hostnames", "8081"),
        ],
        answers_per_query: 2,
    };
    let service_id = create_service(&emulator, &namespace, &row).await;
    for instance in &row.instances {
        register(&emulator, &service_id, instance, case).await;
    }

    for (instance, address) in [("host-1", "10.77.5.51"), ("host-2", "10.77.5.52")] {
        let name = format!("{instance}.{}.{NAMESPACE}.", row.service);
        let answer = answered(&emulator, &vpc, &name, "A", case);
        assert_answer(
            case,
            &answer,
            &name,
            "A",
            row.ttl,
            &[address.to_string()],
            1,
        );
    }

    // And the service's own name answers both instances' SRV records at once.
    let name = service_name(row.service);
    let answer = answered(&emulator, &vpc, &name, "SRV", case);
    assert_answer(case, &answer, &name, "SRV", row.ttl, &row.values, 2);
}
