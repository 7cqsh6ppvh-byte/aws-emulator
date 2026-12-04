// SPDX-License-Identifier: CC0-1.0

//! The names a SERVICE's own resources answer at INSIDE a VPC, as the components that carry an
//! in-VPC DNS query reach them.
//!
//! A managed resource placed in a customer VPC — a broker node of a cluster, a node of a
//! replication group — is reached by NAME there: the control plane publishes a per-resource DNS
//! name under one zone the resource set shares, and the DNS of the VPC answers that name with the
//! address the resource holds on its elastic network interface in a client subnet. Which names
//! those are, which addresses they stand for and which VPC they are answered in are the OWNING
//! service's facts and nobody else's: the resource set is that service's records, and the
//! addresses are the ones Amazon EC2 assigned the interfaces it created.
//!
//! This register is how a component that carries an in-VPC query asks for them: the owning
//! service records itself when it is mounted on the engine, and whatever resolves a query — the
//! DNS server of the VPC a running function is attached to, the resolver of a command run on an
//! instance — reads the answer out of the register at the instant the query is carried, off that
//! service's own live store. Nothing is duplicated and nothing goes stale.
//!
//! What a service answers is one of three things, which is what a resolver needs to tell apart:
//!
//! * the ADDRESSES of a name a zone of its own holds, which the resolver answers authoritatively;
//! * that the name is under such a zone and the zone holds NOTHING under it
//!   ([`InVpcNameAnswer::Nonexistent`]) — a resource index the cluster does not have — which is
//!   the name that does not exist a resolver answers with `NXDOMAIN`;
//! * nothing at all (`None`), for a name no zone of that service covers, which this register
//!   decides nothing about: the resolver that asked goes on with its own reading of the name.
//!
//! Two things this register never does, and which hold however many services record themselves
//! in it. It resolves nothing ITSELF — it only hands over what the owning service answered — so
//! a name no service covers reaches no resolver outside this process: an in-VPC resolver of this
//! emulator recurses nowhere, never forwards a query to the DNS of the HOST, and answers a name
//! no zone of it holds as one it could not answer. And every address a service may answer with
//! here is an address of a plane this emulator itself serves: a client inside the VPC opens its
//! connection to it through the register of the planes served in process
//! ([`crate::dialable_data_planes`]), which is a pipe to that plane's own handler rather than a
//! socket, so an answer here leads to the resource's own protocol handler and to nothing outside
//! this process.
//!
//! Engine-scoped, like every other store two services on either side of a hand-off share: the
//! records live in the SAME shared engine as the services' own, so the names one service
//! registered are the ones another resolves, and two engines in one process share nothing. An
//! engine with no service registered answers no resource name anywhere, which is the position
//! every query was in before one existed.
//!
//! LOCK ORDER: this record is taken LAST and released before a registered service is asked. The
//! service itself takes its own store, and nothing here holds any other lock while it asks, so no
//! in-VPC answer path holds a store guard across one of these readings.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::Arc;

/// What one service answers for a name asked inside a VPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InVpcNameAnswer {
    /// The name is held in a zone of that service, and these are the addresses it stands for —
    /// one per resource the name names, in the order the service reports them. Empty is a name
    /// that EXISTS carrying no address, not a name that is absent.
    Addresses(Vec<Ipv4Addr>),
    /// The name is under a zone of that service and the zone holds nothing under it, which is a
    /// name established NOT to exist rather than one nobody could answer for.
    Nonexistent,
}

/// The resource names ONE service answers inside the account's VPCs.
///
/// Implemented over the OWNING service's own store and asked on every question, so a resource
/// set that has grown, moved or been deleted is answered out of what that service holds now.
pub trait VpcResourceNames: Send + Sync + 'static {
    /// What this service answers for `name` asked inside the VPC `vpc_id`, or `None` for a name
    /// no zone of its own covers.
    ///
    /// `name` may be spelled with the trailing dot of a fully qualified name and in any case.
    fn in_vpc_name_answer(&self, vpc_id: &str, name: &str) -> Option<InVpcNameAnswer>;
}

/// One engine's registered services.
#[derive(Default)]
struct RegisteredNames {
    /// The services that answer resource names, by signing name — one entry per service, so
    /// mounting one again replaces its own reading and leaves the others where they are.
    answering: BTreeMap<String, Arc<dyn VpcResourceNames>>,
}

/// Written by hand rather than derived: a registered service carries no `Debug`, and what is
/// diagnosable about this record is which services are in it.
impl std::fmt::Debug for RegisteredNames {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RegisteredNames")
            .field(
                "answering",
                &self.answering.keys().cloned().collect::<Vec<String>>(),
            )
            .finish()
    }
}

/// A handle on one engine's register of in-VPC resource names.
///
/// Clone-cheap (an `Arc` inside) and `'static`, so a seam that outlives the request that built it
/// — a running function's own — can hold one.
#[derive(Clone)]
pub struct VpcResourceNameRegister(::engine::ServiceState<RegisteredNames>);

/// Written by hand rather than derived, for the reason [`RegisteredNames`]' own is.
impl std::fmt::Debug for VpcResourceNameRegister {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VpcResourceNameRegister")
            .field("services", &self.0.lock().answering.len())
            .finish()
    }
}

