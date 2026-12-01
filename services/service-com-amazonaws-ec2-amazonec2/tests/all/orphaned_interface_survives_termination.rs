// SPDX-License-Identifier: CC0-1.0

//! What a TERMINATION does to a network interface it does not take with it, driven end to end
//! over the wire the service speaks (`ec2Query`: an `application/x-www-form-urlencoded` POST
//! whose body carries `Action=…`, answered with XML — README.md / OPERATIONS.md "Wire
//! protocol").
//!
//! THE RULE: an instance that has reached `terminated` holds no network interface. An
//! interface whose attachment is not marked to go with it — "indicates whether the network
//! interface is deleted when the instance is terminated"
//! (`InstanceNetworkInterfaceAttachment$DeleteOnTermination`) — outlives the instance and is
//! DETACHED from it at the instant the termination completes: it reports no attachment, is
//! `available` again, is no longer among the interfaces its instance reports, and nothing
//! holds it, so `DeleteNetworkInterface` can take it. For as long as it is stored it holds
//! the subnet it was created in, so `DeleteSubnet` is refused `DependencyViolation` until it
//! is deleted, and succeeds once it is.
//!
//! The rows span what that rule generalises over: how the surviving interface came to be
//! attached (`AttachNetworkInterface` on a running instance, a launch that named an interface
//! the account already held as its eth0, or a launch that created its own eth0 and asked to
//! keep it), how many interfaces one instance holds, and which device indexes they sit at.
//! The recorded case — one independently created interface attached to an instance that is
//! then terminated — is one row among them.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    call, described_instance_state, element, elements, envelope_children, error_code,
    error_message, filters, indexed, primary_network_interface,
};
use super::wire::{Param, child, child_text, document, param};

/// The Region every call here is signed for. Nothing under test is a fact of the Region; it
/// only picks which account's network the store holds.
const REGION: &str = "us-east-1";

/// The image every launch names: `RunInstances` only has to accept the id, and which image an
/// instance ran from has no bearing on the interfaces it holds.
const AMI: &str = "ami-0123456789abcdef0";

/// The instance type every launch names. How many interfaces an instance may hold is a fact
/// of its TYPE (`DescribeInstanceTypes`' `NetworkInfo$MaximumNetworkInterfaces`), so the type
/// is named rather than left to the launch default and every device index below stays inside
/// what it admits.
const INSTANCE_TYPE: &str = "m5.4xlarge";

/// The CIDR block of the VPC each row creates, outside the `172.31.0.0/16` a default VPC has,
/// so nothing a row reads can come from the account's default network.
const VPC_CIDR: &str = "10.91.0.0/16";

/// The subnet each row creates its interfaces in.
const SUBNET_CIDR: &str = "10.91.1.0/24";

/// The states an instance passes through that the rows wait for (`InstanceState$Name`).
const RUNNING: &str = "running";
const TERMINATED: &str = "terminated";

/// The status an interface nothing holds reports (`NetworkInterface$Status`).
const AVAILABLE: &str = "available";

/// The error code EC2 answers for a delete something still holds.
const DEPENDENCY_VIOLATION: &str = "DependencyViolation";

/// The code a subnet id the account holds no subnet for is answered with.
const INVALID_SUBNET_ID_NOT_FOUND: &str = "InvalidSubnetID.NotFound";

/// The deadline every poll below gives up at: a large multiple of the service's own
/// transition span, so what is waited on is the CONDITION and never a span of time — all the
/// deadline bounds is a hang.
fn poll_deadline() -> Duration {
    ec2::state::TRANSITION_DELAY * 60
}

/// One look inside that deadline, short enough that the deadline costs many looks rather than
/// one.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One call that must succeed, as its body.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// Assert `action` answered the `requestId` + `return=true` success envelope EC2 serves for a
/// call whose modelled output is `Unit`, which both deletes below are.
fn assert_unit_success(case: &str, action: &str, status: u16, body: &str) {
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must answer HTTP 200, got {status} with body {body}"
    );
    assert_eq!(
        envelope_children(case, body, action, "return"),
        vec!["true".to_string()],
        "case {case:?}: expected {action}Response to carry return=true, got {body}"
    );
}

