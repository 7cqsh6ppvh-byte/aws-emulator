// SPDX-License-Identifier: CC0-1.0

//! An ECS service registry whose Cloud Map service publishes an `SRV` record names its port
//! source exactly once, and the verdict is PROMPT.
//!
//! RULE: a `serviceRegistries` entry attached to a Cloud Map service that publishes a type
//! `SRV` DNS record has to name the ONE port that record publishes exactly once — either
//! `port` or the `containerName`+`containerPort` pair — so an entry naming no source, half a
//! pair or both sources is refused synchronously with the modelled
//! `InvalidParameterException` (HTTP 400) and leaves no ECS service behind, while an entry
//! naming exactly one source is accepted and reads back through `DescribeServices`. A
//! registry whose record carries an address and no port of its own (`A`) needs no source at
//! all, which is what makes the requirement the RECORD TYPE's rather than the request's
//! shape.
//!
//! Sources: `smithy_query(query="shape", shape="ServiceRegistry")` on the ecs model —
//! `containerName`/`containerPort`: "If the task definition that your service task specifies
//! uses the `awsvpc` network mode and a type SRV DNS record is used, you must specify either
//! a `containerName` and `containerPort` combination or a `port` value. However, you can't
//! specify both", and `port`: "The port value used if your service discovery service
//! specified an SRV record";
//! `smithy_query(query="operation", operation="CreateService,UpdateService")` for the
//! modelled `InvalidParameterException` each of them answers.
//!
//! This suite lives beside the router because the record type is CLOUD MAP's: the namespace
//! and every registry below are minted through Cloud Map's own API on the SAME engine that
//! serves Amazon ECS — the namespace create is asynchronous, so its operation is POLLED to
//! `SUCCESS` the way a client does — and the subnets the `awsvpc` placement names are minted
//! through Amazon EC2's. So every refusal here is computed from what those services actually
//! hold, and the create answers it rather than leaving the caller polling.
//!
//! The rows differ along what the rule generalises over: the record type the Cloud Map
//! service publishes, which of the three members the entry carries, and how many port
//! sources that adds up to (none, a half pair, one, two). `UpdateService` attaches the same
//! registries and is held to the same rule.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The EC2 API version a client sends in an ec2Query body.
const EC2_API_VERSION: &str = "2016-11-15";

/// The `X-Amz-Target` prefix of Amazon ECS's `awsJson1_1` operations.
const ECS_TARGET_PREFIX: &str = "AmazonEC2ContainerServiceV20141113";

/// The `X-Amz-Target` prefix of Cloud Map's `awsJson1_1` operations.
const CLOUD_MAP_TARGET_PREFIX: &str = "Route53AutoNaming_v20170314";

/// The cluster every service below is created in.
const CLUSTER: &str = "srvportsource";

/// The `awsvpc`, Fargate-capable family every service below runs, the one container it
/// declares and the port that container publishes.
const FAMILY: &str = "srvportsourcefamily";
const CONTAINER: &str = "web";
const CONTAINER_PORT: i64 = 8080;

/// The `port` an entry publishes when it names one directly instead of a container pair.
const REGISTRY_PORT: i64 = 9000;

/// The private DNS namespace every registry below lives in.
const DNS_NAMESPACE: &str = "srvportsource.example.com";

/// The error code every refusal of this rule carries.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// How long the namespace operation's poll may take before the suite gives up — generous,
/// because the loop waits for the operation's own `SUCCESS` rather than for a span.
const POLL_DEADLINE: Duration = Duration::from_secs(30);

/// How long the poll waits between looks.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One emulator carrying Amazon EC2, Amazon ECS and Cloud Map over ONE shared engine, as the
/// production router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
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