impl VpcResourceNameRegister {
    /// The record of the SAME shared engine the services' own stores live in, or `None` for an
    /// engine that vends none.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        (engine as &dyn ::std::any::Any)
            .downcast_ref::<::engine::InMemoryEngine>()
            .map(|engine| Self(engine.state::<RegisteredNames>()))
    }

    /// Record `names` as what the service `signing_name` answers for inside this engine's VPCs,
    /// replacing whatever that service recorded: a service calls this when it is mounted, and
    /// mounting it again records the same reading over the same store.
    pub fn registering(&self, signing_name: &str, names: Arc<dyn VpcResourceNames>) {
        self.0
            .lock()
            .answering
            .insert(signing_name.to_string(), names);
    }

    /// What the registered services answer for `name` asked inside `vpc_id`: the answer of the
    /// FIRST of them whose own zones cover the name, and `None` where none does.
    ///
    /// The services are cloned out of the record first, so each one's own store is taken with
    /// this record's guard already released.
    #[must_use]
    pub fn answer(&self, vpc_id: &str, name: &str) -> Option<InVpcNameAnswer> {
        let answering: Vec<Arc<dyn VpcResourceNames>> =
            self.0.lock().answering.values().map(Arc::clone).collect();
        answering
            .into_iter()
            .find_map(|names| names.in_vpc_name_answer(vpc_id, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service answering ONE name of ONE VPC, as a test registers one.
    struct OneName {
        vpc_id: &'static str,
        zone: &'static str,
        address: Ipv4Addr,
    }

    impl VpcResourceNames for OneName {
        fn in_vpc_name_answer(&self, vpc_id: &str, name: &str) -> Option<InVpcNameAnswer> {
            let asked = name.trim().trim_end_matches('.').to_ascii_lowercase();
            if vpc_id != self.vpc_id || !asked.ends_with(self.zone) {
                return None;
            }
            if asked == self.zone {
                return Some(InVpcNameAnswer::Addresses(vec![self.address]));
            }
            Some(InVpcNameAnswer::Nonexistent)
        }
    }

    /// RULE: a query asked inside a VPC is answered out of the registered services' own live
    /// records — the addresses of a name one of them holds, the name that does not exist for one
    /// under its zone it holds nothing under, and nothing at all for a name no service covers —
    /// and an engine with nothing registered answers nothing for any name.
    #[test]
    fn a_resource_name_is_answered_by_the_service_whose_zone_covers_it() {
        let engine = ::engine::InMemoryEngine::new();
        let register =
            VpcResourceNameRegister::of(&engine).expect("the engine vends the register");
        // Nothing is registered yet, which is where every engine starts.
        assert_eq!(
            register.answer("vpc-1", "db.cluster.internal"),
            None,
            "case \"an engine with nothing registered\": expected no answer"
        );
        register.registering(
            "kafka",
            Arc::new(OneName {
                vpc_id: "vpc-1",
                zone: "cluster.internal",
                address: Ipv4Addr::new(10, 0, 1, 7),
            }),
        );
        // (case, the VPC the query is asked in, the name, the answer)
        let rows: &[(&str, &str, &str, Option<InVpcNameAnswer>)] = &[
            (
                "a name the service's zone holds",
                "vpc-1",
                "cluster.internal",
                Some(InVpcNameAnswer::Addresses(vec![Ipv4Addr::new(
                    10, 0, 1, 7,
                )])),
            ),
            (
                "the same name fully qualified and in upper case",
                "vpc-1",
                "CLUSTER.INTERNAL.",
                Some(InVpcNameAnswer::Addresses(vec![Ipv4Addr::new(
                    10, 0, 1, 7,
                )])),
            ),
            (
                "a name under that zone it holds nothing under",
                "vpc-1",
                "b-9.cluster.internal",
                Some(InVpcNameAnswer::Nonexistent),
            ),
            (
                "a name no zone of the service covers",
                "vpc-1",
                "db.example.com",
                None,
            ),
            (
                "the same name asked in another VPC",
                "vpc-2",
                "cluster.internal",
                None,
            ),
        ];
        for (case, vpc_id, name, expected) in rows {
            let answered = register.answer(vpc_id, name);
            assert_eq!(
                answered, *expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: the register is engine-scoped, so what one engine's services answer is invisible to
    /// another engine in the same process.
    #[test]
    fn two_engines_in_one_process_share_no_resource_name() {
        let engine = ::engine::InMemoryEngine::new();
        let elsewhere = ::engine::InMemoryEngine::new();
        VpcResourceNameRegister::of(&engine)
            .expect("the engine vends the register")
            .registering(
                "kafka",
                Arc::new(OneName {
                    vpc_id: "vpc-1",
                    zone: "cluster.internal",
                    address: Ipv4Addr::new(10, 0, 1, 7),
                }),
            );
        let other = VpcResourceNameRegister::of(&elsewhere).expect("it vends one too");
        assert_eq!(
            other.answer("vpc-1", "cluster.internal"),
            None,
            "case \"another engine\": expected a register of its own, holding nothing"
        );
    }
}
