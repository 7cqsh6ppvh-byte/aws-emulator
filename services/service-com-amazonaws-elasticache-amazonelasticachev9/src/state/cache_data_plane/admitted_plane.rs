// SPDX-License-Identifier: CC0-1.0

//! WHEN the security groups guarding a cache decide a connection: as it is ESTABLISHED.
//!
//! A security group is a filter on the interface a cache node holds in the account's VPC, and
//! "all rules are permissive" — a packet no inbound rule of any group on that interface names is
//! DROPPED at the network layer. So a client no rule admits never completes a connection at all:
//! its connection attempt fails, and not one byte is exchanged. That is the signal a client
//! diagnoses a withdrawn ingress rule by, and it is a different signal from an established
//! session being cut, which is what an engine that died or a node that failed over looks like.
//!
//! This is the gate on the connections whose ESTABLISHMENT this emulator itself owns: the ones an
//! in-process client opens to the address the control plane published
//! ([`::service_common::dialable_data_planes`], the only vantage point a cache placed in a VPC of
//! the account has, since the code this emulator runs there is what reads the endpoint and dials
//! it). Opening one is answered here BEFORE a stream exists, so a client no rule admits is left
//! with a connection attempt that failed rather than with a session that was served and then cut.
//!
//! A connection the CORE accepted on the cache's own socket is past establishment before any
//! handler of this service runs — the accept loop completes the TCP handshake and hands over a
//! byte stream — so that one is dropped by the RESP server itself ([`super::resp_wire`]), which is
//! as early as a handler can refuse it.
//!
//! WHAT is admitted is [`super::node_admission`]'s reading and not this module's: the question
//! here is only WHEN it is asked.

use ::std::net::SocketAddr;
use ::std::pin::Pin;
use ::std::sync::Arc;

use ::emulator_server::ListenerConn;
use ::service_common::dialable_data_planes::DialablePlane;

use super::resp_wire::CacheSocket;

/// What a client is told when no inbound rule of the cache's security groups admits it: the
/// connection is not established.
///
/// The TEXT is this process's own diagnosis of a refused connection, which no AWS client reads —
/// what a client reads is that the attempt failed before any byte was exchanged.
const NOT_ADMITTED: &str = "no inbound rule of the cache's security groups admits this connection";

/// One cache's data plane, with the gate on WHO may open a connection to it in front of it.
struct AdmittedPlane {
    /// The plane itself: the cache's own RESP server, served in process.
    served: Arc<dyn DialablePlane>,
    /// The cache, as the groups guarding it are read against it on every connection.
    socket: CacheSocket,
}

impl DialablePlane for AdmittedPlane {
    fn accepts_connection(&self, encrypted: bool) -> bool {
        self.served.accepts_connection(encrypted)
    }

    fn dial(
        &self,
        from: Option<SocketAddr>,
    ) -> Pin<Box<dyn ::std::future::Future<Output = ::std::io::Result<ListenerConn>> + Send>> {
        if !self.socket.admits(from) {
            return Box::pin(async {
                Err(::std::io::Error::new(
                    ::std::io::ErrorKind::ConnectionRefused,
                    NOT_ADMITTED,
                ))
            });
        }
        self.served.dial(from)
    }
}

/// `served` behind the gate the cache's own security groups are: a connection no inbound rule of
/// them admits is never established.
#[must_use]
pub(super) fn admitting(served: Arc<dyn DialablePlane>, socket: CacheSocket) -> Arc<dyn DialablePlane> {
    Arc::new(AdmittedPlane { served, socket })
}