/// One answer: its HTTP status and its body as JSON (`Value::Null` when it is not JSON).
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    /// The bare shape name of the awsJson error code, or `""` on success.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The error envelope's message, or `""` when there is none.
    fn message(&self) -> &str {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

/// One `awsJson1_1` call, routed by the signing name its credential scope names.
async fn json_call(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    operation: &str,
    body: Value,
) -> Reply {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(
            serde_json::to_vec(&body).expect("serialize the request body"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    Reply { status, body }
}

/// One Amazon ECS call over its `awsJson1_1` wire.
async fn ecs(router: &MultiServiceRouter, operation: &str, body: Value) -> Reply {
    json_call(router, "ecs", ECS_TARGET_PREFIX, operation, body).await
}

/// One Amazon ECS call that must be served, answered with its body.
async fn ecs_served(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    let reply = ecs(router, operation, body).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected ECS {operation} to answer 200, got {} with {}",
        reply.status, reply.body
    );
    reply.body
}

/// One Cloud Map call that must be served, answered with its body.
async fn cloud_map(
    router: &MultiServiceRouter,
    operation: &str,
    body: Value,
    case: &str,
) -> Value {
    let reply = json_call(
        router,
        "servicediscovery",
        CLOUD_MAP_TARGET_PREFIX,
        operation,
        body,
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected Cloud Map {operation} to answer 200, got {} with {}",
        reply.status, reply.body
    );
    reply.body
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

/// The refusal an `SRV` registry that names its port zero times, half a time or twice earns.
fn srv_port_source_message(registry_arn: &str) -> String {
    format!(
        "When specifying a value for serviceRegistries that is configured to use a type \
         'SRV' DNS record, you must also enter a value for either 'port' or the \
         'containerName' and 'containerPort' combination, but not both. Registry: \
         {registry_arn}"
    )
}

/// The `Operation` Cloud Map holds under `operation_id`, polled until it reaches a TERMINAL
/// status — the loop looks again for the CONDITION rather than waiting a span, the way a
/// client that created a namespace does.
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
        // `OperationStatus` is the model's enum: SUBMITTED and PENDING are the statuses an
        // operation is still running in, SUCCESS and FAIL the terminal ones.
        let status = operation["Status"].as_str().unwrap_or_default().to_string();
        if status == "SUCCESS" || status == "FAIL" {
            return operation;
        }
        assert!(
            started.elapsed() < POLL_DEADLINE,
            "case {case:?}: expected the namespace operation to settle, last status \
             {status:?} with {operation}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create the private DNS namespace and return its id, as its own operation reports it.
async fn private_dns_namespace(router: &MultiServiceRouter, vpc: &str, case: &str) -> String {
    let created = cloud_map(
        router,
        "CreatePrivateDnsNamespace",
        json!({ "Name": DNS_NAMESPACE, "Vpc": vpc }),
        case,
    )
    .await;
    let operation_id = created["OperationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an OperationId, got {created}"))
        .to_string();
    let settled = settled_operation(router, &operation_id, case).await;
    assert_eq!(
        settled["Status"],
        json!("SUCCESS"),
        "case {case:?}: expected the namespace create to succeed, got {settled}"
    );
    settled["Targets"]["NAMESPACE"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a NAMESPACE target, got {settled}"))
        .to_string()
}

/// Create a Cloud Map service in `namespace` publishing `record_type` and return its ARN —
/// the `registryArn` an ECS service registry names.
async fn registry(
    router: &MultiServiceRouter,
    namespace: &str,
    name: &str,
    record_type: &str,
    case: &str,
) -> String {
    let created = cloud_map(
        router,
        "CreateService",
        json!({
            "Name": name,
            "NamespaceId": namespace,
            // `DnsRecord$Type` is the model's `RecordType` enum (A, AAAA, CNAME, SRV).
            "DnsConfig": { "DnsRecords": [{ "Type": record_type, "TTL": 60 }] },
        }),
        case,
    )
    .await;
    created["Service"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service's Arn, got {created}"))
        .to_string()
}

/// The emulator, the subnet an `awsvpc` placement names, and the two registries the rows
/// below attach: one publishing an `SRV` record and one publishing an `A` record.
struct Fixture {
    router: MultiServiceRouter,
    subnet: String,
    srv: String,
    address_only: String,
}

impl Fixture {
    async fn build() -> Self {
        let case = "fixture";
        let router = emulator();
        let vpc = element(
            &ec2(&router, "CreateVpc", &[("CidrBlock", "10.70.0.0/16")]).await,
            "vpcId",
        );
        let subnet = element(
            &ec2(
                &router,
                "CreateSubnet",
                &[
                    ("VpcId", vpc.as_str()),
                    ("CidrBlock", "10.70.1.0/24"),
                    ("AvailabilityZone", &format!("{REGION}a")),
                ],
            )
            .await,
            "subnetId",
        );
        ecs_served(&router, "CreateCluster", json!({ "clusterName": CLUSTER }), case).await;
        ecs_served(
            &router,
            "RegisterTaskDefinition",
            json!({
                "family": FAMILY,
                "networkMode": "awsvpc",
                // The smallest documented task size pair
                // (`RegisterTaskDefinition$cpu`: "256 (.25 vCPU) - Available memory values:
                // 512 (0.5 GB), 1024 (1 GB), 2048 (2 GB)").
                "cpu": "256",
                "memory": "512",
                "requiresCompatibilities": ["FARGATE"],
                "containerDefinitions": [{
                    "name": CONTAINER,
                    "image": "public.ecr.aws/nginx/nginx:latest",
                    "memory": 128,
                    "portMappings": [{
                        "containerPort": CONTAINER_PORT,
                        "protocol": "tcp",
                    }],
                }],
            }),
            case,
        )
        .await;
        let namespace = private_dns_namespace(&router, &vpc, case).await;
        let srv = registry(&router, &namespace, "srvreg", "SRV", case).await;
        let address_only = registry(&router, &namespace, "areg", "A", case).await;
        Self {
            router,
            subnet,
            srv,
            address_only,
        }
    }

    /// A `CreateService` body naming `registry` in the cluster this fixture holds.
    fn create_request(&self, name: &str, registry: &Value) -> Value {
        json!({
            "cluster": CLUSTER,
            "serviceName": name,
            "taskDefinition": FAMILY,
            "desiredCount": 0,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": { "subnets": [self.subnet.clone()] },
            },
            "serviceRegistries": [registry.clone()],
        })
    }
}

/// The `serviceRegistries` the stored service reports, or `None` when the cluster holds no
/// service under `name`.
async fn read_back(router: &MultiServiceRouter, name: &str, case: &str) -> Option<Value> {
    let described = ecs_served(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
        case,
    )
    .await;
    let service = described["services"].as_array()?.first()?.clone();
    Some(service["serviceRegistries"].clone())
}

/// One row: the registry entry a create names and the sentence it earns — `None` when the
/// create must be ANSWERED.
struct Row {
    case: &'static str,
    registry: Value,
    refused_with: Option<String>,
}

#[tokio::test]
async fn an_srv_registration_names_its_port_source_exactly_once_and_is_answered_at_once() {
    let fixture = Fixture::build().await;
    let router = &fixture.router;
    let (srv, address_only) = (fixture.srv.as_str(), fixture.address_only.as_str());

    let rows = [
        // No port source at all: the record publishes a port nothing names.
        Row {
            case: "an SRV registry naming neither a port nor a container pair",
            registry: json!({ "registryArn": srv }),
            refused_with: Some(srv_port_source_message(srv)),
        },
        // Half a pair is no source either, whichever half it is.
        Row {
            case: "an SRV registry naming a containerName with no containerPort",
            registry: json!({ "registryArn": srv, "containerName": CONTAINER }),
            refused_with: Some(srv_port_source_message(srv)),
        },
        Row {
            case: "an SRV registry naming a containerPort with no containerName",
            registry: json!({ "registryArn": srv, "containerPort": CONTAINER_PORT }),
            refused_with: Some(srv_port_source_message(srv)),
        },
        // Two sources name one port twice.
        Row {
            case: "an SRV registry naming both a port and a container pair",
            registry: json!({
                "registryArn": srv,
                "containerName": CONTAINER,
                "containerPort": CONTAINER_PORT,
                "port": REGISTRY_PORT,
            }),
            refused_with: Some(srv_port_source_message(srv)),
        },
        // Exactly one source, in either of its two forms.
        Row {
            case: "an SRV registry naming a port",
            registry: json!({ "registryArn": srv, "port": REGISTRY_PORT }),
            refused_with: None,
        },
        Row {
            case: "an SRV registry naming a complete container pair",
            registry: json!({
                "registryArn": srv,
                "containerName": CONTAINER,
                "containerPort": CONTAINER_PORT,
            }),
            refused_with: None,
        },
        // An address-only record carries no port of its own, so an awsvpc task — which owns
        // the address of its own interface — needs to name no source at all.
        Row {
            case: "an A registry naming neither a port nor a container pair",
            registry: json!({ "registryArn": address_only }),
            refused_with: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let name = format!("srvportsvc{index}");
        let case = row.case;
        let request = fixture.create_request(&name, &row.registry);
        let reply = ecs(router, "CreateService", request).await;
        let Some(expected) = row.refused_with.as_deref() else {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: expected the service to be created, got {} with {}",
                reply.status, reply.body
            );
            // The accepted entry reads back through the service's own describe, so what the
            // create stored is the triplet the request named.
            let stored = read_back(router, &name, case)
                .await
                .unwrap_or_else(|| panic!("case {case:?}: expected {name} to be stored"));
            assert_eq!(
                stored,
                json!([row.registry.clone()]),
                "case {case:?}: expected the registry the request named to read back, got \
                 {stored}"
            );
            continue;
        };
        assert_eq!(
            reply.status, 400,
            "case {case:?}: expected the create to be refused, got {} with {}",
            reply.status, reply.body
        );
        assert_eq!(
            (reply.error_code().as_str(), reply.message()),
            (INVALID_PARAMETER, expected),
            "case {case:?}: expected the SRV port-source refusal, got {}",
            reply.body
        );
        let stored = read_back(router, &name, case).await;
        assert!(
            stored.is_none(),
            "case {case:?}: expected no service stored under {name}, got {stored:?}"
        );
    }
}

#[tokio::test]
async fn an_update_cannot_drop_the_port_source_of_an_srv_registration() {
    // The rule is about the entry and the record type it names, not about which call attaches
    // it: `UpdateService$serviceRegistries` names the same entry and earns the same verdict,
    // and a refused update leaves the registration as it was.
    let fixture = Fixture::build().await;
    let router = &fixture.router;
    let srv = fixture.srv.clone();
    let name = "srvportupdated";
    let accepted = json!({ "registryArn": srv, "port": REGISTRY_PORT });
    let case = "a service created with a port and updated to name none";
    ecs_served(
        router,
        "CreateService",
        fixture.create_request(name, &accepted),
        case,
    )
    .await;
    let reply = ecs(
        router,
        "UpdateService",
        json!({
            "cluster": CLUSTER,
            "service": name,
            "serviceRegistries": [{ "registryArn": srv }],
            "forceNewDeployment": true,
        }),
    )
    .await;
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected the update to be refused, got {} with {}",
        reply.status, reply.body
    );
    assert_eq!(
        (reply.error_code().as_str(), reply.message()),
        (INVALID_PARAMETER, srv_port_source_message(&srv).as_str()),
        "case {case:?}: expected the SRV port-source refusal, got {}",
        reply.body
    );
    let stored = read_back(router, name, case)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected {name} to be stored"));
    assert_eq!(
        stored,
        json!([accepted.clone()]),
        "case {case:?}: expected the refused update to leave the registration as it was, got \
         {stored}"
    );

    // An update that names a source the other way round is accepted, so what the refusal
    // above reports is the missing port rather than an unchangeable member.
    let inside = "an update naming the container pair instead";
    let pair = json!({
        "registryArn": srv,
        "containerName": CONTAINER,
        "containerPort": CONTAINER_PORT,
    });
    ecs_served(
        router,
        "UpdateService",
        json!({
            "cluster": CLUSTER,
            "service": name,
            "serviceRegistries": [pair.clone()],
            "forceNewDeployment": true,
        }),
        inside,
    )
    .await;
    let moved = read_back(router, name, inside)
        .await
        .unwrap_or_else(|| panic!("case {inside:?}: expected {name} to be stored"));
    assert_eq!(
        moved,
        json!([pair]),
        "case {inside:?}: expected the accepted update to store the pair it named, got {moved}"
    );
}
