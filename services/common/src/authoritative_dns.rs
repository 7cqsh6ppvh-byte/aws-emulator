// SPDX-License-Identifier: CC0-1.0

//! The AUTHORITATIVE DNS of this emulator's public hosted zones, as the components that CARRY a
//! query to a zone's own name servers reach it.
//!
//! A public hosted zone is DELEGATED to name servers the control plane publishes
//! (`DelegationSet$NameServers`), and a client that follows that delegation does two things no
//! control-plane call can answer for it: it RESOLVES each published name-server host to an
//! address, and it then asks the server at that address for a name of the zone, reading the
//! answer off the wire. Both belong to the service that owns hosted zones and their record sets,
//! and to no component that carries the query:
//!
//! * WHICH addresses the name servers published for a zone of this emulator answer at — the
//!   addresses this emulator itself serves that zone's DNS at, so a name it published resolves
//!   to a server that really answers for the zone;
//! * WHAT that server answers one DNS message with, which is the zone's own record sets read at
//!   the instant the query is carried.
//!
//! This register is how a component that carries such a query asks for them: the owning service
//! records its authoritative plane when it is mounted on the engine, and whatever carries a
//! query — the datagram a running function sends, the query a command run on an instance makes
//! — reads the reply out of the register instead of holding a copy of the zones. Nothing is
//! duplicated and nothing goes stale: the answer is read off the very stores that service's own
//! operations write.
//!
//! Engine-scoped, like every other store two services on either side of a hand-off share: the
//! record lives in the SAME shared engine as the services' own, so the plane one service
//! registered is the one another consults, and two engines in one process share nothing. An
//! engine with no plane registered — one this emulator did not build, and one no hosted-zone
//! service was mounted on — publishes no name server and answers no query, which is the position
//! every query was in before one existed.
//!
//! LOCK ORDER: this record is taken LAST and released before the plane is asked. The plane itself
//! takes the owning service's stores, and nothing here holds any other lock while it asks, so no
//! carrier of a query holds a store guard across one of these readings.

use std::net::IpAddr;
use std::sync::Arc;

/// The port a name server answers at, which is the port DNS is served at (`domain`, 53).
pub const DNS_PORT: u16 = 53;

/// WHERE the client that carried one query to a name server of this emulator sits, as the
/// component that carried it knows.
///
/// A name server answers some queries by the geographic origin of the query rather than by the
/// name alone, and the origin of a query a resolver really asked is NOT in the message: a
/// resolver states a client subnet in the message only when it has one to state, and otherwise
/// the only thing that knows where the client is, is whatever carried its datagram. A function
/// this emulator runs sits in the Region it was invoked in, so its own carrier is what can say
/// so; a carrier that knows nothing about its client says nothing ([`Querier::nowhere`]), which
/// is the position every query was in before one could.
///
/// Owned rather than borrowed: a query carried on a CONNECTION is answered by a task that
/// outlives the call that opened it ([`AuthoritativeDnsPlane::carry_connection`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Querier {
    /// The Amazon Web Services Region the client sits in, and `None` where the carrier knows of
    /// none.
    region: Option<String>,
}

impl Querier {
    /// A client the carrier knows nothing about, which is what a query carries no origin of.
    #[must_use]
    pub fn nowhere() -> Self {
        Self::default()
    }

    /// A client sitting in `region`, which is a Region name and is empty for none.
    #[must_use]
    pub fn in_region(region: &str) -> Self {
        Self {
            region: (!region.is_empty()).then(|| region.to_string()),
        }
    }

    /// The Region this client sits in, and `None` for one that sits in no Region the carrier
    /// knows.
    #[must_use]
    pub fn region(&self) -> Option<&str> {
        self.region.as_deref()
    }
}

