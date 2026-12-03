// SPDX-License-Identifier: CC0-1.0

//! WHICH resource a cross-network `awsvpcConfiguration` is refused for, driven end to end
//! over the shared wire harness in [`crate::ecs_wire`].
//!
//! The rule under test: an `awsvpc` placement configures ONE elastic network interface,
//! created in the subnets the request names and governed by the security groups it names, so
//! a group outside the VPC those subnets settled could never be applied to that interface —
//! the placement is refused `InvalidParameterException` (HTTP 400) with the sentence that
//! NAMES the offending group (`Security group <id> does not appear to belong to the same VPC
//! as the input subnets.`), the first such group in the order the request named them, and
//! nothing of the placement is stored. The `subnets` list spanning two VPCs is the OTHER
//! fault and keeps its own sentence, so a client can tell which of the two lists to correct.
//!
//! Rule source: `smithy_query(query="doc", shape="AwsVpcConfiguration",
//! member="securityGroups")` — "All specified security groups must be from the same VPC" —
//! read beside `member="subnets"` ("All specified subnets must be from the same VPC"), which
//! is the fault with the other sentence.
//!
//! The rule belongs to the CONFIGURATION rather than to one operation, so it is asserted on a
//! table spanning what it generalises over — how many groups the list names, WHICH of them is
//! of another network, the position of that group, how many foreign networks are named at
//! once, how many subnets the placement names — and then on every operation that accepts such
//! a configuration: `RunTask`, `StartTask`, `CreateService`, `UpdateService` and
//! `CreateTaskSet`.
//!
//! Every VPC, subnet and security group below is minted by AMAZON EC2's own API over the
//! shared engine, because which VPC a subnet or a group belongs to is that service's record.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    answered, create_cluster, ec2_element, ec2_form, emulator_with_ec2, list, ok, refusal,
    register_instance, ACCOUNT, SIGNED_REGION,
};
use crate::task_lifecycle::container;
use crate::task_sets::{create_external_service, describe_task_sets};

/// The cluster every placement below is made in.
const CLUSTER: &str = "sgnetworkscope";

/// The `awsvpc` family every placement below runs, registered for both launch types so one
/// revision serves the Fargate placements and the one directed at a container instance.
const FAMILY: &str = "sgnetworkfamily";

/// The one error code every refusal below carries.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The image the revision's container starts from; irrelevant to the rule, so one value.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The sentence a placement whose `subnets` span two VPCs earns: that fault is about the LIST,
/// so it states the rule the member carries rather than naming one entry.
pub(crate) const SUBNETS_OF_ONE_VPC: &str = "All input subnets must be from the same VPC.";

/// The sentence a placement that names `group` beside subnets of another VPC earns: the fixed
/// text with the offending group id in it, which is the only variable part.
pub(crate) fn foreign_group_sentence(group: &str) -> String {
    format!("Security group {group} does not appear to belong to the same VPC as the input subnets.")
}

/// One network of the account as Amazon EC2 holds it.
struct Network {
    /// The subnets created inside it, in the order they were created.
    subnets: Vec<String>,
    /// The security groups created inside it, in the order they were created.
    groups: Vec<String>,
}

/// A VPC with `subnets` subnets and `groups` security groups inside it. `block` is the second
/// octet of the `/16`, so two calls of this build two networks that share no address.
async fn network(
    router: &MultiServiceRouter,
    label: &str,
    block: u8,
    subnets: usize,
    groups: usize,
    case: &str,
) -> Network {
    let vpc = ec2_element(
        &ec2_form(
            router,
            "CreateVpc",
            &[("CidrBlock", &format!("10.{block}.0.0/16"))],
            case,
        )
        .await,
        "vpcId",
        case,
    );
    let mut held = Network {
        subnets: Vec::new(),
        groups: Vec::new(),
    };
    for index in 0..subnets {
        held.subnets.push(ec2_element(
            &ec2_form(
                router,
                "CreateSubnet",
                &[
                    ("VpcId", &vpc),
                    ("CidrBlock", &format!("10.{block}.{index}.0/24")),
                    ("AvailabilityZone", &format!("{SIGNED_REGION}a")),
                ],
                case,
            )
            .await,
            "subnetId",
            case,
        ));
    }
    for index in 0..groups {
        held.groups.push(ec2_element(
            &ec2_form(
                router,
                "CreateSecurityGroup",
                &[
                    ("GroupName", &format!("{label}-group-{index}")),
                    ("GroupDescription", "a group of this network"),
                    ("VpcId", &vpc),
                ],
                case,
            )
            .await,
            "groupId",
            case,
        ));
    }
    held
}

