// SPDX-License-Identifier: CC0-1.0

//! An `SRV` Cloud Map registry attached to a service on capacity AWS owns, end to end: what
//! the create is refused for, that a refused create leaves nothing behind, and what a client
//! discovers once the service's task is running.
//!
//! The rule under test, over a table that spans the class rather than one request: an `SRV`
//! record publishes exactly ONE port, so a `serviceRegistries` entry against such a registry
//! names its port exactly once — `ServiceRegistry$containerName`/`$containerPort`: "If the
//! task definition that your service task specifies uses the `awsvpc` network mode and a
//! type SRV DNS record is used, you must specify either a `containerName` and
//! `containerPort` combination or a `port` value. However, you can't specify both" — and an
//! entry that names it zero times (nothing at all, or a half pair) or twice is refused 400
//! `InvalidParameterException`, creating no service and registering nothing; an entry that
//! names it once is accepted, and each `RUNNING` task of the service becomes one instance of
//! that Cloud Map service at the address of the interface the task was allocated
//! (`AWS_INSTANCE_IPV4`) and the port the entry named (`AWS_INSTANCE_PORT`).
//!
//! The rows differ in how the entry names its port (not at all, `port` alone, the complete
//! pair, a half pair of either half, both sources at once), in the port VALUE the accepted
//! forms name, and so in whether the create is refused or answered — and every row runs on
//! the `FARGATE` launch type, whose capacity the account registers nothing for, with the
//! registry created through CLOUD MAP's own API and the instances read back through CLOUD
//! MAP's own `DiscoverInstances` and `GetService`, so an instance that is not in Cloud Map's
//! own store cannot pass.
//!
//! Every wait here is a look-again on the CONDITION the step owes
//! ([`crate::ecs_wire::poll_until`]): the private DNS namespace's create operation settling,
//! and the service's task reaching `RUNNING` with the address of its own interface.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, cloud_map, cloud_map_discovered, cloud_map_instance_count,
    create_cluster, emulator_with_cloud_map, list, ok, poll_until, refusal, string,
};

/// The cluster every row's service runs in. No capacity is registered to it: a task on the
/// `FARGATE` launch type runs on capacity AWS owns.
const CLUSTER: &str = "srvfargate";

/// The `awsvpc`, Fargate-compatible family every row's service runs, its one container and
/// the two ports that container publishes — two, so an accepted row can name either.
const FAMILY: &str = "srvfargatefamily";
const CONTAINER: &str = "app";
const CONTAINER_PORT: i64 = 80;
const SECOND_CONTAINER_PORT: i64 = 8081;

/// The `port` an entry names when it names one directly instead of a container pair.
const REGISTRY_PORT: i64 = 8080;

/// The private DNS namespace the registry lives in, and a VPC id of the shape
/// `CreatePrivateDnsNamespace$Vpc` takes.
const NAMESPACE: &str = "srvfargate.example.com";
const VPC: &str = "vpc-0123456789abcdef0";

/// The modelled error a refused entry carries, with HTTP 400.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// `Operation$Status` once a Cloud Map namespace create has settled
/// (`smithy_query(query="shape", shape="OperationStatus")` -> SUBMITTED, PENDING, SUCCESS,
/// FAIL).
const OPERATION_SUCCESS: &str = "SUCCESS";

/// The refusal an `SRV` registry that names its port zero times or twice earns. Only the
/// registry's ARN varies; the sentence is fixed.
fn srv_port_source_message(registry_arn: &str) -> String {
    format!(
        "When specifying a value for serviceRegistries that is configured to use a type \
         'SRV' DNS record, you must also enter a value for either 'port' or the \
         'containerName' and 'containerPort' combination, but not both. Registry: \
         {registry_arn}"
    )
}

/// The namespace id the private-DNS-namespace create settles on: the create answers with an
/// operation, so this looks again at that operation until it reports [`OPERATION_SUCCESS`]
/// and then reads the namespace off its targets.
async fn private_dns_namespace(router: &MultiServiceRouter, case: &str) -> String {
    let created = cloud_map(
        router,
        "CreatePrivateDnsNamespace",
        json!({ "Name": NAMESPACE, "Vpc": VPC }),
        case,
    )
    .await;
    let operation_id = string(&created, "OperationId", case);
    let settled = poll_until(
        case,
        "the private DNS namespace create to settle",
        || {
            cloud_map(
                router,
                "GetOperation",
                json!({ "OperationId": operation_id }),
                case,
            )
        },
        |read| read["Operation"]["Status"] == json!(OPERATION_SUCCESS),
    )
    .await;
    string(&settled["Operation"]["Targets"], "NAMESPACE", case)
}

