// SPDX-License-Identifier: CC0-1.0

//! What the HTTP CLIENT inside one instance's guest gets when it fetches from ANOTHER machine
//! of the account, driven through the one seam a program of a guest runs through
//! (`run_in_instance_guest`, which is what the agent inside a guest delivers a script to), over
//! a network built through this service's own API (`ec2Query`, through the crate's shared
//! [`super::ec2_query`] harness).
//!
//! RULE: a request from inside a guest to another machine's address is carried only where the
//! NETWORK between the two carries it — each side's subnet has to hold a route to the other's
//! address, through a target that is available ("the `blackhole` state indicates that the
//! route's target isn't available", `Route$State`) — and it is then answered by THAT machine's
//! own server out of THAT machine's own storage. So the client reports, as its own documented
//! exit statuses: the document and the server's status where the request was served, a REFUSED
//! connection (7) where the packets arrived and nothing was listening, and its own TIMEOUT (28)
//! where nothing carried them at all — which is what tells a dropped packet from a refused
//! connection. A transfer that was never answered writes `000` for `%{http_code}`, the
//! three-digit form that variable's own documentation states.
//!
//! The rows differ along what the rule generalises over: WHERE the server is (the same subnet,
//! another subnet of the same VPC, a peered VPC), WHAT the network between them is (a local
//! route, a peering with a route on each side, a peering with a route on one side only, a
//! peering nobody has accepted), and WHAT is listening (a server of that machine, a port
//! nothing of it listens on, an address no machine of the account has). No row is the
//! specification.
//!
//! Nothing waits a fixed time for a state the clock owes: the guest boots, the peering's own
//! move and the route's state are each looked for AGAIN until the API reports them, under a
//! deadline far past the service's own transition span.

use std::time::{Duration, Instant};

use base64::Engine as _;
use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec, TRANSITION_DELAY};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements};
use super::wire::{Param, child_text, document, param, set_items};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The two VPCs the rows are built in, and the subnets of each.
const VPC_A_CIDR: &str = "10.70.0.0/16";
const SUBNET_A_CIDR: &str = "10.70.1.0/24";
const SUBNET_A_SECOND_CIDR: &str = "10.70.2.0/24";
const VPC_B_CIDR: &str = "10.71.0.0/16";
const SUBNET_B_CIDR: &str = "10.71.1.0/24";

/// The marker the server machine's own program writes into the document it serves, so a body
/// that came off THAT machine's storage can be told from anything else.
const MARKER: &str = "served-by-the-peer-4c81";

/// The port the server its own program installs listens on, and one nothing of it listens on.
const SERVED_PORT: u16 = 80;
const CLOSED_PORT: u16 = 8081;

/// The document root that server serves out of the machine's own storage.
const DOCUMENT_ROOT: &str = "/var/www/html";

/// The exit statuses the client answers with, as the curl manual's exit codes name them and as
/// the workspace's one reading of that client exports them.
const FETCHED: i32 = 0;
const REFUSED: i32 = ::service_common::instance_metadata_service::COULD_NOT_CONNECT;
const TIMED_OUT: i32 = ::service_common::instance_metadata_service::OPERATION_TIMED_OUT;

/// What `%{http_code}` writes for a transfer that was never answered.
const NO_STATUS: &str = "000";

/// How long a row waits for a state the clock owes, and how often it looks again. Generous on
/// purpose: the deadline is only here so a failure is a failure rather than a hang.
fn deadline() -> Duration {
    TRANSITION_DELAY * 60
}

/// One successful call of `action`, as its body.
async fn ok_body(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One emulator over its own engine, with one AMI of the calling account seeded the way a
/// register operation would store it.
fn emulator() -> (
    MultiServiceRouter,
    std::sync::Arc<engine::InMemoryEngine>,
    String,
) {
    let (router, engine) = super::ec2_query::emulator();
    let image_id = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.insert_image(ImageSpec {
            name: "al2023-ami-2023.6.20241111.0-kernel-6.1-x86_64".to_string(),
            ..ImageSpec::default()
        })
    };
    (router, engine, image_id)
}

