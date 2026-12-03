// SPDX-License-Identifier: CC0-1.0

//! The hybrid-DNS story reached with NOTHING BUT API CALLS: a client launches an instance,
//! waits for it to come under Systems Manager management, and resolves a private hosted zone's
//! record from the node's guest through an inbound Route 53 Resolver endpoint's addresses —
//! every span of it crossed BY THE CLOCK.
//!
//! RULE under test: AN INSTANCE AMAZON EC2 HOLDS UP, WHOSE INSTANCE PROFILE'S ROLE LETS ITS
//! AGENT CALL SYSTEMS MANAGER, IS A MANAGED NODE THIS ENDPOINT REPORTS `Online` WITHOUT
//! ANYTHING ASKING IT TO — so a client that only looks again until the node is there reaches it,
//! and looking does not change what a later look sees — and a command then sent to that node
//! runs its script in the guest and reaches a terminal status on the clock too, which is what
//! makes the VPC's DNS observable at all: the zones associated with the VPC answer at every
//! address its DNS answers at, an inbound Resolver endpoint's included, and a query to an
//! endpoint address is delivered only while a security group on that endpoint admits the query's
//! protocol and port.
//!
//! What this suite owns, beside `resolver_endpoint_dns_in_the_guest` — whose estate, clients and
//! answer table it drives rather than restating — is that the whole path SETTLES: nothing here
//! brings the registration or the invocation forward through the store, because the wait a
//! client performs (poll `DescribeInstanceInformation` until the node's `PingStatus` is `Online`,
//! then `SendCommand` and poll `GetCommandInvocation`) is the whole of what a client can do, and
//! a story that never settles for it is a story nothing can observe. Every case looks again
//! until the condition holds or a generous deadline passes; no assertion is made about elapsed
//! time.
//!
//! The rows span what the rule generalises over: WHICH address the guest sends its query to
//! (each of the endpoint's two addresses, the VPC's own range plus two, and the link-local
//! resolver), and WHICH protocol the endpoint's group admits as its DNS rule is revoked and
//! authorized again.

use serde_json::Value;

use super::command_fan_out_per_node_invocations::online;
use super::ec2_instance_managed_nodes::{Emulator, REGION};
use super::resolver_endpoint_dns_in_the_guest::{
    estate, output, revoke, Estate, ENDPOINT_IPS, LINK_LOCAL_RESOLVER, NO_SERVERS_LINE,
    NO_SERVERS_REACHED, RECORD_ADDRESS, ROLE, VPC_RANGE_RESOLVER, ZONE,
};

/// The `PingStatus` of a node whose agent is reaching the service
/// (`smithy_query(query="shape",shape="PingStatus")`: `Online | ConnectionLost | Inactive`).
const ONLINE: &str = "Online";

/// The `ResourceType` a node that is an Amazon EC2 instance reports
/// (`smithy_query(query="shape",shape="ResourceType")`).
const EC2_INSTANCE: &str = "EC2Instance";

/// The query a case sends from the guest: the zone's own record, asked of `server`.
fn query(server: &str) -> String {
    format!("dig +short @{server} app.{ZONE} A")
}

/// The row the UNFILTERED node report holds for `instance` — the other form of the read a
/// client makes, walked over as many pages as it takes.
async fn reported_unfiltered(emulator: &Emulator, case: &str, instance: &str) -> Value {
    emulator
        .nodes(case, REGION)
        .await
        .get(instance)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the whole report must hold {instance}"))
}

