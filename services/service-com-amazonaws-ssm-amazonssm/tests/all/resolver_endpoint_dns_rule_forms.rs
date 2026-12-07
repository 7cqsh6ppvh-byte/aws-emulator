// SPDX-License-Identifier: CC0-1.0

//! WHICH ingress rule admits a DNS query to an inbound Route 53 Resolver endpoint, read from the
//! guest of a Systems Manager managed node — the gate taken over the FORMS a security-group rule
//! is written in, not only the form that names the DNS port and a range of the VPC.
//!
//! RULE under test: an instance Amazon EC2 holds up, whose instance profile's role lets its agent
//! call Systems Manager, becomes a managed node this service reports `Online` to a client that
//! only looks again, and a command sent to that node runs its script in the guest; a query that
//! script sends to an address of an inbound Resolver endpoint is DELIVERED exactly where one
//! ingress rule of one security group on that endpoint names, TOGETHER, the query's protocol, its
//! destination port and its sender — a rule's protocol keyword or the one that stands for every
//! protocol, a port range that COVERS the port or no range at all, and a source address range
//! holding the sender's address or a security group the sender is a member of. A query no such
//! rule names is DROPPED, so nothing at all comes back to the client rather than a refusal.
//!
//! What this suite owns, beside `resolver_endpoint_dns_in_the_guest` and
//! `polled_node_resolver_endpoint_dns` — whose estate, clients and answer table it drives rather
//! than restating — is that the gate is the RULE, not one spelling of it: those suites revoke and
//! authorize the one rule that names port 53 exactly, from the VPC's own range, so a gate that
//! compared a rule's members for equality instead of asking what the rule covers would answer
//! them identically. The rows here therefore differ along what the rule generalises over: the
//! PROTOCOL a rule is written on (a datagram keyword, a connection keyword, the value standing
//! for all of them), the PORT RANGE it states (a range covering the DNS port, a range beside it,
//! no range at all), and the SOURCE it names (an address range holding exactly the querying
//! machine, an address range holding nothing of this VPC, and the querying machine's own security
//! group).
//!
//! Nothing here waits a fixed time and no assertion is made about elapsed time: every span the
//! estate crosses is a stored due instant, waited out by looking again or brought forward through
//! the store by the shared estate.

use super::command_fan_out_per_node_invocations::online;
use super::ec2_instance_managed_nodes::Emulator;
use super::resolver_endpoint_dns_in_the_guest::{
    estate, output, revoke, Estate, ENDPOINT_IPS, NO_SERVERS_LINE, NO_SERVERS_REACHED,
    RECORD_ADDRESS, ZONE,
};

/// The protocol keywords a rule is written on, and the value that stands for every protocol:
/// "use `-1` to specify all protocols" (`IpPermission$IpProtocol`).
const UDP: &str = "udp";
const TCP: &str = "tcp";
const ALL_PROTOCOLS: &str = "-1";

/// An address range holding nothing of this VPC, from the block RFC 5737 reserves for
/// documentation — so no machine of the estate is in it.
const RANGE_HOLDING_NO_SENDER: &str = "192.0.2.0/24";

/// What a rule names as its sender.
enum Source {
    /// An address range, as `IpPermission$IpRanges` carries one.
    Range(String),
    /// A security group the sender is a member of, as `IpPermission$UserIdGroupPairs` carries
    /// one: "the source is the security group itself".
    Group,
}

/// One rule form, and what it admits to the endpoint's address.
struct Form {
    /// What the row is, named in every assertion it makes.
    case: &'static str,
    /// The `IpProtocol` the rule is written on.
    protocol: &'static str,
    /// The port range it states, or `None` for a rule that states none.
    ports: Option<(u16, u16)>,
    /// The sender it names.
    source: Source,
    /// Whether a datagram query to the endpoint's address is then answered.
    admits_udp: bool,
    /// Whether a query carried on a connection to that same address is.
    admits_tcp: bool,
}

/// Write one rule `form` into the group on the endpoint, or take it away again: `action` is
/// `AuthorizeSecurityGroupIngress` or `RevokeSecurityGroupIngress`, which carry the same rule
/// members, so one rendering of a form serves both directions.
async fn rule(estate: &Estate, form: &Form, action: &str) {
    let mut params: Vec<(String, String)> = vec![
        ("GroupId".to_string(), estate.security_group.clone()),
        (
            "IpPermissions.1.IpProtocol".to_string(),
            form.protocol.to_string(),
        ),
    ];
    if let Some((from, to)) = form.ports {
        params.push(("IpPermissions.1.FromPort".to_string(), from.to_string()));
        params.push(("IpPermissions.1.ToPort".to_string(), to.to_string()));
    }
    match &form.source {
        Source::Range(block) => params.push((
            "IpPermissions.1.IpRanges.1.CidrIp".to_string(),
            block.clone(),
        )),
        // The member `IpPermission$UserIdGroupPairs` is named `Groups` on this wire
        // (`smithy_query(query="shape",shape="IpPermission")`: its `ec2QueryName`).
        Source::Group => params.push((
            "IpPermissions.1.Groups.1.GroupId".to_string(),
            estate.security_group.clone(),
        )),
    }
    let borrowed: Vec<(&str, &str)> = params
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    estate.emulator.ec2(form.case, action, &borrowed).await;
}