/// The three networks every case below names resources out of.
struct Networks {
    /// The network the placements put their interface in: two subnets and four groups, so a
    /// row can fill the `securityGroups` list up to the bound the member states and still be
    /// refused for the ONE group of another network in it.
    here: Network,
    /// A second network: one subnet and one group.
    there: Network,
    /// A third network, so a row can name foreign groups of two networks at once.
    elsewhere: Network,
}

/// A router carrying Amazon ECS beside Amazon EC2 on one engine, a cluster with one
/// registered container instance, an `awsvpc` revision to place, and three networks.
async fn fixture() -> (MultiServiceRouter, Networks, String) {
    let case = "fixture";
    let router = emulator_with_ec2();
    create_cluster(&router, CLUSTER, case).await;
    let host = register_instance(&router, CLUSTER, "i-0b0b0b0b0b0b0b0b0", case).await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["EC2", "FARGATE"],
            "containerDefinitions": [container("web", IMAGE)],
        }),
        case,
    )
    .await;
    let networks = Networks {
        here: network(&router, "here", 90, 2, 4, case).await,
        there: network(&router, "there", 91, 1, 1, case).await,
        elsewhere: network(&router, "elsewhere", 92, 0, 1, case).await,
    };
    (router, networks, host)
}

/// One row: the subnets and groups a placement names, and the sentence it earns — `None` when
/// the groups are all of the subnets' own network, so the placement is made.
struct Row {
    case: &'static str,
    subnets: Vec<String>,
    groups: Vec<String>,
    refusal: Option<String>,
}

/// The rows differ along how many groups are named, which of them is of another network, the
/// POSITION of that group, how many foreign networks are named at once, and how many subnets
/// the placement names — with the one-network rows as the controls that show the refusal is
/// the second network rather than the shape of the request.
fn rows(networks: &Networks) -> Vec<Row> {
    let here = networks.here.subnets[0].clone();
    let sibling = networks.here.subnets[1].clone();
    let own = networks.here.groups.clone();
    let there_group = networks.there.groups[0].clone();
    let elsewhere_group = networks.elsewhere.groups[0].clone();
    vec![
        Row {
            case: "one group of the subnets' own VPC",
            subnets: vec![here.clone()],
            groups: vec![own[0].clone()],
            refusal: None,
        },
        Row {
            case: "two groups of the subnets' own VPC",
            subnets: vec![here.clone()],
            groups: vec![own[0].clone(), own[1].clone()],
            refusal: None,
        },
        Row {
            case: "no group at all",
            subnets: vec![here.clone()],
            groups: Vec::new(),
            refusal: None,
        },
        Row {
            case: "the one group named is of another VPC",
            subnets: vec![here.clone()],
            groups: vec![there_group.clone()],
            refusal: Some(foreign_group_sentence(&there_group)),
        },
        Row {
            case: "a group of another VPC after one of the subnets' own",
            subnets: vec![here.clone()],
            groups: vec![own[0].clone(), there_group.clone()],
            refusal: Some(foreign_group_sentence(&there_group)),
        },
        Row {
            case: "a group of another VPC before one of the subnets' own",
            subnets: vec![here.clone()],
            groups: vec![there_group.clone(), own[0].clone()],
            refusal: Some(foreign_group_sentence(&there_group)),
        },
        Row {
            case: "groups of two other VPCs, that one first",
            subnets: vec![here.clone()],
            groups: vec![there_group.clone(), elsewhere_group.clone()],
            refusal: Some(foreign_group_sentence(&there_group)),
        },
        Row {
            case: "groups of two other VPCs, the other one first",
            subnets: vec![here.clone()],
            groups: vec![elsewhere_group.clone(), there_group.clone()],
            refusal: Some(foreign_group_sentence(&elsewhere_group)),
        },
        Row {
            case: "a full list of groups whose last is of another VPC",
            subnets: vec![here.clone()],
            groups: vec![
                own[0].clone(),
                own[1].clone(),
                own[2].clone(),
                own[3].clone(),
                there_group.clone(),
            ],
            refusal: Some(foreign_group_sentence(&there_group)),
        },
        Row {
            case: "a group of another VPC beside two subnets of one VPC",
            subnets: vec![here.clone(), sibling],
            groups: vec![there_group.clone()],
            refusal: Some(foreign_group_sentence(&there_group)),
        },
        Row {
            // The OTHER fault keeps its own sentence: no single subnet is the offending one,
            // so the list itself is what the refusal reports, and it is reported first.
            case: "subnets of two VPCs beside a group of a third",
            subnets: vec![here, networks.there.subnets[0].clone()],
            groups: vec![elsewhere_group],
            refusal: Some(SUBNETS_OF_ONE_VPC.to_string()),
        },
    ]
}