/// RULE: the node the launch registers is reported `Online` to a client that only looks again,
/// reading the report does not change what a later read sees, and the node's guest is then
/// answered the VPC's own zone at every address that VPC's DNS answers at — the endpoint's
/// included.
#[tokio::test]
async fn a_polling_client_reaches_the_node_and_its_guests_dns_answer() {
    let case = "the polled node and its guest's query";
    // Nothing of this estate is brought forward through the store: the registration is waited
    // out on the clock, which is the wait the client's own poll performs.
    let estate: Estate = estate(case, false).await;
    let node = online(&estate.emulator, case, &estate.instance).await;

    for (member, expected) in [
        ("InstanceId", estate.instance.as_str()),
        ("PingStatus", ONLINE),
        ("ResourceType", EC2_INSTANCE),
        // The role whose credentials the agent registered with, under the name IAM holds it by:
        // "the role assigned to an Amazon EC2 instance" (`InstanceInformation$IamRole`).
        ("IamRole", ROLE),
    ] {
        assert_eq!(
            node[member].as_str(),
            Some(expected),
            "case {case:?}: expected {member} {expected:?}, got {node}"
        );
    }
    for member in ["AgentVersion", "LastPingDateTime", "RegistrationDate"] {
        assert!(
            !node[member].is_null(),
            "case {case:?}: a registered node must report {member}, got {node}"
        );
    }

    // READING the report is not what registers the node: the whole report holds the same node,
    // with the registration instant the filtered read answered, and a later read of either form
    // answers that same instant.
    let unfiltered = reported_unfiltered(&estate.emulator, case, &estate.instance).await;
    let again = online(&estate.emulator, case, &estate.instance).await;
    for (form, read) in [("the whole report", &unfiltered), ("a later read", &again)] {
        assert_eq!(
            read["RegistrationDate"], node["RegistrationDate"],
            "case {case:?}: expected {form} to answer one registration instant, got {read} \
             after {node}"
        );
        assert_eq!(
            read["PingStatus"].as_str(),
            Some(ONLINE),
            "case {case:?}: expected {form} to keep the node {ONLINE}, got {read}"
        );
    }

    // (the row, the address the guest asks)
    let rows: &[(&str, &str)] = &[
        ("the endpoint's address in the first subnet", ENDPOINT_IPS[0]),
        (
            "the endpoint's address in the second subnet",
            ENDPOINT_IPS[1],
        ),
        ("the VPC's own range plus two", VPC_RANGE_RESOLVER),
        ("the link-local resolver of the VPC", LINK_LOCAL_RESOLVER),
    ];
    for (row, server) in rows {
        let (written, code) = output(&estate, row, &query(server)).await;
        assert_eq!(
            written,
            format!("{RECORD_ADDRESS}\n"),
            "case {row:?}: expected the zone's own record from {server}, got {written:?}"
        );
        assert_eq!(code, 0, "case {row:?}: expected exit 0, got {code}");
    }
}

/// RULE: the same holds for the gate on the way in — with every span still crossed by the clock,
/// a query to an endpoint address is delivered only while one of that endpoint's security groups
/// admits the query's protocol and port, so revoking the DNS rule on one protocol denies the
/// query carried by it and leaves the other protocol's, and the VPC's own resolver, answering.
#[tokio::test]
async fn the_endpoints_dns_rule_decides_the_polled_nodes_query() {
    let case = "the gated query of a polled node";
    let estate = estate(case, false).await;
    online(&estate.emulator, case, &estate.instance).await;

    revoke(&estate.emulator, case, &estate.security_group, "udp").await;

    // (the row, the query the guest sends, whether it is answered)
    let over_tcp = format!("dig +short +tcp @{} app.{ZONE} A", ENDPOINT_IPS[0]);
    let rows: &[(&str, &str, bool)] = &[
        (
            "the datagram query whose rule was revoked",
            &query(ENDPOINT_IPS[0]),
            false,
        ),
        (
            "the second address of the same endpoint, behind the same group",
            &query(ENDPOINT_IPS[1]),
            false,
        ),
        (
            "the query on the protocol whose rule is still there",
            over_tcp.as_str(),
            true,
        ),
        (
            "the VPC's own resolver, which no security group gates",
            &query(LINK_LOCAL_RESOLVER),
            true,
        ),
    ];
    for (row, script, answered) in rows {
        let (written, code) = output(&estate, row, script).await;
        if *answered {
            assert_eq!(
                written,
                format!("{RECORD_ADDRESS}\n"),
                "case {row:?}: expected the zone's own record, got {written:?}"
            );
            assert_eq!(code, 0, "case {row:?}: expected exit 0, got {code}");
        } else {
            assert!(
                written.contains(NO_SERVERS_LINE) && !written.contains(RECORD_ADDRESS),
                "case {row:?}: expected {NO_SERVERS_LINE:?} and no answer at all, got {written:?}"
            );
            assert_eq!(
                code, NO_SERVERS_REACHED,
                "case {row:?}: expected exit {NO_SERVERS_REACHED}, got {code}"
            );
        }
    }
}
