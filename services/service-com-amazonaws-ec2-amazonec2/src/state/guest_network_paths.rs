// SPDX-License-Identifier: CC0-1.0

//! Whether a program inside one instance's guest can OPEN A CONNECTION to an address of the
//! account's own network, and what decides it.
//!
//! # Why a guest needs this
//!
//! "Can this machine reach that one on that port" is the question every program that probes a
//! deployment asks, and the answer is never a property of one machine: it is what the network
//! BETWEEN them does with the packets. Three things decide it, and a client can observe the
//! decision only from inside the machine that made the attempt:
//!
//! * the security groups on the two interfaces — the one the packet leaves and the one it
//!   arrives at — which this crate decides in one place
//!   ([`super::security_group_admission`]);
//! * the FIREWALL ENDPOINT the route to that address names, where the VPC's route tables send
//!   the traffic through one: "you use this to identify the firewall endpoint in the VPC route
//!   tables, when you redirect traffic to it"
//!   (`com.amazonaws.networkfirewall#Attachment$EndpointId`), so a packet that follows such a
//!   route crosses the firewall and what the firewall's own policy says about it decides
//!   whether it goes on. That decision belongs to the service that owns firewalls and is read
//!   out of the shared register of endpoint verdicts
//!   ([`::service_common::firewall_endpoint_packets`]) — this crate holds no copy of anybody's
//!   rules;
//! * and what is LISTENING at the address: a connection to a port no server of that machine is
//!   listening on is refused by the machine itself ([`super::guest_services`]), which is a
//!   different answer from a packet nothing carried.
//!
//! The three are independent, and a program that cannot tell them apart cannot tell a firewall
//! that is filtering from one that is inert — which is exactly what a probe of a firewall
//! deployment is written to find out.
//!
//! # What is real here
//!
//! Every answer comes off this store: the instance the address belongs to, the ports its own
//! guest is listening on, the security groups the two launches named, the route the subnet's
//! own route table holds for the address, and the firewall verdict the owning service computes
//! over ITS records. Nothing opens a socket, resolves a name or reaches the host, and no
//! address outside this account's own network is reachable at all — a connection to one is a
//! connection this emulator carries nothing for.
//!
//! The view a program is given ([`GuestNetworkView`]) is read out of the store BEFORE that
//! program runs, for the same reason the machine's devices are ([`super::guest_console`]): the
//! program is performed with the store's own guard held, so what it may ask about has to be in
//! hand already. It holds the instances that are up, the groups on their interfaces and the
//! endpoints on the path between them — bounded by what the store holds — and nothing it
//! answers is invented: an address no instance of the account has resolves to nothing.
//!
//! LOCK ORDER: the firewall verdict is asked through the register, which takes the OWNING
//! service's store. This crate's own store guard is held while a guest's program runs, so the
//! order is always this store and then the firewall service's — never the other way round,
//! which is why the firewall service asks about this crate's resources with no guard of its own
//! held.

use ::std::collections::BTreeMap;
use ::std::sync::Arc;

use ::service_common::firewall_endpoint_packets::{
    EndpointPacketFilters, InspectedPacket, PacketVerdict,
};
use ::service_common::posix_shell_volume::StreamSink;

use super::security_group_admission::{group_admits_ingress, group_admits_outbound};
use super::{ComAmazonawsEc2Amazonec2State, InstanceStateName};
use crate::ops::types::SecurityGroup;

/// The protocol a connection a program opens carries, as a rule names it.
pub const CONNECTION_PROTOCOL: &str = "tcp";

/// The port a connection comes FROM, as the one offered to a firewall's criteria states it: a
/// client's own port is one the kernel picks out of the ephemeral range, and nothing of this
/// emulator's state decides which. It is in that range (the IANA dynamic range starts at
/// 49152), so a rule naming a SOURCE port range matches a connection the way it matches a
/// client's.
const EPHEMERAL_SOURCE_PORT: u16 = 49_152;

/// The id prefix a VPC endpoint carries, which is what makes a route's gateway target an
/// endpoint rather than a gateway (`com.amazonaws.ec2#CreateRouteRequest$VpcEndpointId` is
/// reported on the route as its `GatewayId`).
const VPC_ENDPOINT_ID_PREFIX: &str = "vpce-";

