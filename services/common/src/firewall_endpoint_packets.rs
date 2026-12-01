// SPDX-License-Identifier: CC0-1.0

//! What a FIREWALL ENDPOINT decides about a packet routed through it, as the components that
//! CARRY that packet reach it.
//!
//! A network firewall is interposed by ROUTING: a route table of the VPC names the firewall's
//! endpoint as the target for a destination, and every packet that follows that route crosses
//! the endpoint before it reaches the destination. What the endpoint then does with the packet
//! — let it through, or block it — follows from the policy attached to the firewall and the
//! rule groups that policy references, and those are the records of ONE service: the one that
//! owns firewalls. So the decision is made there, over that service's own live records.
//!
//! This register is how a component that moves a packet between two addresses of an account
//! asks for it: the owning service records its filter when it is mounted on the engine, and
//! whatever carries a packet — a program inside one instance's guest opening a connection to
//! another instance — reads the decision out of the register instead of holding a copy of the
//! rules. Nothing is duplicated and nothing goes stale: a decision is read at the instant the
//! connection is attempted, off the very store the firewall's own operations write.
//!
//! Engine-scoped, like every other store two services on either side of a hand-off share: the
//! record lives in the SAME shared engine as the services' own, so the filter one service
//! registered is the one another consults, and two engines in one process share nothing. An
//! engine with no filter registered — one this emulator did not build, and one no firewall
//! service was mounted on — decides nothing about any endpoint, which is the position every
//! packet was in before a firewall existed.
//!
//! LOCK ORDER: this record is taken LAST and released before the filter is called. The filter
//! itself takes the owning service's stores, so a caller must ask with no guard of ITS own
//! store held either, exactly as the sibling register of in-VPC DNS decisions asks
//! ([`crate::vpc_dns_firewall`]).

use std::sync::Arc;

/// What a firewall endpoint decides about one packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketVerdict {
    /// The packet goes on to its destination.
    Pass,
    /// The packet is blocked and never reaches its destination, so the sender sees nothing
    /// come back.
    Drop,
}

/// ONE packet offered to an endpoint, as its five-tuple — the whole of what a firewall's
/// header criteria are stated over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectedPacket {
    /// The IANA keyword of the protocol the packet carries, lower case (`tcp`, `udp`).
    pub protocol: String,
    /// The address the packet comes from.
    pub source: String,
    /// The port it comes from.
    pub source_port: u16,
    /// The address it is going to.
    pub destination: String,
    /// The port it is going to.
    pub destination_port: u16,
}

/// The service that owns firewalls, as the components carrying a packet reach it.
///
/// One implementation per engine: the service that holds the firewalls, their policies and
/// their rule groups.
pub trait EndpointPacketFilter: Send + Sync + 'static {
    /// What the firewall whose endpoint `endpoint_id` names decides about `packet` — `None`
    /// when that id is no endpoint of a firewall this service holds, or when the firewall it
    /// belongs to is not filtering yet, which decides nothing at all about the packet.
    fn verdict(&self, endpoint_id: &str, packet: &InspectedPacket) -> Option<PacketVerdict>;
}

/// One engine's registered filter.
#[derive(Default)]
struct RegisteredFilter {
    /// The filter the owning service recorded, or `None` until one does.
    filter: Option<Arc<dyn EndpointPacketFilter>>,
}

/// Written by hand rather than derived: a filter carries no `Debug`, and what is diagnosable
/// about this record is whether one is registered at all.
impl std::fmt::Debug for RegisteredFilter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RegisteredFilter")
            .field("registered", &self.filter.is_some())
            .finish()
    }
}

/// A handle on one engine's registered filter.
///
/// Clone-cheap (an `Arc` inside) and `'static`, so a service that has to ask about a packet
/// long after the request that built the handle — a guest's own program, performed when the
/// clock brings the machine up — can keep one.
#[derive(Clone)]
pub struct EndpointPacketFilters(::engine::ServiceState<RegisteredFilter>);

/// Written by hand rather than derived, for the reason [`RegisteredFilter`]'s own is.
impl std::fmt::Debug for EndpointPacketFilters {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EndpointPacketFilters")
            .field("registered", &self.0.lock().filter.is_some())
            .finish()
    }
}