/// The VPC `CreateVpc` makes for `cidr_block`.
async fn create_vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str) -> String {
    let body = ok_body(case, router, "CreateVpc", &[param("CidrBlock", cidr_block)]).await;
    element(&body, "vpcId").unwrap_or_else(|| panic!("CreateVpc answered no vpcId: {body}"))
}

/// The subnet `CreateSubnet` makes in `vpc_id`.
async fn create_subnet(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    cidr_block: &str,
) -> String {
    let body = ok_body(
        case,
        router,
        "CreateSubnet",
        &[
            param("VpcId", vpc_id),
            param("CidrBlock", cidr_block),
            param("AvailabilityZone", "us-west-2a"),
        ],
    )
    .await;
    element(&body, "subnetId")
        .unwrap_or_else(|| panic!("CreateSubnet answered no subnetId: {body}"))
}

/// The route table the subnets of `vpc_id` route through: the one table a fresh VPC comes
/// with, which is its MAIN table.
async fn main_route_table(case: &str, router: &MultiServiceRouter, vpc_id: &str) -> String {
    let body = ok_body(
        case,
        router,
        "DescribeRouteTables",
        &[
            param("Filter.1.Name", "vpc-id"),
            param("Filter.1.Value.1", vpc_id),
        ],
    )
    .await;
    elements(&body, "routeTableId")
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the VPC {vpc_id} has no route table: {body}"))
}

/// One instance launched in `subnet_id`, with `user_data` as its own program — answered as its
/// id, its private address and the security group its interface is in.
async fn launch(
    case: &str,
    router: &MultiServiceRouter,
    image_id: &str,
    subnet_id: &str,
    user_data: Option<&str>,
) -> (String, String, String) {
    let mut params = vec![
        param("ImageId", image_id),
        param("InstanceType", "t3.micro"),
        param("MinCount", "1"),
        param("MaxCount", "1"),
        param("SubnetId", subnet_id),
    ];
    if let Some(user_data) = user_data {
        params.push(param(
            "UserData",
            &base64::engine::general_purpose::STANDARD.encode(user_data),
        ));
    }
    let body = ok_body(case, router, "RunInstances", &params).await;
    let instance_id = element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances answered no instance: {body}"));
    let private_ip = element(&body, "privateIpAddress").unwrap_or_else(|| {
        panic!("case {case:?}: the launch must report the instance's own address: {body}")
    });
    let group_id = element(&body, "groupId").unwrap_or_else(|| {
        panic!("case {case:?}: the launch must report the interface's group: {body}")
    });
    (instance_id, private_ip, group_id)
}

/// Look at the instance through the API until its guest has BOOTED — which is the write that
/// runs its user-data program — so a probe is made against a machine that is really up.
async fn await_boot(
    case: &str,
    router: &MultiServiceRouter,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    instance_id: &str,
) {
    let give_up = Instant::now() + deadline();
    loop {
        // The look is `DescribeInstances`, so the boot the launch owes is materialised exactly
        // as it is for any other caller.
        ok_body(
            case,
            router,
            "DescribeInstances",
            &[param("InstanceId.1", instance_id)],
        )
        .await;
        let booted = {
            let store = engine.state::<Ec2State>();
            let guard = store.lock();
            guard
                .instances
                .get(instance_id)
                .is_some_and(|instance| !instance.boots.is_empty())
        };
        if booted {
            return;
        }
        assert!(
            Instant::now() < give_up,
            "case {case:?}: the guest of {instance_id} never came up"
        );
        tokio::time::sleep(TRANSITION_DELAY / 10).await;
    }
}