/// The `networkConfiguration` a row sends.
fn configuration(subnets: &[String], groups: &[String]) -> Value {
    json!({
        "awsvpcConfiguration": { "subnets": subnets, "securityGroups": groups },
    })
}

/// The `awsvpcConfiguration` one service reports, read back through `DescribeServices`, and
/// `None` for a name the cluster holds no service under — which the same call reports as a
/// failure with the reason it carries for a described resource it could not find.
async fn stored_configuration(
    router: &MultiServiceRouter,
    name: &str,
    case: &str,
) -> Option<Value> {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
        case,
    )
    .await;
    match list(&body, "services", case).first().cloned() {
        Some(stored) => Some(stored["networkConfiguration"]["awsvpcConfiguration"].clone()),
        None => {
            assert_eq!(
                list(&body, "failures", case),
                vec![json!({
                    "arn": format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:service/{CLUSTER}/{name}"),
                    "reason": "MISSING",
                })],
                "case {case:?}: expected the unheld name to be reported MISSING, got {body}"
            );
            None
        }
    }
}

/// Assert that a response is the refusal `expected` under the one error code these refusals
/// carry.
fn assert_refused(operation: &str, case: &str, status: u16, body: &Value, expected: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected {operation} to be refused, got {status} with {body}"
    );
    let code = body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default();
    let message = body["message"].as_str().unwrap_or_default();
    assert_eq!(
        (code, message),
        (INVALID_PARAMETER, expected),
        "case {case:?}: expected {operation} to answer {expected:?}, got {code:?} with \
         {message:?}"
    );
}

#[tokio::test]
async fn a_cross_network_placement_is_refused_naming_the_security_group_of_another_vpc() {
    let (router, networks, _host) = fixture().await;

    for (index, row) in rows(&networks).iter().enumerate() {
        let case = row.case;
        let name = format!("sgnetworksvc{index}");
        let network_configuration = configuration(&row.subnets, &row.groups);

        // The same configuration goes to a RUN and to a CREATE: both place a task of the
        // revision, so both resolve the networks the configuration names.
        let (run_status, run_body) = answered(
            &router,
            "RunTask",
            json!({
                "cluster": CLUSTER,
                "taskDefinition": FAMILY,
                "launchType": "FARGATE",
                "networkConfiguration": network_configuration.clone(),
            }),
        )
        .await;
        let (create_status, create_body) = answered(
            &router,
            "CreateService",
            json!({
                "cluster": CLUSTER,
                "serviceName": name.clone(),
                "taskDefinition": FAMILY,
                "desiredCount": 0,
                "launchType": "FARGATE",
                "networkConfiguration": network_configuration.clone(),
            }),
        )
        .await;

        match row.refusal.as_deref() {
            Some(expected) => {
                assert_refused("RunTask", case, run_status, &run_body, expected);
                assert_refused("CreateService", case, create_status, &create_body, expected);
                // Nothing of a refused placement is stored: no task was placed, and the name
                // the create asked for holds no service.
                assert!(
                    list(&run_body, "tasks", case).is_empty(),
                    "case {case:?}: a refused run places no task, got {run_body}"
                );
                assert!(
                    stored_configuration(&router, &name, case).await.is_none(),
                    "case {case:?}: a refused create stores no service"
                );
            }
            None => {
                assert_eq!(
                    run_status, 200,
                    "case {case:?}: expected the run to be answered, got {run_status} with \
                     {run_body}"
                );
                assert_eq!(
                    create_status, 200,
                    "case {case:?}: expected the create to be answered, got {create_status} \
                     with {create_body}"
                );
                // A configuration of ONE network is stored, so the create reads back through
                // `DescribeServices` carrying the lists it was given.
                let read = stored_configuration(&router, &name, case)
                    .await
                    .unwrap_or_else(|| panic!("case {case:?}: expected the service stored"));
                assert_eq!(
                    (&read["subnets"], &read["securityGroups"]),
                    (&json!(row.subnets), &json!(row.groups)),
                    "case {case:?}: expected the configuration to round-trip, got {read}"
                );
            }
        }
    }
}