/// The service that owns the authoritative DNS of this emulator's public hosted zones, as the
/// components that carry a query to their name servers reach it.
///
/// One implementation per engine: the service that holds the hosted zones, their delegation sets
/// and their record sets.
pub trait AuthoritativeDns: Send + Sync + 'static {
    /// The addresses the name server published under `name` answers at, and EMPTY for a name
    /// this emulator publishes no name server under — which is a name its own DNS says nothing
    /// about.
    ///
    /// `name` may be spelled with the trailing dot of a fully qualified name and in any case.
    fn name_server_addresses(&self, name: &str) -> Vec<IpAddr>;

    /// Whether a name server of this emulator answers DNS at `server`:`port` at all.
    fn answers_at(&self, server: IpAddr, port: u16) -> bool;

    /// The reply the name server at `server`:`port` answers the DNS message `query` with, and
    /// `None` when nothing comes back: an address and port no name server of this emulator
    /// answers at, and a message that carries no readable query.
    ///
    /// `from` is where the client that carried this query sits ([`Querier`]), which is what a
    /// routing policy that answers by the origin of a query is read against.
    fn reply(&self, server: IpAddr, port: u16, query: &[u8], from: &Querier) -> Option<Vec<u8>>;
}

/// One engine's registered plane.
#[derive(Default)]
struct RegisteredPlane {
    /// The plane the owning service recorded, or `None` until one does.
    plane: Option<Arc<dyn AuthoritativeDns>>,
}

/// Written by hand rather than derived: a plane carries no `Debug`, and what is diagnosable
/// about this record is whether one is registered at all.
impl std::fmt::Debug for RegisteredPlane {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RegisteredPlane")
            .field("registered", &self.plane.is_some())
            .finish()
    }
}

/// A handle on one engine's registered plane.
///
/// Clone-cheap (an `Arc` inside) and `'static`, so a seam that outlives the request that built it
/// — a running function's own — can hold one.
#[derive(Clone)]
pub struct AuthoritativeDnsPlane(::engine::ServiceState<RegisteredPlane>);

/// Written by hand rather than derived, for the reason [`RegisteredPlane`]'s own is.
impl std::fmt::Debug for AuthoritativeDnsPlane {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AuthoritativeDnsPlane")
            .field("registered", &self.0.lock().plane.is_some())
            .finish()
    }
}

