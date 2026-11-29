// SPDX-License-Identifier: CC0-1.0

//! The TEARDOWN half of a VPC's lifecycle, driven end to end over the wire the service
//! speaks (`ec2Query`: an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=…`, answered with XML — README.md / OPERATIONS.md "Wire protocol"). ec2Query is
//! selected by the `ec2` signing name in the request's SigV4 credential scope, so every call
//! here carries one.
//!
//! THE RULE: a VPC's teardown CONVERGES. A network interface whose attachment is marked to go
//! with its instance — "indicates whether the network interface is deleted when the instance
//! is terminated" (`InstanceNetworkInterfaceAttachment$DeleteOnTermination`) — is released at
//! the instant the termination completes, whether or not anybody calls again, and with it the
//! public IPv4 address Amazon had mapped onto it; so a `DescribeNetworkInterfaces` narrowed to
//! the launch subnets drains to just the interfaces something still holds, nothing in the VPC
//! maps a public address any more, and the ordered release the EC2 User Guide prescribes —
//! detach the internet gateway, then delete it — answers HTTP 200 with `return` `true` at each
//! step. For as long as the dependency each of those two operations documents is really there,
//! and no longer, it is refused with `DependencyViolation`: a VPC that "must not contain any
//! running instances with Elastic IP addresses or public IPv4 addresses"
//! (`DetachInternetGateway`) holds the detach, and "you must detach the internet gateway from
//! the VPC before you can delete it" (`DeleteInternetGateway`) holds the delete.
//!
//! The rows span what that rule generalises over: how many instances the VPC runs, how many
//! subnets they are spread across, where a public IPv4 address came from (the subnet's
//! `MapPublicIpOnLaunch`, the launch's own `AssociatePublicIpAddress`, or nowhere at all), and
//! whether the launch asked for its interface to be kept past its instance. The recorded case
//! — one instance given a public address, terminated, then the gateway detached and deleted —
//! is one row among them.

use std::time::{Duration, Instant};

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{
    call, described_instance_state, element, elements, envelope_children, error_code,
    error_message, filters, indexed, primary_network_interface,
};
use super::wire::{Param, param};

/// The Region every call here is signed for. Nothing this suite reads is a fact of the
/// Region; it only picks which account's network the store holds.
const REGION: &str = "us-east-1";

/// The image every launch names: `RunInstances` only has to accept the id, and which image an
/// instance was launched from has no bearing on the interface its launch creates.
const AMI: &str = "ami-0123456789abcdef0";

/// The CIDR block of the VPC each row creates, outside the `172.31.0.0/16` a default VPC has,
/// so a reported address says which network it came from.
const VPC_CIDR: &str = "10.90.0.0/16";

/// The state an instance a launch minted reaches before it holds anything
/// (`InstanceState$Name`).
const RUNNING: &str = "running";

/// The state a terminated instance reaches, at which the clock owes the release this suite
/// waits for (`InstanceState$Name`).
const TERMINATED: &str = "terminated";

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
/// call whose modelled output is `Unit`, which both halves of the gateway release are.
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
    assert!(
        envelope_children(case, body, action, "requestId")
            .first()
            .is_some_and(|request_id| !request_id.is_empty()),
        "case {case:?}: expected {action}Response to carry a requestId, got {body}"
    );
}

/// What one launch of a row asks for.
struct Launch {
    /// Which of the row's subnets the instance is placed in, by position in
    /// [`Row::subnets_map_public_ip`].
    subnet: usize,
    /// `AssociatePublicIpAddress` of the launch's own eth0 entry, or `None` for a launch that
    /// names no interface at all and so takes the subnet's answer.
    associate_public_ip: Option<bool>,
    /// `DeleteOnTermination` of that entry, or `None` for a launch that names no interface:
    /// "when you launch an instance, the primary network interface is deleted on termination"
    /// (`InstanceNetworkInterfaceAttachment$DeleteOnTermination`).
    delete_on_termination: Option<bool>,
}

/// One row of the teardown table.
struct Row {
    case: &'static str,
    /// One entry per subnet the row creates, each saying whether that subnet maps a public
    /// IPv4 address on launch (`Subnet$MapPublicIpOnLaunch`).
    subnets_map_public_ip: &'static [bool],
    /// The instances the row runs in the VPC, one `RunInstances` call each.
    launches: &'static [Launch],
}