/// A router with Cloud Map beside this service, an empty cluster, one Fargate-compatible
/// `awsvpc` revision and one Cloud Map service publishing an `SRV` record — answering that
/// registry's `(Id, Arn)`.
async fn fixture(registry_name: &str) -> (MultiServiceRouter, String, String) {
    let case = "fixture";
    let router = emulator_with_cloud_map();
    create_cluster(&router, CLUSTER, case).await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": "public.ecr.aws/nginx/nginx:latest",
                "essential": true,
                "portMappings": [
                    { "containerPort": CONTAINER_PORT, "protocol": "tcp" },
                    { "containerPort": SECOND_CONTAINER_PORT, "protocol": "tcp" },
                ],
            }],
        }),
        case,
    )
    .await;
    let namespace_id = private_dns_namespace(&router, case).await;
    let created = cloud_map(
        &router,
        "CreateService",
        json!({
            "Name": registry_name,
            "NamespaceId": namespace_id,
            // `DnsRecord$Type` is the model's `RecordType` enum; `SRV` is the one that
            // publishes a port beside the address.
            "DnsConfig": { "DnsRecords": [{ "Type": "SRV", "TTL": 60 }] },
        }),
        case,
    )
    .await;
    let registry = &created["Service"];
    (
        router,
        string(registry, "Id", case),
        string(registry, "Arn", case),
    )
}

/// One `CreateService` naming `registry`, on the `FARGATE` launch type.
fn create_request(service_name: &str, registry: Value) -> Value {
    json!({
        "cluster": CLUSTER,
        "serviceName": service_name,
        "taskDefinition": FAMILY,
        "desiredCount": 1,
        "launchType": "FARGATE",
        "networkConfiguration": awsvpc_network_configuration(),
        "serviceRegistries": [registry],
    })
}