/// Peer the two VPCs, accept the request, and look at the connection AGAIN until the describe
/// reports it `active` — the one state in which it carries traffic. Answers its id.
async fn peer_and_activate(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    peer_vpc_id: &str,
) -> String {
    let id = request_peering(case, router, vpc_id, peer_vpc_id).await;
    ok_body(
        case,
        router,
        "AcceptVpcPeeringConnection",
        &[param("VpcPeeringConnectionId", &id)],
    )
    .await;
    let give_up = Instant::now() + deadline();
    loop {
        let body = ok_body(
            case,
            router,
            "DescribeVpcPeeringConnections",
            &[param("VpcPeeringConnectionId.1", &id)],
        )
        .await;
        if element(&body, "code").as_deref()
            == Some(ec2::state::VPC_PEERING_CONNECTION_STATE_ACTIVE)
        {
            return id;
        }
        assert!(
            Instant::now() < give_up,
            "case {case:?}: the peering {id} never became active: {body}"
        );
        tokio::time::sleep(TRANSITION_DELAY / 10).await;
    }
}

/// Request a peering between the two VPCs without answering it, and answer its id.
async fn request_peering(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    peer_vpc_id: &str,
) -> String {
    let body = ok_body(
        case,
        router,
        "CreateVpcPeeringConnection",
        &[param("VpcId", vpc_id), param("PeerVpcId", peer_vpc_id)],
    )
    .await;
    element(&body, "vpcPeeringConnectionId")
        .unwrap_or_else(|| panic!("case {case:?}: the create answered no connection: {body}"))
}

/// Add a route to `destination` across `peering` in the table `route_table_id`.
async fn create_route(
    case: &str,
    router: &MultiServiceRouter,
    route_table_id: &str,
    destination: &str,
    peering: &str,
) {
    ok_body(
        case,
        router,
        "CreateRoute",
        &[
            param("RouteTableId", route_table_id),
            param("DestinationCidrBlock", destination),
            param("VpcPeeringConnectionId", peering),
        ],
    )
    .await;
}

/// Admit TCP `port` from `source_cidr` on the security group `group_id`, so a row's outcome is
/// decided by the ROUTES rather than by the groups on the two interfaces.
async fn admit(
    case: &str,
    router: &MultiServiceRouter,
    group_id: &str,
    source_cidr: &str,
    port: u16,
) {
    ok_body(
        case,
        router,
        "AuthorizeSecurityGroupIngress",
        &[
            param("GroupId", group_id),
            param("IpPermissions.1.IpProtocol", "tcp"),
            param("IpPermissions.1.FromPort", &port.to_string()),
            param("IpPermissions.1.ToPort", &port.to_string()),
            param("IpPermissions.1.IpRanges.1.CidrIp", source_cidr),
        ],
    )
    .await;
}

/// What one script came to in the guest of `instance_id`: the status its last command exited
/// with, and the lines it wrote.
fn run_in_guest(
    case: &str,
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    instance_id: &str,
    script: &[String],
) -> (i32, Vec<String>) {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    let run = guard
        .run_in_instance_guest(instance_id, script)
        .unwrap_or_else(|| panic!("case {case:?}: the running guest must perform the script"));
    (run.status, run.output)
}

/// The program the client machine probes with: the one every documented "fetch it and tell me
/// the status" line is written with — silent, bounded by its own deadline, saving the document
/// and writing the response code.
fn probe(address: &str, port: u16) -> String {
    format!(
        "curl -s -m 8 -o /tmp/body -w '%{{http_code}}' http://{address}:{port}/index.html"
    )
}

/// The user-data program the SERVER machine runs: it installs a web server, starts its unit and
/// writes the document it serves out of the machine's own storage — the Amazon Linux family's
/// own package, unit and document root.
fn server_program() -> String {
    format!(
        "#!/bin/bash\nyum update -y\nyum install -y httpd\nsystemctl start httpd\necho \
         \"{MARKER}\" > {DOCUMENT_ROOT}/index.html\n"
    )
}