/// The rows: one instance given its address by the subnet, one given it by its own interface
/// entry, two instances spread over two subnets, three instances given no address at all, and
/// one whose interface is kept past it beside one that goes with its instance.
const ROWS: &[Row] = &[
    Row {
        case: "one instance, its address from the subnet it is placed in",
        subnets_map_public_ip: &[true],
        launches: &[Launch {
            subnet: 0,
            associate_public_ip: None,
            delete_on_termination: None,
        }],
    },
    Row {
        case: "one instance, its address asked for by its own eth0 entry",
        subnets_map_public_ip: &[false],
        launches: &[Launch {
            subnet: 0,
            associate_public_ip: Some(true),
            delete_on_termination: Some(true),
        }],
    },
    Row {
        case: "two instances in two subnets, both given addresses",
        subnets_map_public_ip: &[true, true],
        launches: &[
            Launch {
                subnet: 0,
                associate_public_ip: None,
                delete_on_termination: None,
            },
            Launch {
                subnet: 1,
                associate_public_ip: Some(true),
                delete_on_termination: None,
            },
        ],
    },
    Row {
        case: "three instances in one subnet, none given a public address",
        subnets_map_public_ip: &[false],
        launches: &[
            Launch {
                subnet: 0,
                associate_public_ip: None,
                delete_on_termination: None,
            },
            Launch {
                subnet: 0,
                associate_public_ip: Some(false),
                delete_on_termination: None,
            },
            Launch {
                subnet: 0,
                associate_public_ip: None,
                delete_on_termination: Some(true),
            },
        ],
    },
    Row {
        case: "one interface kept past its instance beside one deleted with it",
        subnets_map_public_ip: &[false],
        launches: &[
            Launch {
                subnet: 0,
                associate_public_ip: None,
                delete_on_termination: Some(false),
            },
            Launch {
                subnet: 0,
                associate_public_ip: None,
                delete_on_termination: Some(true),
            },
        ],
    },
];

/// One instance a row launched, as the row has to read it back.
#[derive(Debug, Clone)]
struct Launched {
    instance_id: String,
    network_interface_id: String,
    /// Whether the launch asked for that interface to go with the instance.
    deleted_with_instance: bool,
    /// Whether the launch is to be given a public IPv4 address, from its own entry or from
    /// the subnet it is placed in.
    public_address: bool,
}

/// Whether `launch` is given a public IPv4 address: its own entry decides when it names one,
/// otherwise the subnet it is placed in does — "indicates whether instances launched in this
/// subnet receive a public IPv4 address" (`Subnet$MapPublicIpOnLaunch`).
fn expects_public_address(launch: &Launch, subnet_maps_public_ip: bool) -> bool {
    launch
        .associate_public_ip
        .unwrap_or(subnet_maps_public_ip)
}