/// What one attempt to open a connection from inside a guest came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestConnection {
    /// The connection was made: something at that address is listening on that port and
    /// everything between the two admitted the packets.
    Opened,
    /// The address is there and nothing is listening on that port, so the machine itself
    /// refused the connection.
    Refused,
    /// Something between the two dropped the packets — a security group that admits none of
    /// them, or a firewall endpoint on the route whose policy blocks them — so nothing came
    /// back at all.
    Dropped,
    /// Nothing of this account's own network has that address, so this emulator carries no
    /// packet to it.
    Unreachable,
}

impl GuestConnection {
    /// Whether the connection was made, which is what a probe branches on.
    #[must_use]
    pub fn is_opened(self) -> bool {
        self == Self::Opened
    }
}

/// One machine of the account as a connection from another one reaches it.
#[derive(Debug, Clone)]
struct ReachableHost {
    /// The addresses its own interfaces answer at.
    addresses: Vec<String>,
    /// The ports its guest is listening on ([`super::guest_services`]).
    listening: Vec<i32>,
    /// Whether what it is listening on is KNOWN at all
    /// ([`ComAmazonawsEc2Amazonec2State::instance_guest_listening_is_known`]): a machine whose
    /// own program asked for a command this emulator performs nothing of may be listening on a
    /// port no record of it names, so no port of it is reported closed.
    listening_is_known: bool,
    /// The security groups on its interface, as this store holds them.
    groups: Vec<SecurityGroup>,
    /// The firewall endpoints a packet between this host and the machine the view belongs to
    /// CROSSES: the endpoint the route to each other's address names, where a route table
    /// sends the traffic through one.
    endpoints_on_path: Vec<String>,
}

/// What the guest of ONE machine can reach over the account's own network, read out of this
/// store before that machine's program runs.
#[derive(Debug, Clone, Default)]
pub struct GuestNetworkView {
    /// The address the machine's own interface sends from, and the empty string for a view of
    /// no machine at all.
    source_address: String,
    /// The ids of the security groups on that interface, which a rule naming another security
    /// group as its source matches on.
    source_group_ids: Vec<String>,
    /// Those groups as this store holds them, which is what decides whether a packet LEAVES.
    source_groups: Vec<SecurityGroup>,
    /// The ports the machine's own guest is listening on, for a connection it opens to itself.
    own_listening: Vec<i32>,
    /// Every other machine of the account that is up, by the addresses it answers at.
    hosts: Vec<ReachableHost>,
    /// The register the firewall verdict of an endpoint on the path is read out of
    /// ([`::service_common::firewall_endpoint_packets`]), and `None` on an engine that vends
    /// none — where no endpoint decides anything.
    filters: Option<EndpointPacketFilters>,
}

impl GuestNetworkView {
    /// What an attempt to open a connection to `port` at `host` from this machine comes to.
    ///
    /// The decisions are taken in the order the packet meets them: the groups on the interface
    /// it leaves, then the firewall endpoints the route sends it through, then the groups on
    /// the interface it arrives at, and last what is listening there.
    #[must_use]
    pub fn connect(&self, host: &str, port: u16) -> GuestConnection {
        let host = host.trim();
        if self.source_address.is_empty() {
            return GuestConnection::Unreachable;
        }
        // A connection to one of the machine's OWN addresses never leaves it, so no filter and
        // no route decides it: what answers is whatever of this guest is listening there.
        if is_own_address(host) || host == self.source_address {
            return listening_answer(&self.own_listening, true, port);
        }
        let Some(reached) = self
            .hosts
            .iter()
            .find(|reached| reached.addresses.iter().any(|address| address == host))
        else {
            return GuestConnection::Unreachable;
        };
        if !self
            .source_groups
            .iter()
            .any(|group| group_admits_outbound(group, CONNECTION_PROTOCOL, port))
        {
            return GuestConnection::Dropped;
        }
        let packet = InspectedPacket {
            protocol: CONNECTION_PROTOCOL.to_string(),
            source: self.source_address.clone(),
            source_port: EPHEMERAL_SOURCE_PORT,
            destination: host.to_string(),
            destination_port: port,
        };
        if let Some(filters) = self.filters.as_ref() {
            for endpoint_id in &reached.endpoints_on_path {
                if filters.verdict(endpoint_id, &packet) == Some(PacketVerdict::Drop) {
                    return GuestConnection::Dropped;
                }
            }
        }
        if !reached.groups.iter().any(|group| {
            group_admits_ingress(
                group,
                CONNECTION_PROTOCOL,
                port,
                &self.source_address,
                &self.source_group_ids,
            )
        }) {
            return GuestConnection::Dropped;
        }
        listening_answer(&reached.listening, reached.listening_is_known, port)
    }
}