/// The service names the cluster holds, as `ListServices` reports them.
async fn listed_services(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let listed = ok(router, "ListServices", json!({ "cluster": CLUSTER }), case).await;
    let mut names: Vec<String> = list(&listed, "serviceArns", case)
        .into_iter()
        .map(|arn| {
            arn.as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a service ARN, got {arn}"))
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    names.sort();
    names
}

/// The `privateIPv4Address` the elastic network interface attachment of `task` reports —
/// `Attachment$details` "for elastic network interfaces ... includes the network interface
/// ID, the MAC address, the subnet ID, and the private IPv4 address".
fn private_address(task: &Value) -> Option<String> {
    task["attachments"]
        .as_array()?
        .iter()
        .flat_map(|attachment| attachment["details"].as_array().into_iter().flatten())
        .find(|detail| detail["name"] == json!("privateIPv4Address"))
        .and_then(|detail| detail["value"].as_str().map(str::to_string))
}

/// The address the one task of `service_name` is reached at, looked for until the task is
/// `RUNNING` and reports the interface it was allocated. The `DescribeTasks` read is also
/// what materialises the registrations the clock has made due.
async fn running_task_address(
    router: &MultiServiceRouter,
    service_name: &str,
    case: &str,
) -> String {
    let settled = poll_until(
        case,
        "the service's task to reach RUNNING with the address of its own interface",
        || async {
            let listed = ok(
                router,
                "ListTasks",
                json!({ "cluster": CLUSTER, "serviceName": service_name }),
                case,
            )
            .await;
            let arns: Vec<Value> = list(&listed, "taskArns", case);
            if arns.is_empty() {
                return json!({ "tasks": [] });
            }
            ok(
                router,
                "DescribeTasks",
                json!({ "cluster": CLUSTER, "tasks": arns }),
                case,
            )
            .await
        },
        |body| {
            body["tasks"][0]["lastStatus"] == json!("RUNNING")
                && private_address(&body["tasks"][0]).is_some()
        },
    )
    .await;
    private_address(&settled["tasks"][0])
        .unwrap_or_else(|| panic!("case {case:?}: no interface address in {settled}"))
}

/// The attributes of the one instance Cloud Map answers a discovery of `registry_name` with,
/// looked for until exactly one is there.
async fn discovered_instance(
    router: &MultiServiceRouter,
    registry_name: &str,
    case: &str,
) -> Value {
    let settled = poll_until(
        case,
        "Cloud Map to answer the discovery with the service's one task",
        || async {
            json!({
                "Instances": cloud_map_discovered(router, NAMESPACE, registry_name, case).await,
            })
        },
        |read| read["Instances"].as_array().is_some_and(|held| held.len() == 1),
    )
    .await;
    settled["Instances"][0].clone()
}

/// What a row expects of its create.
enum Outcome {
    /// Refused with the `SRV` port-source sentence, leaving no service and no instance.
    Refused,
    /// Answered, and the task's instance registered with this `AWS_INSTANCE_PORT`.
    Registered(i64),
}

/// One row: how the entry names its port, and what that earns.
struct Row {
    case: &'static str,
    /// The entry's members beside `registryArn`.
    entry: Value,
    outcome: Outcome,
}

#[tokio::test]
async fn an_srv_registry_names_its_port_once_and_its_running_tasks_are_discoverable() {
    let rows = [
        // Named zero times: nothing at all, or either half of the pair on its own.
        Row {
            case: "an SRV registry naming neither a port nor a container pair",
            entry: json!({}),
            outcome: Outcome::Refused,
        },
        Row {
            case: "an SRV registry naming a containerName with no containerPort",
            entry: json!({ "containerName": CONTAINER }),
            outcome: Outcome::Refused,
        },
        Row {
            case: "an SRV registry naming a containerPort with no containerName",
            entry: json!({ "containerPort": CONTAINER_PORT }),
            outcome: Outcome::Refused,
        },
        // Named twice: both sources at once.
        Row {
            case: "an SRV registry naming a port beside a complete container pair",
            entry: json!({
                "port": REGISTRY_PORT,
                "containerName": CONTAINER,
                "containerPort": CONTAINER_PORT,
            }),
            outcome: Outcome::Refused,
        },
        // Named once: the pair, either published port of it, or `port` on its own.
        Row {
            case: "an SRV registry naming the pair on the first published port",
            entry: json!({ "containerName": CONTAINER, "containerPort": CONTAINER_PORT }),
            outcome: Outcome::Registered(CONTAINER_PORT),
        },
        Row {
            case: "an SRV registry naming the pair on the second published port",
            entry: json!({
                "containerName": CONTAINER,
                "containerPort": SECOND_CONTAINER_PORT,
            }),
            outcome: Outcome::Registered(SECOND_CONTAINER_PORT),
        },
        Row {
            case: "an SRV registry naming a port of its own",
            entry: json!({ "port": REGISTRY_PORT }),
            outcome: Outcome::Registered(REGISTRY_PORT),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let registry_name = format!("srvreg{index}");
        let (router, registry_id, registry_arn) = fixture(&registry_name).await;
        let service_name = format!("srvsvc{index}");
        let mut registry = row.entry.clone();
        registry["registryArn"] = json!(registry_arn);
        let request = create_request(&service_name, registry.clone());

        match row.outcome {
            Outcome::Refused => {
                let expected = srv_port_source_message(&registry_arn);
                let (code, message) = refusal(&router, "CreateService", request, case).await;
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    (INVALID_PARAMETER, expected.as_str()),
                    "case {case:?}: expected the create to be refused with \
                     {INVALID_PARAMETER} {expected:?}, got ({code:?}, {message:?})"
                );
                // The refused call left nothing behind: no service in the cluster, and
                // nothing for a client to discover in the registry it named.
                let listed = listed_services(&router, case).await;
                assert!(
                    listed.is_empty(),
                    "case {case:?}: a refused create leaves no service behind, got {listed:?}"
                );
                let instances = cloud_map_discovered(&router, NAMESPACE, &registry_name, case)
                    .await;
                assert!(
                    instances.is_empty(),
                    "case {case:?}: a refused create registers nothing in Cloud Map, got \
                     {instances:?}"
                );
                assert_eq!(
                    cloud_map_instance_count(&router, &registry_id, case).await,
                    0,
                    "case {case:?}: Cloud Map counts no instance for a refused create"
                );
            }
            Outcome::Registered(expected_port) => {
                let body = ok(&router, "CreateService", request, case).await;
                let stored = &body["service"]["serviceRegistries"];
                assert_eq!(
                    stored,
                    &json!([registry.clone()]),
                    "case {case:?}: expected the create to store the registry it was given, \
                     got {stored}"
                );
                let listed = listed_services(&router, case).await;
                assert_eq!(
                    listed,
                    vec![service_name.clone()],
                    "case {case:?}: expected the cluster to hold the created service, got \
                     {listed:?}"
                );

                // The service converges to one RUNNING task holding an interface of its
                // own, and that task is the instance a client discovers.
                let address = running_task_address(&router, &service_name, case).await;
                let instance = discovered_instance(&router, &registry_name, case).await;
                assert_eq!(
                    instance["Attributes"]["AWS_INSTANCE_IPV4"],
                    json!(address),
                    "case {case:?}: expected the instance at the task's own interface \
                     address {address:?}, got {instance}"
                );
                assert_eq!(
                    instance["Attributes"]["AWS_INSTANCE_PORT"],
                    json!(expected_port.to_string()),
                    "case {case:?}: expected the port the entry named ({expected_port}), got \
                     {instance}"
                );
                assert_eq!(
                    instance["Attributes"]["ECS_SERVICE_NAME"],
                    json!(service_name),
                    "case {case:?}: expected the instance to name the ECS service it was \
                     registered for, got {instance}"
                );
                assert_eq!(
                    cloud_map_instance_count(&router, &registry_id, case).await,
                    1,
                    "case {case:?}: Cloud Map counts the one instance it holds"
                );
            }
        }
    }
}