impl AuthoritativeDnsPlane {
    /// The record of the SAME shared engine the services' own stores live in, or `None` for an
    /// engine that vends none.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        (engine as &dyn ::std::any::Any)
            .downcast_ref::<::engine::InMemoryEngine>()
            .map(|engine| Self(engine.state::<RegisteredPlane>()))
    }

    /// Record `plane` as this engine's authoritative DNS, replacing whatever was recorded: the
    /// service that owns hosted zones calls this when it is mounted, and mounting it again
    /// records the same reading over the same stores.
    pub fn registering(&self, plane: Arc<dyn AuthoritativeDns>) {
        self.0.lock().plane = Some(plane);
    }

    /// [`AuthoritativeDns::name_server_addresses`] of the registered plane, and EMPTY where none
    /// is registered — then no name server is published anywhere.
    ///
    /// The plane is cloned out of the record first, so its own stores are taken with this
    /// record's guard already released.
    #[must_use]
    pub fn name_server_addresses(&self, name: &str) -> Vec<IpAddr> {
        let Some(plane) = self.0.lock().plane.clone() else {
            return Vec::new();
        };
        plane.name_server_addresses(name)
    }

    /// [`AuthoritativeDns::answers_at`] of the registered plane, and `false` where none is
    /// registered.
    ///
    /// The plane is cloned out of the record first, for the reason
    /// [`Self::name_server_addresses`]'s is.
    #[must_use]
    pub fn answers_at(&self, server: IpAddr, port: u16) -> bool {
        let Some(plane) = self.0.lock().plane.clone() else {
            return false;
        };
        plane.answers_at(server, port)
    }

    /// [`AuthoritativeDns::reply`] of the registered plane, and `None` where none is registered —
    /// then nothing answers DNS at any address.
    ///
    /// The plane is cloned out of the record first, for the reason
    /// [`Self::name_server_addresses`]'s is.
    #[must_use]
    pub fn reply(
        &self,
        server: IpAddr,
        port: u16,
        query: &[u8],
        from: &Querier,
    ) -> Option<Vec<u8>> {
        let plane = self.0.lock().plane.clone()?;
        plane.reply(server, port, query, from)
    }

    /// Answer DNS on `wire` for as long as the client holds it open: the queries a client carries
    /// to `server`:`port` on a CONNECTION it opened instead of in a datagram.
    ///
    /// A name server answers at the same port over either transport, and a client uses the
    /// connection when the answer it wants will not fit in a datagram or simply because its own
    /// stub resolver was told to: "Messages sent over TCP connections use server port 53
    /// (decimal). The message is prefixed with a two byte length field which gives the message
    /// length" (RFC 1035 §4.2.2), one message after another on the one connection. What each
    /// message is answered with is the same reading of the same zones a datagram's is
    /// ([`Self::reply`]) — the transport decides the framing and nothing else.
    ///
    /// The connection is carried until the client closes it, which is the end of file a read here
    /// reports; a message nothing answers at all ends it the same way, because a connection
    /// carries no way to say nothing. Every bound on it belongs to the caller, plus the two-byte
    /// prefix, which cannot frame a message longer than it can count.
    pub async fn carry_connection<S>(
        &self,
        server: IpAddr,
        port: u16,
        from: &Querier,
        wire: &mut S,
    ) where
        S: ::tokio::io::AsyncRead + ::tokio::io::AsyncWrite + Unpin + ?Sized,
    {
        use ::tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        loop {
            let mut prefix = [0_u8; 2];
            if wire.read_exact(&mut prefix).await.is_err() {
                return;
            }
            let mut query = vec![0_u8; usize::from(u16::from_be_bytes(prefix))];
            if !query.is_empty() && wire.read_exact(&mut query).await.is_err() {
                return;
            }
            let Some(answer) = self.reply(server, port, &query, from) else {
                return;
            };
            let Ok(length) = u16::try_from(answer.len()) else {
                return;
            };
            if wire.write_all(&length.to_be_bytes()).await.is_err()
                || wire.write_all(&answer).await.is_err()
                || wire.flush().await.is_err()
            {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    /// A plane that publishes ONE name server at one address and answers every query it is asked
    /// there with the same bytes, for the readings below.
    struct OneNameServer {
        /// The name the server is published under.
        name: &'static str,
        /// The address it answers at.
        address: IpAddr,
    }

    impl AuthoritativeDns for OneNameServer {
        fn name_server_addresses(&self, name: &str) -> Vec<IpAddr> {
            let asked = name.trim().trim_end_matches('.').to_ascii_lowercase();
            if asked == self.name {
                return vec![self.address];
            }
            Vec::new()
        }

        fn answers_at(&self, server: IpAddr, port: u16) -> bool {
            server == self.address && port == DNS_PORT
        }

        fn reply(&self, server: IpAddr, port: u16, query: &[u8], _from: &Querier) -> Option<Vec<u8>> {
            self.answers_at(server, port).then(|| query.to_vec())
        }
    }

    /// RULE: what the register answers is what the owning service recorded, and an engine with no
    /// plane recorded publishes no name server and answers nothing.
    #[test]
    fn only_a_recorded_plane_publishes_a_name_server() {
        let engine = ::engine::InMemoryEngine::new();
        let register = AuthoritativeDnsPlane::of(&engine).expect("the engine vends the record");
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert!(
            register.name_server_addresses("ns-1.awsdns-00.com").is_empty(),
            "an engine with no plane recorded publishes no name server"
        );
        assert!(
            !register.answers_at(address, DNS_PORT),
            "an engine with no plane recorded answers DNS nowhere"
        );
        assert_eq!(
            register.reply(address, DNS_PORT, b"a query", &Querier::nowhere()),
            None,
            "an engine with no plane recorded answers no query"
        );

        register.registering(Arc::new(OneNameServer {
            name: "ns-1.awsdns-00.com",
            address,
        }));

        // (case, the name asked about, the addresses it is published at)
        let rows: &[(&str, &str, &[IpAddr])] = &[
            ("the published name", "ns-1.awsdns-00.com", &[address]),
            ("the same name fully qualified", "ns-1.awsdns-00.com.", &[address]),
            ("the same name in upper case", "NS-1.AWSDNS-00.COM", &[address]),
            ("another name of the same form", "ns-2.awsdns-00.com", &[]),
            ("no name at all", "", &[]),
        ];
        for (case, name, expected) in rows {
            let resolved = register.name_server_addresses(name);
            assert_eq!(
                resolved, *expected,
                "case {case:?}: expected {expected:?}, got {resolved:?}"
            );
        }
        assert!(
            register.answers_at(address, DNS_PORT),
            "the recorded plane answers at the address it published"
        );
        assert!(
            !register.answers_at(address, DNS_PORT + 1),
            "a port no name server answers at is answered by nothing"
        );
        assert_eq!(
            register.reply(address, DNS_PORT, b"a query", &Querier::in_region("us-west-2")),
            Some(b"a query".to_vec()),
            "a query to the published address is answered by the recorded plane"
        );
    }

    /// RULE: a querier states the Region its carrier knows it sits in, and a carrier that knows
    /// of none states none.
    #[test]
    fn a_querier_states_the_region_its_carrier_knows() {
        // (case, what the carrier knows, the Region the querier states)
        let rows: &[(&str, Querier, Option<&str>)] = &[
            ("a carrier that knows nothing", Querier::nowhere(), None),
            ("a carrier that knows of no Region", Querier::in_region(""), None),
            (
                "a carrier whose client sits in a Region",
                Querier::in_region("eu-central-1"),
                Some("eu-central-1"),
            ),
            (
                "a client of another Region",
                Querier::in_region("ap-southeast-2"),
                Some("ap-southeast-2"),
            ),
        ];
        for (case, querier, expected) in rows {
            let stated = querier.region();
            assert_eq!(
                stated, *expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: the record is ENGINE-scoped, so a plane recorded on one engine answers nothing on
    /// another.
    #[test]
    fn a_plane_recorded_on_one_engine_answers_nothing_on_another() {
        let engine = ::engine::InMemoryEngine::new();
        let other = ::engine::InMemoryEngine::new();
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        AuthoritativeDnsPlane::of(&engine)
            .expect("the engine vends the record")
            .registering(Arc::new(OneNameServer {
                name: "ns-1.awsdns-00.com",
                address,
            }));
        let elsewhere = AuthoritativeDnsPlane::of(&other).expect("the other engine vends one too");
        assert!(
            elsewhere
                .name_server_addresses("ns-1.awsdns-00.com")
                .is_empty(),
            "the other engine publishes no name server of its own"
        );
        assert_eq!(
            elsewhere.reply(address, DNS_PORT, b"a query", &Querier::nowhere()),
            None,
            "the other engine answers no query at that address"
        );
    }

    /// RULE: a query carried on a CONNECTION is answered out of the same plane a datagram's is,
    /// framed by the two-byte length prefix, one message after another.
    #[test]
    fn a_connection_carries_each_query_framed_by_its_length() {
        let engine = ::engine::InMemoryEngine::new();
        let register = AuthoritativeDnsPlane::of(&engine).expect("the engine vends the record");
        let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
        register.registering(Arc::new(OneNameServer {
            name: "ns-1.awsdns-00.com",
            address,
        }));
        let runtime = ::tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let answered: Vec<u8> = runtime.block_on(async move {
            use ::tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
            let (mut client, mut served) = ::tokio::io::duplex(4096);
            let serving = ::tokio::spawn(async move {
                register
                    .carry_connection(address, DNS_PORT, &Querier::nowhere(), &mut served)
                    .await;
            });
            for query in [b"first".as_slice(), b"second-query".as_slice()] {
                let length = u16::try_from(query.len()).expect("a short query");
                client
                    .write_all(&length.to_be_bytes())
                    .await
                    .expect("the prefix is written");
                client.write_all(query).await.expect("the query is written");
            }
            let mut read = Vec::new();
            let mut taken = vec![0_u8; 64];
            while read.len() < 2 + 5 + 2 + 12 {
                let got = client.read(&mut taken).await.expect("the reply is read");
                if got == 0 {
                    break;
                }
                read.extend_from_slice(&taken[..got]);
            }
            drop(client);
            let _ = serving.await;
            read
        });
        assert_eq!(
            answered,
            [b"\x00\x05first".as_slice(), b"\x00\x0csecond-query".as_slice()].concat(),
            "each query is answered in turn, framed by its own length, got {answered:?}"
        );
    }
}