/// What a machine answers a connection to `port` with, given the ports it is `listening` on.
///
/// A machine listening there accepts the connection; one that is not refuses it. Where what the
/// machine is listening on is not known at all (`listening_is_known` is `false`), no port of it
/// is reported closed: such a guest may be listening on a port no record of it names, so the
/// attempt is answered as one this emulator carries nothing for rather than as a refusal the
/// machine never made.
fn listening_answer(listening: &[i32], listening_is_known: bool, port: u16) -> GuestConnection {
    if listening.iter().any(|open| *open == i32::from(port)) {
        return GuestConnection::Opened;
    }
    if listening_is_known {
        GuestConnection::Refused
    } else {
        GuestConnection::Unreachable
    }
}

/// Whether `host` is one of the machine's own addresses — the loopback interface it reaches
/// itself through, by address or by the name its own `/etc/hosts` publishes.
fn is_own_address(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host == "localhost" || host == "::1" || host == "0.0.0.0" || host.starts_with("127.")
}

/// What a guest's own network stack does with a CONNECTION its program opens: a redirection to
/// one of the machine's stream addresses
/// ([`::service_common::posix_shell_volume::STREAM_PATH_PREFIX`]) is decided here, so the shell
/// redirection and the connecting program reach the account's network the one way.
impl StreamSink for GuestNetworkView {
    fn connect(&self, host: &str, port: u16) -> bool {
        GuestNetworkView::connect(self, host, port).is_opened()
    }
}

impl ComAmazonawsEc2Amazonec2State {
    /// What the guest of the instance `instance_id` names can reach over the account's own
    /// network, as of now ([`GuestNetworkView`]).
    ///
    /// A READ: nothing of any instance, route table or security group moves. It is taken before
    /// that machine's own program runs, which is what lets the program ask about the network
    /// while this store's guard is held (see the module docs).
    #[must_use]
    pub fn guest_network_view(&self, instance_id: &str) -> GuestNetworkView {
        let Some(source) = self.instances.get(instance_id) else {
            return GuestNetworkView::default();
        };
        let source_group_ids = interface_group_ids(source);
        let source_subnet = source.subnet_id.clone().unwrap_or_default();
        let source_vpc = self.subnet_vpc(&source_subnet).unwrap_or_default();
        let hosts: Vec<ReachableHost> = self
            .instances
            .values()
            .filter(|instance| instance.instance_id != source.instance_id)
            .filter(|instance| {
                instance.state == InstanceStateName::Running && !instance.boots.is_empty()
            })
            .map(|instance| {
                let subnet = instance.subnet_id.clone().unwrap_or_default();
                let vpc = self.subnet_vpc(&subnet).unwrap_or_default();
                let mut addresses = vec![instance.private_ip.clone()];
                addresses.extend(instance.public_ip.clone());
                let endpoints_on_path = self.endpoints_between(
                    (&source_subnet, &source_vpc, &source.private_ip),
                    (&subnet, &vpc, &instance.private_ip),
                );
                ReachableHost {
                    addresses,
                    listening: self.instance_guest_server_ports(&instance.instance_id),
                    listening_is_known: self
                        .instance_guest_listening_is_known(&instance.instance_id),
                    groups: self.interface_groups(instance),
                    endpoints_on_path,
                }
            })
            .collect();
        GuestNetworkView {
            source_address: source.private_ip.clone(),
            source_groups: self.interface_groups(source),
            source_group_ids,
            own_listening: self.instance_guest_server_ports(instance_id),
            hosts,
            filters: self.endpoint_packet_filters.clone(),
        }
    }

    /// The VPC the subnet `subnet_id` is a resource of, as this store holds the subnet.
    ///
    /// The ONE reading of that, so every rule scoped to a VPC — which address space a
    /// resource of the subnet draws from, which hosts a packet may reach — reads the same
    /// answer.
    pub fn subnet_vpc(&self, subnet_id: &str) -> Option<String> {
        self.subnets.get(subnet_id)?.vpc_id.clone()
    }

    /// The security groups on the interface of `instance`, as this store holds them.
    fn interface_groups(&self, instance: &super::InstanceRecord) -> Vec<SecurityGroup> {
        interface_group_ids(instance)
            .iter()
            .filter_map(|group_id| self.security_groups.get(group_id).cloned())
            .collect()
    }