/// How the surviving interface of a row came to be attached to its instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attached {
    /// `AttachNetworkInterface`, at the device indexes given: an interface the account created
    /// on its own and then gave to a running instance.
    ByAttachCall(&'static [i32]),
    /// A launch whose eth0 entry NAMED an interface the account already held
    /// (`RunInstancesRequest$NetworkInterfaces`' `NetworkInterfaceId`).
    NamedByTheLaunch,
    /// A launch that CREATED its own eth0 and asked for it to be kept: "if set to true, the
    /// interface is deleted when the instance is terminated"
    /// (`InstanceNetworkInterfaceSpecification$DeleteOnTermination`), asked as `false`.
    CreatedByTheLaunchAndKept,
}

/// One row of the table.
struct Row {
    case: &'static str,
    attached: Attached,
}

/// The rows: the recorded shape (one independently created interface on a running instance),
/// two such interfaces at device indexes that are not consecutive, an interface the launch
/// took over as eth0, and an interface the launch created and asked to keep.
const ROWS: &[Row] = &[
    Row {
        case: "one interface attached to a running instance",
        attached: Attached::ByAttachCall(&[1]),
    },
    Row {
        case: "two interfaces attached to a running instance, at indexes 1 and 3",
        attached: Attached::ByAttachCall(&[1, 3]),
    },
    Row {
        case: "an interface the launch named as its eth0",
        attached: Attached::NamedByTheLaunch,
    },
    Row {
        case: "an interface the launch created and asked to keep",
        attached: Attached::CreatedByTheLaunchAndKept,
    },
];

/// One `CreateNetworkInterface` in `subnet_id`, as the interface id it minted.
async fn create_interface(case: &str, router: &MultiServiceRouter, subnet_id: &str) -> String {
    let body = ok(
        case,
        router,
        "CreateNetworkInterface",
        &[param("SubnetId", subnet_id)],
    )
    .await;
    element(&body, "networkInterfaceId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report an interface: {body}"))
}