impl EndpointPacketFilters {
    /// The record of the SAME shared engine the services' own stores live in, or `None` for an
    /// engine that vends none.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        (engine as &dyn ::std::any::Any)
            .downcast_ref::<::engine::InMemoryEngine>()
            .map(|engine| Self(engine.state::<RegisteredFilter>()))
    }

    /// Record `filter` as what decides the packets crossing this engine's firewall endpoints,
    /// replacing whatever was recorded: the service that owns firewalls calls this when it is
    /// mounted, and mounting it again records the same decision over the same stores.
    pub fn registering(&self, filter: Arc<dyn EndpointPacketFilter>) {
        self.0.lock().filter = Some(filter);
    }

    /// What the registered filter decides about `packet` crossing the endpoint `endpoint_id`,
    /// and `None` where nothing decides it.
    ///
    /// The filter is cloned out of the record first, so its own stores are taken with this
    /// record's guard already released (see this module's header).
    #[must_use]
    pub fn verdict(&self, endpoint_id: &str, packet: &InspectedPacket) -> Option<PacketVerdict> {
        let filter = self.0.lock().filter.clone()?;
        filter.verdict(endpoint_id, packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A filter that blocks one port at one endpoint, for the rows below.
    struct OnePort {
        /// The endpoint it filters.
        endpoint_id: &'static str,
        /// The destination port it blocks there.
        port: u16,
    }

    impl EndpointPacketFilter for OnePort {
        fn verdict(&self, endpoint_id: &str, packet: &InspectedPacket) -> Option<PacketVerdict> {
            if endpoint_id != self.endpoint_id {
                return None;
            }
            Some(if packet.destination_port == self.port {
                PacketVerdict::Drop
            } else {
                PacketVerdict::Pass
            })
        }
    }

    /// One packet of the rows below.
    fn packet(destination_port: u16) -> InspectedPacket {
        InspectedPacket {
            protocol: "tcp".to_string(),
            source: "10.0.1.10".to_string(),
            source_port: 40_000,
            destination: "10.0.2.10".to_string(),
            destination_port,
        }
    }

    /// RULE: a packet is decided by the filter the owning service registered on the SAME
    /// engine, and an engine with none registered decides nothing.
    #[test]
    fn the_registered_filter_decides_the_packets_of_its_own_engine() {
        let engine = ::engine::InMemoryEngine::new();
        let other = ::engine::InMemoryEngine::new();
        let filters = EndpointPacketFilters::of(&engine).expect("the engine vends the record");
        assert_eq!(
            filters.verdict("vpce-0123456789abcdef0", &packet(8080)),
            None,
            "case \"nothing registered\": expected no verdict, got one"
        );
        filters.registering(Arc::new(OnePort {
            endpoint_id: "vpce-0123456789abcdef0",
            port: 8080,
        }));
        // (the case, the endpoint the packet crosses, its destination port, the verdict)
        let rows: &[(&str, &str, u16, Option<PacketVerdict>)] = &[
            (
                "the port the filter blocks at the endpoint it filters",
                "vpce-0123456789abcdef0",
                8080,
                Some(PacketVerdict::Drop),
            ),
            (
                "another port at that endpoint",
                "vpce-0123456789abcdef0",
                8081,
                Some(PacketVerdict::Pass),
            ),
            (
                "the blocked port at an endpoint the filter does not hold",
                "vpce-00000000000000000",
                8080,
                None,
            ),
        ];
        for (case, endpoint_id, port, expected) in rows {
            let decided = filters.verdict(endpoint_id, &packet(*port));
            assert_eq!(
                decided, *expected,
                "case {case:?}: expected {expected:?}, got {decided:?}"
            );
        }
        // Another engine shares nothing: its own record holds no filter.
        let elsewhere =
            EndpointPacketFilters::of(&other).expect("the other engine vends the record");
        assert_eq!(
            elsewhere.verdict("vpce-0123456789abcdef0", &packet(8080)),
            None,
            "case \"another engine\": expected no verdict, got one"
        );
    }
}