/// Where the server machine is, and what the network between the two is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Topology {
    /// The same subnet as the client, which the VPC's own local route covers.
    SameSubnet,
    /// Another subnet of the same VPC, which that same local route covers.
    SameVpcOtherSubnet,
    /// A peered VPC, with a route to the other side in EACH VPC's own table.
    PeeredBothRoutes,
    /// A peered VPC with a route on the CLIENT's side only, so nothing comes back.
    PeeredOneRoute,
    /// A peering nobody has accepted, with a route on each side: an unaccepted request joins
    /// no VPCs, so both routes are blackholes.
    PeeringNotAccepted,
}

/// One row: where the server is, which port the client probes, and what the client must then
/// report.
struct Row {
    case: &'static str,
    topology: Topology,
    /// The port the probe is made to.
    port: u16,
    /// The status the client must exit with.
    status: i32,
    /// What `%{http_code}` must say.
    code: &'static str,
    /// Whether the document the server holds must come back.
    served: bool,
}

/// The rows the rule is asserted over.
const ROWS: &[Row] = &[
    Row {
        case: "a server in the client's own subnet",
        topology: Topology::SameSubnet,
        port: SERVED_PORT,
        status: FETCHED,
        code: "200",
        served: true,
    },
    Row {
        case: "a server in another subnet of the same VPC",
        topology: Topology::SameVpcOtherSubnet,
        port: SERVED_PORT,
        status: FETCHED,
        code: "200",
        served: true,
    },
    Row {
        case: "a server in a peered VPC with a route on each side",
        topology: Topology::PeeredBothRoutes,
        port: SERVED_PORT,
        status: FETCHED,
        code: "200",
        served: true,
    },
    Row {
        case: "a server in a peered VPC with no return route",
        topology: Topology::PeeredOneRoute,
        port: SERVED_PORT,
        status: TIMED_OUT,
        code: NO_STATUS,
        served: false,
    },
    Row {
        case: "a server across a peering nobody has accepted",
        topology: Topology::PeeringNotAccepted,
        port: SERVED_PORT,
        status: TIMED_OUT,
        code: NO_STATUS,
        served: false,
    },
    Row {
        case: "a port nothing of the reachable machine is listening on",
        topology: Topology::SameSubnet,
        port: CLOSED_PORT,
        status: REFUSED,
        code: NO_STATUS,
        served: false,
    },
];