/// Look again until `instance_id` reports `wanted`, or the deadline passes: what is waited on
/// is the STATE the instance reports, never a span of time.
async fn poll_until_state(case: &str, router: &MultiServiceRouter, instance_id: &str, wanted: &str) {
    let deadline = Instant::now() + poll_deadline();
    loop {
        let reported = described_instance_state(router, REGION, instance_id).await;
        if reported == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} never reached {wanted:?}, last reported {reported:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The interface ids the `subnet-id`-narrowed `DescribeNetworkInterfaces` reports, sorted.
async fn interfaces_in_subnet(case: &str, router: &MultiServiceRouter, subnet_id: &str) -> Vec<String> {
    let body = ok(
        case,
        router,
        "DescribeNetworkInterfaces",
        &filters(&[("subnet-id", &[subnet_id])]),
    )
    .await;
    let mut held = elements(&body, "networkInterfaceId");
    held.sort();
    held
}

/// The `DescribeNetworkInterfaces` body for the one interface `network_interface_id` names.
async fn describe_interface(
    case: &str,
    router: &MultiServiceRouter,
    network_interface_id: &str,
) -> String {
    ok(
        case,
        router,
        "DescribeNetworkInterfaces",
        &indexed("NetworkInterfaceId", &[network_interface_id]),
    )
    .await
}

/// The element of `body` that reports the interface `network_interface_id`: the element whose
/// own `networkInterfaceId` child is that id, whether it sits in a describe's set or in the
/// `networkInterfaceSet` an instance carries.
fn interface_item<'a, 'i>(
    parsed: &'a roxmltree::Document<'i>,
    network_interface_id: &str,
) -> Option<roxmltree::Node<'a, 'i>> {
    parsed.descendants().find(|node| {
        node.is_element()
            && child_text(*node, "networkInterfaceId").as_deref() == Some(network_interface_id)
    })
}

/// The interface's own status and whether it reports an attachment at all, read through the
/// document so the interface's status is never confused with its attachment's.
fn held_state(case: &str, body: &str, network_interface_id: &str) -> (Option<String>, bool) {
    let parsed = document(case, body);
    let item = interface_item(&parsed, network_interface_id).unwrap_or_else(|| {
        panic!("case {case:?}: no interface {network_interface_id} reported in {body}")
    });
    (
        child_text(item, "status"),
        child(item, "attachment").is_some(),
    )
}

/// The network interface ids an instance report says it holds, sorted: the entries of the
/// `networkInterfaceSet` the instance carries, so an id is read only where the INSTANCE says
/// it holds one.
fn interfaces_the_instance_holds(case: &str, body: &str) -> Vec<String> {
    let parsed = document(case, body);
    let mut ids: Vec<String> = parsed
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "networkInterfaceSet")
        .flat_map(|set| {
            set.children()
                .filter(roxmltree::Node::is_element)
                .filter_map(|item| child_text(item, "networkInterfaceId"))
                .collect::<Vec<String>>()
        })
        .collect();
    ids.sort();
    ids
}

/// Look again at the subnet's interfaces until exactly `surviving` are left in it and each of
/// them holds no attachment at all, or the deadline passes.
///
/// One poll for both halves of the rule: the interfaces the termination takes with it are
/// gone and the ones it leaves behind are detached, and both were owed at the same instant.
async fn poll_until_detached(
    case: &str,
    router: &MultiServiceRouter,
    subnet_id: &str,
    surviving: &[String],
) {
    let deadline = Instant::now() + poll_deadline();
    loop {
        let held = interfaces_in_subnet(case, router, subnet_id).await;
        let mut attachments: Vec<(String, Option<String>, bool)> = Vec::new();
        if held == surviving {
            for network_interface_id in surviving {
                let body = describe_interface(case, router, network_interface_id).await;
                let (status, attached) = held_state(case, &body, network_interface_id);
                attachments.push((network_interface_id.clone(), status, attached));
            }
            if attachments
                .iter()
                .all(|(_, status, attached)| !*attached && status.as_deref() == Some(AVAILABLE))
            {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {surviving:?} left in {subnet_id} with no attachment, \
             got {held:?} reporting {attachments:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE: a terminated instance holds no interface, an interface it did not take with it
/// is detached and deletable, and the subnet it sits in cannot be deleted until it is gone.
#[tokio::test]
async fn an_interface_that_outlives_its_instance_is_detached_and_holds_its_subnet() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = super::ec2_query::emulator();
        let zone = ec2::state::availability_zones_in_region(REGION)
            .first()
            .map(|zone| zone.zone_name.clone())
            .expect("a Region reports Availability Zones");

        let vpc_id = {
            let body = ok(case, &router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
            element(&body, "vpcId").unwrap_or_default()
        };
        let subnet_id = {
            let body = ok(
                case,
                &router,
                "CreateSubnet",
                &[
                    param("VpcId", &vpc_id),
                    param("CidrBlock", SUBNET_CIDR),
                    param("AvailabilityZone", &zone),
                ],
            )
            .await;
            element(&body, "subnetId").unwrap_or_default()
        };
        assert!(
            !subnet_id.is_empty(),
            "case {case:?}: the create must report the subnet it made"
        );

        // The launch, and the interfaces that are to outlive it.
        let mut launch = vec![
            param("ImageId", AMI),
            param("InstanceType", INSTANCE_TYPE),
            param("MinCount", "1"),
            param("MaxCount", "1"),
        ];
        let mut to_attach: Vec<(String, i32)> = Vec::new();
        match row.attached {
            Attached::ByAttachCall(device_indexes) => {
                launch.push(param("SubnetId", &subnet_id));
                for device_index in device_indexes {
                    let network_interface_id = create_interface(case, &router, &subnet_id).await;
                    to_attach.push((network_interface_id, *device_index));
                }
            }
            Attached::NamedByTheLaunch => {
                let network_interface_id = create_interface(case, &router, &subnet_id).await;
                launch.push(param("NetworkInterface.1.DeviceIndex", "0"));
                launch.push(param(
                    "NetworkInterface.1.NetworkInterfaceId",
                    &network_interface_id,
                ));
            }
            Attached::CreatedByTheLaunchAndKept => {
                launch.push(param("NetworkInterface.1.DeviceIndex", "0"));
                launch.push(param("NetworkInterface.1.SubnetId", &subnet_id));
                launch.push(param("NetworkInterface.1.DeleteOnTermination", "false"));
            }
        }
        let body = ok(case, &router, "RunInstances", &launch).await;
        let instance_id = element(&body, "instanceId").unwrap_or_default();
        assert!(
            !instance_id.is_empty(),
            "case {case:?}: the launch reported no instance: {body}"
        );
        poll_until_state(case, &router, &instance_id, RUNNING).await;

        // Which interfaces are to survive the termination: the ones this row attached by
        // their own call, or the eth0 of a launch that named or kept one.
        let surviving: Vec<String> = match row.attached {
            Attached::ByAttachCall(_) => {
                for (network_interface_id, device_index) in &to_attach {
                    ok(
                        case,
                        &router,
                        "AttachNetworkInterface",
                        &[
                            param("NetworkInterfaceId", network_interface_id),
                            param("InstanceId", &instance_id),
                            param("DeviceIndex", &device_index.to_string()),
                        ],
                    )
                    .await;
                }
                to_attach
                    .iter()
                    .map(|(network_interface_id, _)| network_interface_id.clone())
                    .collect()
            }
            Attached::NamedByTheLaunch | Attached::CreatedByTheLaunchAndKept => {
                vec![primary_network_interface(&router, REGION, case, &instance_id).await]
            }
        };
        let mut surviving = surviving;
        surviving.sort();

        // While the instance runs, every interface it holds is in use and the subnet it runs
        // in cannot be deleted: the baseline the termination is read against.
        for network_interface_id in &surviving {
            let described = describe_interface(case, &router, network_interface_id).await;
            let (status, attached) = held_state(case, &described, network_interface_id);
            assert!(
                attached && status.as_deref() == Some("in-use"),
                "case {case:?}: {network_interface_id} must be held by the running instance, \
                 got status {status:?} and an attachment: {attached}"
            );
        }

        let body = ok(
            case,
            &router,
            "TerminateInstances",
            &indexed("InstanceId", &[instance_id.as_str()]),
        )
        .await;
        assert!(
            !body.is_empty(),
            "case {case:?}: TerminateInstances answered an empty body"
        );
        poll_until_state(case, &router, &instance_id, TERMINATED).await;

        // The rule: the interfaces the instance did not take with it are still in the subnet,
        // detached and available, and nothing else of the instance's is left there.
        poll_until_detached(case, &router, &subnet_id, &surviving).await;
        let instance_body = ok(
            case,
            &router,
            "DescribeInstances",
            &indexed("InstanceId", &[instance_id.as_str()]),
        )
        .await;
        assert_eq!(
            interfaces_the_instance_holds(case, &instance_body),
            Vec::<String>::new(),
            "case {case:?}: a terminated instance holds no interface, got {instance_body}"
        );

        // A stored interface holds the subnet it was created in, so the delete is refused —
        // once per surviving interface, so a row with two of them is refused while either is
        // still there.
        for (deleted, network_interface_id) in surviving.iter().enumerate() {
            let (status, body) = call(
                &router,
                REGION,
                "DeleteSubnet",
                &[param("SubnetId", &subnet_id)],
            )
            .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, DEPENDENCY_VIOLATION),
                "case {case:?}: with {} interface(s) left in {subnet_id}, the delete must be \
                 refused as a dependency violation, got {status} with body {body}",
                surviving.len() - deleted
            );
            assert_eq!(
                error_message(&body),
                format!("The subnet '{subnet_id}' has dependencies and cannot be deleted."),
                "case {case:?}: expected the dependency sentence naming {subnet_id}, got {body}"
            );
            // Nothing holds the interface any more, so the caller can take it away — which is
            // what makes the refusal above something a teardown can act on.
            let (status, body) = call(
                &router,
                REGION,
                "DeleteNetworkInterface",
                &[param("NetworkInterfaceId", network_interface_id)],
            )
            .await;
            assert_unit_success(case, "DeleteNetworkInterface", status, &body);
        }

        // And with the last of them gone the subnet is free.
        let (status, body) = call(
            &router,
            REGION,
            "DeleteSubnet",
            &[param("SubnetId", &subnet_id)],
        )
        .await;
        assert_unit_success(case, "DeleteSubnet", status, &body);
        let (status, body) = call(
            &router,
            REGION,
            "DescribeSubnets",
            &indexed("SubnetId", &[subnet_id.as_str()]),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, INVALID_SUBNET_ID_NOT_FOUND),
            "case {case:?}: the deleted subnet's id names nothing, got {status} with body {body}"
        );
    }
}
