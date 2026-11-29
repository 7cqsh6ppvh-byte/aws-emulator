// SPDX-License-Identifier: CC0-1.0

//! The endpoints `DiscoverPollEndpoint` ANNOUNCES to the Amazon ECS container agent: where it
//! polls for the work assigned to its container instance, where it submits that instance's
//! telemetry, and where it polls for Service Connect configuration.
//!
//! All three are addresses the AGENT DIALS afterwards — `DiscoverPollEndpoint` "[r]eturns an
//! endpoint for the Amazon ECS agent to poll for updates", `endpoint` is "[t]he endpoint for
//! the Amazon ECS agent to poll", `telemetryEndpoint` "[t]he telemetry endpoint for the Amazon
//! ECS agent" and `serviceConnectEndpoint` "[t]he endpoint for the Amazon ECS agent to poll for
//! Service Connect configuration". So each has to be an address THIS emulator answers on: a
//! host of the real service's own endpoint family resolves to nothing on the machine this
//! emulator runs on or, worse, to genuine AWS infrastructure, and an agent handed one leaves the
//! emulated environment carrying the credentials it holds.
//!
//! The requirement is therefore RELATIONAL — whatever address this emulator is reached at is the
//! address it announces — so the value comes from
//! [`::smithy_server_runtime::OperationContext::endpoint`], "the base URL a later request
//! addresses… Callers send normally signed requests to it", rather than from a per-Region host
//! template. The Region a request was signed for does not enter it: one process answers on one
//! address, whichever Region a caller signs for, and this emulator serves every Region's Amazon
//! ECS surface there — including the agent's own calls.
//!
//! Each announced member is a BASE address: the scheme and authority the agent resolves its OWN
//! request path against, and no path segment of this service's own. That is the form the agent
//! consumes — it appends the path of the plane it is dialling (agent communication, telemetry,
//! the Service Connect configuration poll) to the value it was handed — so a segment baked into
//! a member would reappear in every URL the agent derives from it and address something neither
//! side intends. Amazon ECS distinguishes the three planes by HOST, the part of the value that is
//! per-deployment and never a requirement; this emulator answers on one address, so it announces
//! that address, and which plane a member stands for is carried by the MEMBER the agent read it
//! from, not by a path.
//!
//! The model constrains none of the three (plain `String` members, no length or pattern), so the
//! exact spelling of the base is recorded behaviour, and it is not the same for all three: the
//! two agent-channel members are announced as base URLs ending in the root `/`
//! ([`agent_announced_endpoint`]) and the Service Connect configuration member as the bare
//! scheme-and-authority base, with no path part at all ([`agent_service_connect_endpoint`]).

/// "The endpoint for the Amazon ECS agent to poll" and "[t]he telemetry endpoint for the Amazon
/// ECS agent", on the address this emulator is reached at: the base URL this emulator is served
/// at, in the form those two members are recorded in — scheme and authority with the root `/`
/// an agent resolves its own plane path against, and no path of our own.
///
/// `OperationContext::endpoint` reports that base as `scheme://host[:port]` and nothing else
/// (`EndpointUrl::parse` admits no path, query or fragment), so the announced URL carries the
/// scheme and authority this deployment is actually reached at and nothing is parsed out of it.
pub fn agent_announced_endpoint(emulator_endpoint: &str) -> String {
    format!("{}/", emulator_endpoint.trim_end_matches('/'))
}

/// "The endpoint for the Amazon ECS agent to poll for Service Connect configuration", on that
/// same address: the BARE base — scheme and authority with no path part at all, which is the form
/// this member is recorded in, rather than the root-path base URL the two agent-channel members
/// above carry. The agent appends the Service Connect configuration path it polls to it, so the
/// address it reaches is this deployment either way.
pub fn agent_service_connect_endpoint(emulator_endpoint: &str) -> String {
    emulator_endpoint.trim_end_matches('/').to_string()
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