/// The rule, over every row.
#[tokio::test]
async fn a_guest_fetches_from_another_machine_only_where_the_network_carries_it() {
    for row in ROWS {
        let case = row.case;
        let (router, engine, image_id) = emulator();

        // The network: one VPC with two subnets for the client's side, and a second VPC for the
        // rows whose server is across a peering.
        let vpc_a = create_vpc(case, &router, VPC_A_CIDR).await;
        let subnet_a = create_subnet(case, &router, &vpc_a, SUBNET_A_CIDR).await;
        let subnet_a_second = create_subnet(case, &router, &vpc_a, SUBNET_A_SECOND_CIDR).await;
        let (vpc_b, subnet_b) = match row.topology {
            Topology::SameSubnet | Topology::SameVpcOtherSubnet => (None, None),
            _ => {
                let vpc_b = create_vpc(case, &router, VPC_B_CIDR).await;
                let subnet_b = create_subnet(case, &router, &vpc_b, SUBNET_B_CIDR).await;
                (Some(vpc_b), Some(subnet_b))
            }
        };
        let server_subnet = match row.topology {
            Topology::SameSubnet => subnet_a.clone(),
            Topology::SameVpcOtherSubnet => subnet_a_second.clone(),
            _ => subnet_b.clone().expect("the peered rows have a second VPC"),
        };

        // The two machines: the one that SERVES, whose own program installs the server and
        // writes the document, and the one that PROBES.
        let (server_id, server_address, server_group) = launch(
            case,
            &router,
            &image_id,
            &server_subnet,
            Some(&server_program()),
        )
        .await;
        let (client_id, _client_address, _client_group) =
            launch(case, &router, &image_id, &subnet_a, None).await;

        // The groups on the two interfaces admit the probe, so what each row is about is the
        // ROUTES between them: the server's group admits the client's whole VPC on both ports
        // the rows probe.
        for port in [SERVED_PORT, CLOSED_PORT] {
            admit(case, &router, &server_group, VPC_A_CIDR, port).await;
        }

        // The peering the row asks for, and the routes across it.
        if let (Some(vpc_b), Some(_)) = (vpc_b.as_ref(), subnet_b.as_ref()) {
            let peering = match row.topology {
                Topology::PeeringNotAccepted => {
                    request_peering(case, &router, &vpc_a, vpc_b).await
                }
                _ => peer_and_activate(case, &router, &vpc_a, vpc_b).await,
            };
            let table_a = main_route_table(case, &router, &vpc_a).await;
            create_route(case, &router, &table_a, VPC_B_CIDR, &peering).await;
            if row.topology != Topology::PeeredOneRoute {
                let table_b = main_route_table(case, &router, vpc_b).await;
                create_route(case, &router, &table_b, VPC_A_CIDR, &peering).await;
            }
        }

        // Both guests have to be UP: the server's program runs when its own guest boots, and
        // nothing can be run in the client before its own.
        await_boot(case, &router, &engine, &server_id).await;
        await_boot(case, &router, &engine, &client_id).await;

        let (status, output) = run_in_guest(
            case,
            &engine,
            &client_id,
            &[probe(&server_address, row.port)],
        );
        assert_eq!(
            status, row.status,
            "case {case:?}: expected the client to exit {expected}, got {status} and {output:?}",
            expected = row.status
        );
        assert_eq!(
            output.last().map(String::as_str),
            Some(row.code),
            "case {case:?}: expected the response code {code:?}, got {output:?}",
            code = row.code
        );

        // What came back is read off the client machine's own storage, where the probe saved
        // it: the document is the one the SERVER machine's own program wrote, and a probe
        // nothing answered saved none.
        let (_, saved) = run_in_guest(
            case,
            &engine,
            &client_id,
            &["cat /tmp/body".to_string()],
        );
        let saved = saved.join("\n");
        if row.served {
            assert!(
                saved.contains(MARKER),
                "case {case:?}: expected the document the server's own program wrote, got \
                 {saved:?}"
            );
        } else {
            assert!(
                !saved.contains(MARKER),
                "case {case:?}: a probe nothing answered must save no document, got {saved:?}"
            );
        }
    }
}

/// RULE: what the client gets is computed by the SERVER machine's own server out of that
/// machine's own storage, so a document that machine's later command writes is the document the
/// next fetch answers — and a path its document root holds nothing at is the server's own
/// not-found status, not a document.
#[tokio::test]
async fn the_document_a_guest_fetches_is_the_peer_machine_s_own_file() {
    let case = "a document the peer machine wrote after its boot";
    let (router, engine, image_id) = emulator();
    let vpc_a = create_vpc(case, &router, VPC_A_CIDR).await;
    let subnet_a = create_subnet(case, &router, &vpc_a, SUBNET_A_CIDR).await;
    let (server_id, server_address, server_group) = launch(
        case,
        &router,
        &image_id,
        &subnet_a,
        Some(&server_program()),
    )
    .await;
    let (client_id, _, _) = launch(case, &router, &image_id, &subnet_a, None).await;
    admit(case, &router, &server_group, VPC_A_CIDR, SERVED_PORT).await;
    await_boot(case, &router, &engine, &server_id).await;
    await_boot(case, &router, &engine, &client_id).await;

    // A path the server's document root holds nothing at: the server's own status for one,
    // answered to the machine next door exactly as it is to a program inside itself.
    let (status, output) = run_in_guest(
        case,
        &engine,
        &client_id,
        &[format!(
            "curl -s -m 8 -o /tmp/missing -w '%{{http_code}}' \
             http://{server_address}:{SERVED_PORT}/nothing-here.html"
        )],
    );
    assert_eq!(
        status, FETCHED,
        "case {case:?}: the server answered, so the transfer was made: {output:?}"
    );
    assert_eq!(
        output.last().map(String::as_str),
        Some("404"),
        "case {case:?}: expected the server's own not-found status, got {output:?}"
    );

    // The SERVER machine's own later command writes another document; the next fetch from the
    // client is that document.
    let second = "the-second-document-19bd";
    let (status, _) = run_in_guest(
        case,
        &engine,
        &server_id,
        &[format!(
            "echo \"{second}\" > {DOCUMENT_ROOT}/nothing-here.html"
        )],
    );
    assert_eq!(
        status, 0,
        "case {case:?}: the server machine must perform its own write"
    );
    let (status, output) = run_in_guest(
        case,
        &engine,
        &client_id,
        &[format!(
            "curl -s -m 8 http://{server_address}:{SERVED_PORT}/nothing-here.html"
        )],
    );
    assert_eq!(
        status, FETCHED,
        "case {case:?}: the document is there now, so the fetch was made: {output:?}"
    );
    assert!(
        output.iter().any(|line| line.contains(second)),
        "case {case:?}: expected the document the server machine just wrote, got {output:?}"
    );
}