#[tokio::test]
async fn every_operation_that_takes_a_network_configuration_names_the_foreign_group() {
    let (router, networks, host) = fixture().await;
    let foreign_group = networks.there.groups[0].clone();
    let expected = foreign_group_sentence(&foreign_group);
    let case = "a security group of another VPC";

    // The configuration every operation below is refused for, and the one-network
    // configuration a stored service already carries, which a refused update may not change.
    let foreign = configuration(
        &networks.here.subnets[..1],
        std::slice::from_ref(&foreign_group),
    );
    let one_network = configuration(
        &networks.here.subnets[..1],
        &networks.here.groups[..1],
    );

    // The service an update is refused on, and the EXTERNAL service a task set is created in
    // ("This is used when a service uses the EXTERNAL deployment controller type").
    ok(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": "sgnetworkupdate",
            "taskDefinition": FAMILY,
            "desiredCount": 0,
            "launchType": "FARGATE",
            "networkConfiguration": one_network.clone(),
        }),
        "fixture",
    )
    .await;
    create_external_service(&router, CLUSTER, "sgnetworkexternal", 0, "fixture").await;

    let requests: [(&str, Value); 5] = [
        (
            "RunTask",
            json!({
                "cluster": CLUSTER,
                "taskDefinition": FAMILY,
                "launchType": "FARGATE",
                "networkConfiguration": foreign.clone(),
            }),
        ),
        (
            "StartTask",
            json!({
                "cluster": CLUSTER,
                "taskDefinition": FAMILY,
                "containerInstances": [host],
                "networkConfiguration": foreign.clone(),
            }),
        ),
        (
            "CreateService",
            json!({
                "cluster": CLUSTER,
                "serviceName": "sgnetworkrefused",
                "taskDefinition": FAMILY,
                "desiredCount": 0,
                "launchType": "FARGATE",
                "networkConfiguration": foreign.clone(),
            }),
        ),
        (
            "UpdateService",
            json!({
                "cluster": CLUSTER,
                "service": "sgnetworkupdate",
                "networkConfiguration": foreign.clone(),
            }),
        ),
        (
            "CreateTaskSet",
            json!({
                "cluster": CLUSTER,
                "service": "sgnetworkexternal",
                "taskDefinition": FAMILY,
                "launchType": "FARGATE",
                "networkConfiguration": foreign.clone(),
            }),
        ),
    ];

    for (operation, request) in requests {
        let (code, message) = refusal(&router, operation, request, case).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, expected.as_str()),
            "case {case:?}: expected {operation} to answer {expected:?}, got {code:?} with \
             {message:?}"
        );
    }

    // Each refusal left the store as it was: no service under the refused name, the updated
    // service still carrying the configuration it was created with, no task set in the
    // EXTERNAL service and no task in the cluster.
    assert!(
        stored_configuration(&router, "sgnetworkrefused", case)
            .await
            .is_none(),
        "case {case:?}: a refused create stores no service"
    );
    let unchanged = stored_configuration(&router, "sgnetworkupdate", case)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected the updated service to be stored"));
    assert_eq!(
        (&unchanged["subnets"], &unchanged["securityGroups"]),
        (
            &one_network["awsvpcConfiguration"]["subnets"],
            &one_network["awsvpcConfiguration"]["securityGroups"],
        ),
        "case {case:?}: a refused update leaves the configuration as it was, got {unchanged}"
    );
    let described = describe_task_sets(
        &router,
        CLUSTER,
        "sgnetworkexternal",
        None,
        false,
        "the task sets the service holds",
    )
    .await;
    assert!(
        list(&described, "taskSets", case).is_empty(),
        "case {case:?}: a refused create stores no task set, got {described}"
    );
    let tasks = ok(&router, "ListTasks", json!({ "cluster": CLUSTER }), case).await;
    assert!(
        list(&tasks, "taskArns", case).is_empty(),
        "case {case:?}: a refused placement runs no task, got {tasks}"
    );
}
