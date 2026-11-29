// SPDX-License-Identifier: CC0-1.0

//! The endpoints `DiscoverPollEndpoint` ANNOUNCES to the Amazon ECS container agent: where it
//! polls for the work assigned to its container instance, where it submits that instance's
//! telemetry, and where it polls for Service Connect configuration.
//!
//! All three are addresses the AGENT DIALS afterwards — `DiscoverPollEndpoint` "[r]eturns an
//! endpoint for the Amazon ECS agent to poll", `endpoint` is "[t]he endpoint for the Amazon ECS
//! agent to poll", `telemetryEndpoint` "[t]he telemetry endpoint for the Amazon ECS agent" and
//! `serviceConnectEndpoint` "[t]he endpoint for the Amazon ECS agent to poll for Service Connect
//! configuration". So each has to be an address THIS emulator answers on: a host of the real
//! service's own endpoint family resolves to nothing on the machine this emulator runs on or,
//! worse, to genuine AWS infrastructure, and an agent handed one leaves the emulated environment
//! carrying the credentials it holds. That part of the value is RELATIONAL — whatever address
//! this emulator is reached at is the address it announces — so the authority comes from
//! [`::smithy_server_runtime::OperationContext::endpoint`], "the base URL a later request
//! addresses… Callers send normally signed requests to it", rather than from a per-Region host
//! template. The Region a request was signed for does not enter it: one process answers on one
//! address, whichever Region a caller signs for.
//!
//! The three members are three DISTINCT PLANES, and the response says so by announcing a
//! distinct address per plane: an agent keys the connection, the state and the metrics of each
//! channel by the address it discovered it at, so two planes announced at one address are one
//! channel to it, and a client that tells agent communication from telemetry cannot. Amazon ECS
//! separates them by HOST, the per-deployment part of a value and never a requirement of the
//! contract; this emulator answers on ONE authority, so each plane is announced as its own BASE
//! ADDRESS UNDER that authority — the plane's own path prefix ([`AgentPlane::path_segment`]) —
//! which keeps every announced address one this deployment is reached at while making the three
//! of them three addresses rather than one.
//!
//! Each announced value is a BASE: the agent appends the request path of the plane it is
//! dialling to the value it was handed, so what it dials lands under that plane's own prefix on
//! this deployment and never under another plane's.
//!
//! The model constrains none of the three (plain `String` members, no length or pattern), so the
//! exact spelling of a base is recorded behaviour, and it is not the same for all three: the two
//! agent-channel members are announced as base URLs ending in the root `/` and the Service
//! Connect configuration member as a bare base, with no trailing path separator.

/// One PLANE `DiscoverPollEndpoint` announces an address for — one member of
/// `DiscoverPollEndpointResponse`, and one channel the agent dials afterwards.
///
/// The three are independent channels of the agent protocol, so each is announced at its own
/// address (see this module's header), and which plane a value stands for is what the caller
/// asks this type about rather than something read back out of the value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPlane {
    /// `DiscoverPollEndpointResponse$endpoint`: "The endpoint for the Amazon ECS agent to poll"
    /// — the agent-communication channel the instance's assigned work arrives on.
    AgentCommunication,
    /// `DiscoverPollEndpointResponse$telemetryEndpoint`: "The telemetry endpoint for the Amazon
    /// ECS agent" — where the instance's metrics go, never the channel above.
    Telemetry,
    /// `DiscoverPollEndpointResponse$serviceConnectEndpoint`: "The endpoint for the Amazon ECS
    /// agent to poll for Service Connect configuration".
    ServiceConnect,
}

impl AgentPlane {
    /// The path prefix this plane's base address carries on this deployment's authority: what
    /// makes the three announced addresses three addresses rather than one, in the place a
    /// single-authority deployment has for it.
    ///
    /// Named for the channel, so an agent dialling one and a reader of a captured URL can both
    /// tell which plane the address belongs to.
    const fn path_segment(self) -> &'static str {
        match self {
            Self::AgentCommunication => "agent-communication",
            Self::Telemetry => "agent-telemetry",
            Self::ServiceConnect => "agent-service-connect",
        }
    }

    /// Whether this plane's base is announced ending in the root `/` — the form the two
    /// agent-channel members are recorded in, where the Service Connect configuration member is
    /// recorded as a bare base. Either way the agent resolves its own plane path against it and
    /// reaches this deployment under this plane's prefix.
    const fn announced_with_root_path(self) -> bool {
        !matches!(self, Self::ServiceConnect)
    }

    /// This plane's address on `emulator_endpoint`, the base this emulator is reached at.
    ///
    /// `OperationContext::endpoint` reports that base as `scheme://host[:port]` and nothing else
    /// (`EndpointUrl::parse` admits no path, query or fragment), so the announced URL carries the
    /// scheme and authority this deployment is actually reached at, this plane's own prefix, and
    /// nothing of the request, of the Region it was signed for or of any host written into this
    /// service. Decided by the plane and the base alone, so a repeated call for the same
    /// container instance announces the same address.
    #[must_use]
    pub fn announced_endpoint(self, emulator_endpoint: &str) -> String {
        let base = emulator_endpoint.trim_end_matches('/');
        let segment = self.path_segment();
        let root = if self.announced_with_root_path() {
            "/"
        } else {
            ""
        };
        format!("{base}/{segment}{root}")
    }
}

/// `ClientException$message` for a `containerInstance` this operation cannot resolve to an
/// instance of the cluster it was called for.
///
/// Entirely fixed text, and the agent plane's OWN sentence for the condition: the call comes
/// from the agent on the instance, not from a client holding a reference it can correct, so
/// Amazon ECS states that the resources the call is about could not be located rather than
/// naming the identifier back. The identifier-naming sentence the client-facing operations
/// answer that condition with ([`super::container_instance_not_found_message`]) is theirs:
/// `DeregisterContainerInstance` and `UpdateContainerAgent` are called ABOUT an instance a
/// client named, and this one is called BY it.
pub const AGENT_RESOURCES_NOT_LOCATED_MESSAGE: &str = "Could not locate resources";