/// Look again until `instance_id` reports `wanted`, or a deadline far past the service's own
/// transition span passes: what is waited on is the STATE the instance reports, never a span
/// of time.
async fn poll_until_state(case: &str, router: &MultiServiceRouter, instance_id: &str, wanted: &str) {
    let deadline = Instant::now() + ec2::state::TRANSITION_DELAY * 60;
    loop {
        let reported = described_instance_state(router, REGION, instance_id).await;
        if reported == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {instance_id} never reached {wanted:?}, last reported {reported:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Look again at the `subnet-id`-narrowed `DescribeNetworkInterfaces` until it reports exactly
/// `wanted` interfaces, as the ids it reported — the poll a client doing ordered teardown runs
/// before it deletes the subnet and the VPC.
async fn poll_until_interfaces(
    case: &str,
    router: &MultiServiceRouter,
    subnets: &[&str],
    wanted: usize,
) -> Vec<String> {
    let deadline = Instant::now() + ec2::state::TRANSITION_DELAY * 60;
    loop {
        let body = ok(
            case,
            router,
            "DescribeNetworkInterfaces",
            &filters(&[("subnet-id", subnets)]),
        )
        .await;
        let held = elements(&body, "networkInterfaceId");
        if held.len() == wanted {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {wanted} interface(s) in {subnets:?} once every \
             termination had completed, got {held:?} from {body}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// The `ipAddress` one instance reports (`Instance$PublicIpAddress` is `<ipAddress>` on the
/// wire), or `None` when it reports none at all.
async fn reported_public_address(
    case: &str,
    router: &MultiServiceRouter,
    instance_id: &str,
) -> Option<String> {
    let body = ok(
        case,
        router,
        "DescribeInstances",
        &indexed("InstanceId", &[instance_id]),
    )
    .await;
    element(&body, "ipAddress").filter(|address| !address.is_empty())
}

/// THE RULE: every interface a launch is to be deleted with goes when its instance reaches
/// `terminated`, so the subnet-narrowed interface report drains and the internet gateway's
/// detach and delete each answer 200 — and until then each is refused with the dependency it
/// documents.
#[tokio::test]
async fn a_vpc_teardown_converges_once_its_terminated_instances_release_their_interfaces() {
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
        let internet_gateway_id = {
            let body = ok(case, &router, "CreateInternetGateway", &[]).await;
            element(&body, "internetGatewayId").unwrap_or_default()
        };
        let attach = |internet_gateway_id: String, vpc_id: String| {
            let router = &router;
            async move {
                let (status, body) = call(
                    router,
                    REGION,
                    "AttachInternetGateway",
                    &[
                        param("InternetGatewayId", &internet_gateway_id),
                        param("VpcId", &vpc_id),
                    ],
                )
                .await;
                assert_unit_success(case, "AttachInternetGateway", status, &body);
            }
        };
        attach(internet_gateway_id.clone(), vpc_id.clone()).await;

        // One subnet per entry, each carrying the `MapPublicIpOnLaunch` the row asked for.
        let mut subnets: Vec<String> = Vec::new();
        for (index, maps_public_ip) in row.subnets_map_public_ip.iter().enumerate() {
            let body = ok(
                case,
                &router,
                "CreateSubnet",
                &[
                    param("VpcId", &vpc_id),
                    param("CidrBlock", &format!("10.90.{}.0/24", index + 1)),
                    param("AvailabilityZone", &zone),
                ],
            )
            .await;
            let subnet_id = element(&body, "subnetId").unwrap_or_default();
            if *maps_public_ip {
                ok(
                    case,
                    &router,
                    "ModifySubnetAttribute",
                    &[
                        param("SubnetId", &subnet_id),
                        param("MapPublicIpOnLaunch.Value", "true"),
                    ],
                )
                .await;
            }
            subnets.push(subnet_id);
        }

        // The row's instances, one launch each.
        let mut launched: Vec<Launched> = Vec::new();
        for launch in row.launches {
            let subnet_id = subnets
                .get(launch.subnet)
                .unwrap_or_else(|| panic!("case {case:?}: no subnet at {}", launch.subnet))
                .clone();
            let mut params = vec![
                param("ImageId", AMI),
                param("MinCount", "1"),
                param("MaxCount", "1"),
            ];
            // A launch that names no member of its eth0 at all names no interface either, so
            // it is placed in the subnet directly and the subnet's own attribute answers for
            // the address.
            let members: Vec<(&str, String)> = launch
                .associate_public_ip
                .map(|asked| ("AssociatePublicIpAddress", asked.to_string()))
                .into_iter()
                .chain(
                    launch
                        .delete_on_termination
                        .map(|asked| ("DeleteOnTermination", asked.to_string())),
                )
                .collect();
            if members.is_empty() {
                params.push(param("SubnetId", &subnet_id));
            } else {
                params.push(param("NetworkInterface.1.DeviceIndex", "0"));
                params.push(param("NetworkInterface.1.SubnetId", &subnet_id));
                for (name, value) in &members {
                    params.push(param(&format!("NetworkInterface.1.{name}"), value));
                }
            }
            let body = ok(case, &router, "RunInstances", &params).await;
            let instance_id = element(&body, "instanceId").unwrap_or_default();
            assert!(
                !instance_id.is_empty(),
                "case {case:?}: the launch reported no instance: {body}"
            );
            let network_interface_id =
                primary_network_interface(&router, REGION, case, &instance_id).await;
            launched.push(Launched {
                instance_id,
                network_interface_id,
                // "When you launch an instance, the primary network interface is deleted on
                // termination" — so a launch that asked for nothing is deleted with it.
                deleted_with_instance: launch.delete_on_termination.unwrap_or(true),
                public_address: expects_public_address(
                    launch,
                    row.subnets_map_public_ip[launch.subnet],
                ),
            });
        }

        // Each instance, once it is up and holding whatever the launch gave it: the dependency
        // the detach documents is about RUNNING instances, so the row waits for the state
        // rather than for a span of time.
        for instance in &launched {
            poll_until_state(case, &router, &instance.instance_id, RUNNING).await;
            let reported = reported_public_address(case, &router, &instance.instance_id).await;
            assert_eq!(
                reported.is_some(),
                instance.public_address,
                "case {case:?}: {} must report a public address: {}, got {reported:?}",
                instance.instance_id,
                instance.public_address
            );
        }

        // "You must detach the internet gateway from the VPC before you can delete it"
        // (`DeleteInternetGateway`): the attachment holds the delete whatever the VPC runs.
        let (status, body) = call(
            &router,
            REGION,
            "DeleteInternetGateway",
            &[param("InternetGatewayId", &internet_gateway_id)],
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "DependencyViolation"),
            "case {case:?}: an attached gateway's delete must be refused as a dependency \
             violation, got {status} with body {body}"
        );
        assert!(
            error_message(&body).contains(&internet_gateway_id),
            "case {case:?}: the refusal must name {internet_gateway_id}, got {body}"
        );

        // The detach is held only by a MAPPED public address: a VPC whose running instances
        // hold none is free to give its gateway up at once, which is the other half of the
        // same rule — so the rows that hold one are refused, and the rows that hold none
        // succeed and re-attach to carry on.
        let holds_the_detach = launched.iter().any(|instance| instance.public_address);
        let (status, body) = call(
            &router,
            REGION,
            "DetachInternetGateway",
            &[
                param("InternetGatewayId", &internet_gateway_id),
                param("VpcId", &vpc_id),
            ],
        )
        .await;
        if holds_the_detach {
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "DependencyViolation"),
                "case {case:?}: a VPC holding a mapped public address must refuse the detach \
                 as a dependency violation, got {status} with body {body}"
            );
            assert!(
                error_message(&body).contains(&vpc_id),
                "case {case:?}: the refusal must name {vpc_id}, got {body}"
            );
        } else {
            assert_unit_success(case, "DetachInternetGateway", status, &body);
            attach(internet_gateway_id.clone(), vpc_id.clone()).await;
        }

        let instance_ids: Vec<&str> = launched
            .iter()
            .map(|instance| instance.instance_id.as_str())
            .collect();
        let body = ok(
            case,
            &router,
            "TerminateInstances",
            &indexed("InstanceId", &instance_ids),
        )
        .await;
        assert!(
            !body.is_empty(),
            "case {case:?}: TerminateInstances answered an empty body"
        );
        for instance in &launched {
            poll_until_state(case, &router, &instance.instance_id, TERMINATED).await;
        }

        // The drain: only the interfaces something still holds are left in the launch
        // subnets, which is an EMPTY set wherever every interface went with its instance.
        let surviving: Vec<&Launched> = launched
            .iter()
            .filter(|instance| !instance.deleted_with_instance)
            .collect();
        let subnet_ids: Vec<&str> = subnets.iter().map(String::as_str).collect();
        let held = poll_until_interfaces(case, &router, &subnet_ids, surviving.len()).await;
        for instance in &launched {
            let present = held.contains(&instance.network_interface_id);
            assert_eq!(
                present,
                !instance.deleted_with_instance,
                "case {case:?}: {} must outlive its instance: {}, got {held:?}",
                instance.network_interface_id,
                !instance.deleted_with_instance
            );
        }
        // The address Amazon had mapped onto a released interface goes with it, so the
        // instance that reported it as its own reports none.
        for instance in &launched {
            if !instance.deleted_with_instance {
                continue;
            }
            let reported = reported_public_address(case, &router, &instance.instance_id).await;
            assert_eq!(
                reported, None,
                "case {case:?}: {} holds no public address once its interface is released, \
                 got {reported:?}",
                instance.instance_id
            );
        }

        // The ordered release the teardown is blocked on, now that nothing holds it.
        let (status, body) = call(
            &router,
            REGION,
            "DetachInternetGateway",
            &[
                param("InternetGatewayId", &internet_gateway_id),
                param("VpcId", &vpc_id),
            ],
        )
        .await;
        assert_unit_success(case, "DetachInternetGateway", status, &body);
        let body = ok(
            case,
            &router,
            "DescribeInternetGateways",
            &indexed("InternetGatewayId", &[internet_gateway_id.as_str()]),
        )
        .await;
        assert!(
            elements(&body, "vpcId").is_empty(),
            "case {case:?}: the detached gateway attaches no VPC, got {body}"
        );
        let (status, body) = call(
            &router,
            REGION,
            "DeleteInternetGateway",
            &[param("InternetGatewayId", &internet_gateway_id)],
        )
        .await;
        assert_unit_success(case, "DeleteInternetGateway", status, &body);
        let (status, body) = call(
            &router,
            REGION,
            "DescribeInternetGateways",
            &indexed("InternetGatewayId", &[internet_gateway_id.as_str()]),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "InvalidInternetGatewayID.NotFound"),
            "case {case:?}: the deleted gateway's id names nothing, got {status} with body \
             {body}"
        );
    }
}