    /// The FIREWALL ENDPOINTS a packet between the two placements crosses: the endpoint the
    /// route each subnet's own route table holds for the other's address names, where that
    /// route's target is a VPC endpoint this store holds.
    ///
    /// Both directions are read, because a firewall is interposed by routing in the direction
    /// the traffic takes: a deployment that sends the workload subnet's traffic to the
    /// endpoint and the target subnet's traffic back through it names the endpoint in two
    /// route tables, and either route is enough for the packets to cross the firewall. The
    /// route is resolved the one way this crate resolves one
    /// ([`ComAmazonawsEc2Amazonec2State::route_to_address`]), so the endpoint a packet crosses
    /// and the route a report of the table shows cannot disagree.
    fn endpoints_between(
        &self,
        from: (&str, &str, &str),
        to: (&str, &str, &str),
    ) -> Vec<String> {
        let (from_subnet, from_vpc, from_address) = from;
        let (to_subnet, to_vpc, to_address) = to;
        let mut crossed: Vec<String> = Vec::new();
        for (subnet, vpc, address) in [
            (from_subnet, from_vpc, to_address),
            (to_subnet, to_vpc, from_address),
        ] {
            let Some((_, route)) = self.route_to_address(subnet, vpc, address) else {
                continue;
            };
            let Some(target) = route.gateway_id.as_deref() else {
                continue;
            };
            if !target.starts_with(VPC_ENDPOINT_ID_PREFIX)
                || !self.vpc_endpoints.contains_key(target)
                || crossed.iter().any(|held| held == target)
            {
                continue;
            }
            crossed.push(target.to_string());
        }
        crossed
    }

    /// Record `filters` as the register this store reads a firewall endpoint's verdict out of,
    /// which the service does when it is mounted on the engine
    /// ([`crate::service::EmulatedService::new`]).
    ///
    /// The register is engine-scoped and this store has no engine of its own, so the handle is
    /// planted here once: a guest's program is performed when the CLOCK brings the machine up,
    /// with no request of its own to reach an engine through.
    pub fn record_endpoint_packet_filters(&mut self, filters: EndpointPacketFilters) {
        self.endpoint_packet_filters = Some(filters);
    }
}

/// Plant the register of firewall-endpoint verdicts of `engine` on this service's own store,
/// which the service does when it is mounted on it
/// ([`ComAmazonawsEc2Amazonec2State::record_endpoint_packet_filters`]).
///
/// An engine that vends no such register, and one this emulator did not build, plants nothing:
/// no endpoint then decides anything about a packet, which is where every connection stood
/// before a firewall existed.
pub fn record_endpoint_packet_filters_of<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let (Some(state), Some(filters)) = (
        super::service_state(engine),
        EndpointPacketFilters::of(engine),
    ) {
        state.lock().record_endpoint_packet_filters(filters);
    }
}

/// The ids of the security groups the launch of `instance` named.
fn interface_group_ids(instance: &super::InstanceRecord) -> Vec<String> {
    instance
        .security_groups
        .iter()
        .filter_map(|(group_id, _)| group_id.clone())
        .collect()
}

/// The programs a guest opens a CONNECTION with, over `view`.
///
/// One program: the one every documented "is that port open" line is written with — "`nc -z`:
/// Only scan for listening daemons, without sending any data to them", the form `nc` reports a
/// port's reachability with. The DATAGRAM form of the same program is the machine's own stack's
/// ([`super::guest_services`]) and is asked before this one, so a send is never read as a
/// connection.
#[must_use]
pub fn network_programs(
    view: &GuestNetworkView,
) -> Box<dyn ::service_common::posix_shell_session::EnvironmentPrograms> {
    Box::new(GuestNetwork { view: view.clone() })
}

/// The names the program that opens a connection is invoked under, the same three names its
/// datagram form is ([`super::guest_services`]).
const CONNECT_PROGRAMS: &[&str] = &["nc", "ncat", "netcat"];

/// The options of that program whose VALUE is the next word, so the address it was given is
/// read off the operands alone.
const CONNECT_VALUE_OPTIONS: &[&str] = &["-w", "-q", "-p", "-s", "-i", "-X", "-x"];

/// The status `nc` exits with when the connection was made, and the one it exits with when it
/// was not: "`nc` will exit with 0 on success, or 1 otherwise" (its own manual).
const CONNECTED: i32 = 0;
const NOT_CONNECTED: i32 = 1;