/// RULE: the probe is a READ of the network — it changes nothing about either machine, so the
/// route table, the peering and the server's own files are what they were.
#[tokio::test]
async fn probing_another_machine_changes_nothing_about_either() {
    let case = "two probes of the same machine";
    let (router, engine, image_id) = emulator();
    let vpc_a = create_vpc(case, &router, VPC_A_CIDR).await;
    let subnet_a = create_subnet(case, &router, &vpc_a, SUBNET_A_CIDR).await;
    let (server_id, server_address, server_group) = launch(
        case,
        &router,
        &image_id,
        &subnet_a,
        Some(&server_program()),
    )
    .await;
    let (client_id, _, _) = launch(case, &router, &image_id, &subnet_a, None).await;
    admit(case, &router, &server_group, VPC_A_CIDR, SERVED_PORT).await;
    await_boot(case, &router, &engine, &server_id).await;
    await_boot(case, &router, &engine, &client_id).await;

    let before = served_files(&engine, &server_id);
    for look in ["the first probe", "the second probe"] {
        let (status, output) = run_in_guest(
            case,
            &engine,
            &client_id,
            &[probe(&server_address, SERVED_PORT)],
        );
        assert_eq!(
            status, FETCHED,
            "case {case:?}: {look} must be served, got {status} and {output:?}"
        );
    }
    assert_eq!(
        served_files(&engine, &server_id),
        before,
        "case {case:?}: the server machine's own storage must be untouched by a fetch"
    );

    // And the table the probe followed still reports its own routes, in the state its targets
    // put them in.
    let table = main_route_table(case, &router, &vpc_a).await;
    let body = ok_body(
        case,
        &router,
        "DescribeRouteTables",
        &[param("RouteTableId.1", &table)],
    )
    .await;
    let parsed = document(case, &body);
    let states: Vec<String> = set_items(parsed.root_element(), "routeTableSet")
        .into_iter()
        .flat_map(|held| set_items(held, "routeSet"))
        .filter_map(|route| child_text(route, "state"))
        .collect();
    assert_eq!(
        states,
        vec![ec2::state::ROUTE_STATE_ACTIVE.to_string()],
        "case {case:?}: the VPC's own local route must still carry its traffic, got {body}"
    );
}

/// The files the guest of `instance_id` holds, read straight out of the store.
fn served_files(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    instance_id: &str,
) -> std::collections::BTreeMap<String, String> {
    engine
        .state::<Ec2State>()
        .lock()
        .instances
        .get(instance_id)
        .map(|instance| instance.guest_files.clone())
        .unwrap_or_default()
}