/// Ask the endpoint's address for the zone's own record from the guest, over `protocol`, and
/// assert the query was answered or came back with nothing at all.
async fn probe(estate: &Estate, case: &str, protocol: &str, admitted: bool) {
    let server = ENDPOINT_IPS[0];
    // `dig` carries a query on a datagram unless `+tcp` asks it to open a connection (dig(1)).
    let script = if protocol == TCP {
        format!("dig +short +tcp @{server} app.{ZONE} A")
    } else {
        format!("dig +short @{server} app.{ZONE} A")
    };
    let case = format!("{case}, asked over {protocol}");
    let (written, code) = output(estate, &case, &script).await;
    if admitted {
        assert_eq!(
            written,
            format!("{RECORD_ADDRESS}\n"),
            "case {case:?}: expected the zone's own record {RECORD_ADDRESS}, got {written:?}"
        );
        assert_eq!(code, 0, "case {case:?}: expected exit 0, got {code}");
    } else {
        assert!(
            written.contains(NO_SERVERS_LINE) && !written.contains(RECORD_ADDRESS),
            "case {case:?}: expected {NO_SERVERS_LINE:?} and no answer at all, got {written:?}"
        );
        assert_eq!(
            code, NO_SERVERS_REACHED,
            "case {case:?}: expected exit {NO_SERVERS_REACHED}, got {code}"
        );
    }
}

/// RULE: the node the launch registers is reached by a client that only looks again, and the
/// query its guest then sends to the endpoint's address is delivered exactly where one rule of
/// the endpoint's group names that query's protocol, its port and its sender together — whatever
/// FORM that rule is written in.
#[tokio::test]
async fn one_rule_covering_the_query_admits_it_to_the_endpoints_address() {
    let case = "the rule forms of the endpoint's gate";
    // Brought forward through the store, like every suite about WHAT the DNS answers: the spans
    // themselves are `polled_node_resolver_endpoint_dns`'s and `ec2_managed_node_registration`'s
    // tables.
    let estate: Estate = estate(case, true).await;
    // The observation point of the whole story: the launched instance is a managed node this
    // service reports, which is what makes an in-guest query possible at all.
    online(&estate.emulator, case, &estate.instance).await;

    // The address the querying machine sends from, as Amazon EC2 reports it — the sender every
    // row's rule either names or does not.
    let described = estate
        .emulator
        .ec2(
            case,
            "DescribeInstances",
            &[("InstanceId.1", estate.instance.as_str())],
        )
        .await;
    let sender = Emulator::answered(&described, "privateIpAddress").unwrap_or_else(|| {
        panic!("case {case:?}: Amazon EC2 must report the node's private address: {described}")
    });
    // The range that holds exactly that one address.
    let sender_alone = format!("{sender}/32");

    // The estate admits DNS on both protocols from the whole VPC; every row below states the
    // whole of what the group admits, so those two rules go first.
    for protocol in [UDP, TCP] {
        revoke(&estate.emulator, case, &estate.security_group, protocol).await;
    }
    // With no rule left, nothing is admitted on either protocol — which is also what makes each
    // row's own rule the only grant in force when it runs.
    probe(&estate, "no rule at all", UDP, false).await;
    probe(&estate, "no rule at all", TCP, false).await;

    let forms = [
        Form {
            case: "a datagram rule whose range covers the DNS port",
            protocol: UDP,
            ports: Some((1, 1024)),
            source: Source::Range(sender_alone.clone()),
            admits_udp: true,
            admits_tcp: false,
        },
        Form {
            case: "a datagram rule whose range lies beside the DNS port",
            protocol: UDP,
            ports: Some((54, 60)),
            source: Source::Range(sender_alone.clone()),
            admits_udp: false,
            admits_tcp: false,
        },
        Form {
            case: "a rule on every protocol, which states no port range",
            protocol: ALL_PROTOCOLS,
            ports: None,
            source: Source::Range(sender_alone.clone()),
            admits_udp: true,
            admits_tcp: true,
        },
        Form {
            case: "a connection rule naming the DNS port exactly",
            protocol: TCP,
            ports: Some((53, 53)),
            source: Source::Range(sender_alone.clone()),
            admits_udp: false,
            admits_tcp: true,
        },
        Form {
            case: "a datagram rule sourced from the sender's own security group",
            protocol: UDP,
            ports: Some((53, 53)),
            source: Source::Group,
            admits_udp: true,
            admits_tcp: false,
        },
        Form {
            case: "a datagram rule whose range holds no machine of this VPC",
            protocol: UDP,
            ports: Some((53, 53)),
            source: Source::Range(RANGE_HOLDING_NO_SENDER.to_string()),
            admits_udp: false,
            admits_tcp: false,
        },
    ];
    for form in &forms {
        rule(&estate, form, "AuthorizeSecurityGroupIngress").await;
        probe(&estate, form.case, UDP, form.admits_udp).await;
        probe(&estate, form.case, TCP, form.admits_tcp).await;
        // Taken away again, so the next row's rule is the only grant the group holds.
        rule(&estate, form, "RevokeSecurityGroupIngress").await;
    }
}