/// The guest's own network, as one environment of programs.
#[derive(Debug)]
struct GuestNetwork {
    /// What this machine can reach ([`GuestNetworkView`]).
    view: GuestNetworkView,
}

impl GuestNetwork {
    /// What one invocation of the connecting program answers, or `None` for an invocation that
    /// is no connection at all: one naming no address, and one asking this program to LISTEN,
    /// which is a server this emulator starts nothing for.
    fn connected(&self, arguments: &[String]) -> Option<::service_common::posix_shell_session::ProgramStreams> {
        if arguments.iter().any(|word| is_listen_option(word)) {
            return None;
        }
        let mut operands: Vec<&String> = Vec::new();
        let mut words = arguments.iter();
        while let Some(word) = words.next() {
            if word.starts_with('-') {
                if CONNECT_VALUE_OPTIONS.contains(&word.as_str()) {
                    let _ = words.next();
                }
                continue;
            }
            operands.push(word);
        }
        let [host, port] = operands.as_slice() else {
            return None;
        };
        let port: u16 = port.parse().ok()?;
        let reached = self.view.connect(host, port);
        // What the program REPORTS is what it was asked to: a verbose invocation writes the
        // outcome of the attempt on standard error, where this program writes its diagnostics,
        // and a plain one writes nothing at all. Either way the STATUS is the attempt's.
        let verbose = arguments.iter().any(|word| is_verbose_option(word));
        let errors = if verbose {
            vec![connection_diagnostic(reached, host, port)]
        } else {
            Vec::new()
        };
        Some(::service_common::posix_shell_session::ProgramStreams {
            status: if reached.is_opened() {
                CONNECTED
            } else {
                NOT_CONNECTED
            },
            output: Vec::new(),
            errors,
        })
    }
}

/// What a verbose invocation writes for the attempt: the two outcomes `nc` words — a connection
/// it made, and one it could not make — naming the address it was asked for.
fn connection_diagnostic(reached: GuestConnection, host: &str, port: u16) -> String {
    match reached {
        GuestConnection::Opened => {
            format!("Connection to {host} {port} port [tcp/*] succeeded!")
        }
        GuestConnection::Refused => format!("connect to {host} port {port} (tcp) failed: Connection refused"),
        GuestConnection::Dropped | GuestConnection::Unreachable => {
            format!("connect to {host} port {port} (tcp) failed: Connection timed out")
        }
    }
}

/// Whether `word` is the option that makes the program LISTEN rather than connect.
fn is_listen_option(word: &str) -> bool {
    word == "--listen"
        || (word.starts_with('-') && !word.starts_with("--") && word.contains('l'))
}

/// Whether `word` is the option that makes it report the attempt on standard error.
fn is_verbose_option(word: &str) -> bool {
    word == "--verbose"
        || (word.starts_with('-') && !word.starts_with("--") && word.contains('v'))
}

impl ::service_common::posix_shell_session::EnvironmentPrograms for GuestNetwork {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ::service_common::posix_shell_session::ProgramFiles,
    ) -> Option<::service_common::posix_shell_session::ProgramOutcome> {
        if !CONNECT_PROGRAMS.contains(&name) {
            return None;
        }
        self.connected(arguments)
            .map(|streams| ::service_common::posix_shell_session::ProgramOutcome {
                status: streams.status,
                output: streams.output,
            })
    }

    fn run_invocation(
        &self,
        invocation: &::service_common::posix_shell_session::ProgramInvocation<'_>,
        _files: &mut dyn ::service_common::posix_shell_session::ProgramFiles,
    ) -> Option<::service_common::posix_shell_session::ProgramStreams> {
        if !CONNECT_PROGRAMS.contains(&invocation.name) {
            return None;
        }
        self.connected(invocation.arguments)
    }
}

/// The addresses of the hosts a view holds, for a caller that reports what one machine can
/// reach — used by this crate's own tests and by nothing on the request path.
#[must_use]
pub fn reachable_addresses(view: &GuestNetworkView) -> BTreeMap<String, Vec<i32>> {
    view.hosts
        .iter()
        .flat_map(|reached| {
            let listening = reached.listening.clone();
            reached
                .addresses
                .clone()
                .into_iter()
                .map(move |address| (address, listening.clone()))
        })
        .collect()
}

/// A view over nothing, for a caller that performs a program in a guest with no network of its
/// own to ask about ([`Arc`] so a session can hold it).
#[must_use]
pub fn no_network() -> Arc<GuestNetworkView> {
    Arc::new(GuestNetworkView::default())
}
