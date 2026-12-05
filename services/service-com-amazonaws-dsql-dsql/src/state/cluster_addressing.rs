// SPDX-License-Identifier: CC0-1.0

//! WHERE a cluster's connection endpoints are ANNOUNCED — the value `CreateCluster`
//! publishes and every read of that cluster reports, and the VPC connection endpoint
//! `GetVpcEndpointServiceName` reports beside the endpoint service's name.
//!
//! `Endpoint` is "The connection endpoint for the created cluster"
//! (`smithy_query(query="operation", operation="CreateCluster")`) and `ClusterVpcEndpoint`
//! is "The VPC connection endpoint for the cluster": neither is a label a client reads, but
//! a host it then DIALS to reach that cluster's data plane. So neither may name anything
//! outside this emulator — a name in a zone Amazon Web Services publishes its own endpoints
//! in ([`addressing::AWS_ENDPOINT_DNS_SUFFIXES`]) resolves nowhere near this process or,
//! worse, at genuine infrastructure, so a client handed one leaves the emulated environment
//! carrying the credentials it holds and reaches no cluster at all.
//!
//! What the two members differ in is WHOSE address they are. The cluster's own `endpoint` is
//! the address this process answers its data plane on, so it is the host of the one endpoint
//! it serves its whole surface at ([`addressing::served_endpoint_authority`]) and nothing
//! built around the cluster. A cluster's VPC connection endpoint is the PRIVATE access path
//! to that one cluster, so it is the address the core bound THAT cluster's own PostgreSQL
//! listener on ([`cluster_vpc_endpoint`], read off the plane the store holds beside the
//! cluster record) — the one address a client that takes the member and connects reaches
//! that cluster's engine at. A cluster this emulator holds no open listener for is announced
//! the address its data plane is announced at instead ([`announced_host`]), which is where
//! this process answers.
//!
//! What neither of them is, is a name COMPOSED around the cluster. Amazon Web Services gives
//! each cluster's private access path a name of its own — the cluster's identifier, the
//! endpoint service in front of it and its Region — but such a name resolves only where its
//! zone is answered, and this process answers no zone: a sub-labelled name under the zone
//! RFC 6761 reserves for the loopback interface ([`addressing::LOOPBACK_ZONE`]) is resolved
//! by nothing a client runs, so it carries no connection at all and is therefore no
//! connection endpoint. WHICH cluster an endpoint belongs to is carried by the reply's
//! `serviceName` and by the stored record, never by a host nothing resolves.
//!
//! The member is a HOSTNAME and nothing else — no scheme, no path and no port, which is also
//! all `Endpoint`'s and `ClusterVpcEndpoint`'s `^[a-zA-Z0-9.-]+$` admit
//! ([`is_endpoint_host`]) — so a client dials it on the database's own port, exactly as it
//! does the name Amazon Web Services publishes.
//!
//! What neither carries is the endpoint service's NAME: which endpoint service fronts a
//! cluster is a name and not an address, so it is derived from the cluster's own stored
//! endpoint-service suffix ([`crate::state::vpc_endpoint_service_name`]) rather than from
//! where this process answers.
//!
//! Nothing of a request moves either answer: where this emulator is served and where it
//! bound a cluster's listener are properties of the PROCESS and not of the host a request
//! happened to carry, so the address the create publishes and the address every later read
//! reports cannot drift from one another.

use ::service_common::data_plane_addressing as addressing;

/// The DNS name a cluster's connection endpoints are announced at, for the emulator serving
/// `ctx`: the host of the one endpoint this process answers on, with no port and no path
/// ([`announced_host`]).
///
/// The reading for the address of the cluster's own DATA PLANE — `CreateCluster`'s and
/// `GetCluster`'s `endpoint`, the host a client opens a database session on — so the address
/// the create publishes cannot drift onto one this process does not answer on. A cluster's
/// VPC connection endpoint is the address that cluster's own listener answers at and is read
/// there instead ([`cluster_vpc_endpoint`]).
///
/// What it is read from is the tree's one statement of where this emulator answers
/// ([`::smithy_server_runtime::OperationContext::endpoint`], "the base URL a later request
/// addresses… Callers send normally signed requests to it"), so this service states no
/// second rule for it.
#[must_use]
pub fn cluster_endpoint(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    announced_host(ctx.endpoint().as_str())
}

/// The host a cluster is announced at for an emulator whose own endpoint is `served_base`:
/// the authority that base names ([`addressing::served_endpoint_authority`]) without its
/// port ([`addressing::host_only`]), because the member carries a name a client dials on the
/// database's own port rather than an address carrying one.
///
/// An emulator that is served on no endpoint at all (one embedded in another process, whose
/// base names a host RFC 6761 reserves against resolution), and one reached at an address no
/// client can dial a cluster at ([`is_dialable_host`] — a bracketed IPv6 literal, which no
/// hostname member can carry, or a wildcard address naming no one interface), announce the
/// loopback zone instead ([`addressing::LOOPBACK_ZONE`]) — the interface the core binds its
/// listeners on, and the only name left that leads back here.
#[must_use]
pub fn announced_host(served_base: &str) -> String {
    let served = addressing::served_endpoint_authority(served_base).unwrap_or_default();
    let host = addressing::host_only(&served);
    if is_dialable_host(host) {
        return host.to_string();
    }
    addressing::LOOPBACK_ZONE.to_string()
}

/// Whether `value` is a host `Endpoint`'s `^[a-zA-Z0-9.-]+$` admits
/// (`smithy_query(query="shape", shape="Endpoint")`), which `ClusterVpcEndpoint` — the member
/// `GetVpcEndpointServiceName` reports a cluster's VPC connection endpoint in — declares too.
#[must_use]
pub fn is_endpoint_host(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'))
}

/// The VPC CONNECTION endpoint of one cluster, for the emulator serving `ctx`
/// ([`vpc_endpoint_host`]): `served_plane_host` is the address the core bound that cluster's
/// own data-plane listener on, as the plane the store holds beside the cluster record reports
/// it, and `None` for a cluster this emulator holds no open listener for.
#[must_use]
pub fn cluster_vpc_endpoint(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    served_plane_host: Option<&str>,
) -> String {
    vpc_endpoint_host(ctx.endpoint().as_str(), served_plane_host)
}

/// The VPC CONNECTION endpoint of one cluster: the address the core bound that cluster's own
/// PostgreSQL listener on (`served_plane_host`), or — for a cluster this emulator holds no
/// open listener for — the address an emulator served at `served_base` announces its data
/// plane at ([`announced_host`]).
///
/// `ClusterVpcEndpoint` is "The VPC connection endpoint for the cluster"
/// (`smithy_query(query="doc", shape="GetVpcEndpointServiceNameOutput",
/// member="clusterVpcEndpoint")`): not a label a client reads but the host it then DIALS to
/// reach that cluster over its private access path. So what is announced is the address this
/// emulator actually accepts that cluster's connections at — the interface the core is
/// listening on for it — and never a name composed around the cluster, which nothing a
/// client runs resolves and which therefore reaches no cluster at all.
///
/// A bind address no hostname member can carry (a bracketed IPv6 literal), one naming every
/// interface and so no address to dial (a wildcard bind), and a host in a zone Amazon Web
/// Services publishes its own endpoints at are all no address to announce
/// ([`is_dialable_host`]), so those fall back to the announced host too.
#[must_use]
pub fn vpc_endpoint_host(served_base: &str, served_plane_host: Option<&str>) -> String {
    served_plane_host
        .map(addressing::host_only)
        .filter(|host| is_dialable_host(host))
        .map_or_else(|| announced_host(served_base), str::to_string)
}

/// Whether `host` is an address this emulator can ANNOUNCE for a client to dial: a host
/// `ClusterVpcEndpoint`'s and `Endpoint`'s pattern admits ([`is_endpoint_host`]), naming
/// neither an endpoint of Amazon Web Services' own
/// ([`addressing::addresses_an_aws_endpoint`]) nor every interface at once.
///
/// A wildcard bind (`0.0.0.0`, `::`) is the address of no single interface, so it is the one
/// address literal a listener reports that names nowhere to connect to.
#[must_use]
pub fn is_dialable_host(host: &str) -> bool {
    is_endpoint_host(host)
        && !addressing::addresses_an_aws_endpoint(host)
        && !host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_unspecified())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the announced host is the host this emulator is served at, whatever form its
    /// endpoint takes — never a port, a scheme, a host no hostname member can carry, or a
    /// host Amazon Web Services publishes its own endpoints at.
    ///
    /// The rows span the forms an endpoint base takes: a loopback literal with a port, a
    /// name with another port, a name with no port, a routable address, a wildcard address
    /// (which names no one interface), a bracketed IPv6 literal (which no hostname member can
    /// carry), the base of an emulator served on no port at all, and a base in a zone Amazon
    /// Web Services serves.
    #[test]
    fn the_announced_host_is_the_host_this_emulator_is_served_at() {
        let loopback = addressing::LOOPBACK_ZONE;
        // (case, the base this emulator is served at, the host it announces)
        let rows: &[(&str, &str, &str)] = &[
            ("a loopback literal", "https://127.0.0.1:9297", "127.0.0.1"),
            ("a name with a port", "https://localhost:39355", "localhost"),
            ("a name with no port", "https://emulator-host", "emulator-host"),
            ("a routable address", "https://198.51.100.7:8443", "198.51.100.7"),
            ("a wildcard address", "https://0.0.0.0:9297", loopback),
            ("a bracketed IPv6 literal", "https://[::1]:8443", loopback),
            (
                "an emulator served on no port",
                ::smithy_server_runtime::UNSERVED_URL_BASE,
                loopback,
            ),
            (
                "a base in a zone Amazon Web Services serves",
                "https://dsql.us-west-2.on.aws",
                loopback,
            ),
        ];
        for (case, base, want) in rows {
            let announced = announced_host(base);
            assert_eq!(
                announced, *want,
                "case {case:?}: expected {want:?}, got {announced:?}"
            );
            assert!(
                is_endpoint_host(&announced),
                "case {case:?}: {announced:?} must satisfy Endpoint's pattern"
            );
        }
    }

    /// RULE: `Endpoint`'s pattern admits a hostname and nothing else — not a port, not a
    /// scheme, not a path, and not the brackets an IPv6 literal is written in.
    #[test]
    fn the_endpoint_pattern_admits_a_hostname_and_nothing_else() {
        // (case, the value, whether the pattern admits it)
        let rows: &[(&str, &str, bool)] = &[
            ("a loopback literal", "127.0.0.1", true),
            ("the loopback zone", "localhost", true),
            ("a hyphenated name", "emulator-host.internal", true),
            ("a host carrying a port", "127.0.0.1:9297", false),
            ("a bracketed IPv6 literal", "[::1]", false),
            ("a URL", "https://127.0.0.1:9297", false),
            ("a host carrying userinfo", "user@127.0.0.1", false),
            ("nothing at all", "", false),
        ];
        for (case, value, want) in rows {
            let admitted = is_endpoint_host(value);
            assert_eq!(
                admitted, *want,
                "case {case:?}: expected {want:?} for {value:?}, got {admitted:?}"
            );
        }
    }

    /// RULE: a cluster's VPC connection endpoint is the address the core bound that
    /// cluster's own listener on, whatever base this emulator is served at — and, for a
    /// cluster with no listener and for a bind address that is no address to dial, the host
    /// this emulator announces its data plane at.
    ///
    /// The rows span what the rule generalises over: the bind addresses a listener reports
    /// (a loopback literal, another loopback address, a routable one, a wildcard bind naming
    /// every interface, a bracketed IPv6 literal no hostname member can carry, a host:port
    /// authority and a cluster with no listener at all) crossed with the bases this emulator
    /// is served at.
    #[test]
    fn a_clusters_vpc_endpoint_is_the_address_its_listener_answers_at() {
        let loopback = addressing::LOOPBACK_ZONE;
        // (case, the address the core bound the cluster's listener on, the host announced
        // for it — `None` where it is the address this emulator is served at)
        let planes: &[(&str, Option<&str>, Option<&str>)] = &[
            ("a loopback bind", Some("127.0.0.1"), Some("127.0.0.1")),
            ("another loopback address", Some("127.0.0.7"), Some("127.0.0.7")),
            ("a routable bind", Some("198.51.100.7"), Some("198.51.100.7")),
            ("a host:port authority", Some("127.0.0.1:45771"), Some("127.0.0.1")),
            ("a wildcard bind", Some("0.0.0.0"), None),
            ("an IPv6 wildcard bind", Some("[::]"), None),
            ("a bracketed IPv6 literal", Some("[::1]"), None),
            ("no listener at all", None, None),
        ];
        // (case, the base this emulator is served at, the host it announces its data plane
        // at)
        let bases: &[(&str, &str, &str)] = &[
            ("a loopback literal", "https://127.0.0.1:9297", "127.0.0.1"),
            ("a name with a port", "https://emulator.test:39355", "emulator.test"),
            ("a name with no port", "https://emulator-host", "emulator-host"),
            (
                "an emulator served on no port",
                ::smithy_server_runtime::UNSERVED_URL_BASE,
                loopback,
            ),
            (
                "a base in a zone Amazon Web Services serves",
                "https://dsql.us-west-2.on.aws",
                loopback,
            ),
        ];
        for (base_case, base, announced) in bases {
            for (plane_case, bound, served) in planes {
                let case = format!("{plane_case:?} served at {base_case:?}");
                let host = vpc_endpoint_host(base, *bound);
                let want = served.unwrap_or(announced);
                assert_eq!(
                    host, want,
                    "case {case}: expected {want:?}, got {host:?}"
                );
                assert!(
                    is_endpoint_host(&host),
                    "case {case}: {host:?} must satisfy ClusterVpcEndpoint's pattern"
                );
                assert!(
                    !addressing::addresses_an_aws_endpoint(&host),
                    "case {case}: {host:?} must name no endpoint of Amazon Web Services' own"
                );
            }
        }
    }

    /// RULE: an address this emulator may announce for a client to dial is one the member's
    /// pattern admits, that names no endpoint of Amazon Web Services' own and that names one
    /// interface rather than every interface at once.
    #[test]
    fn only_an_address_a_client_can_dial_is_announced() {
        // (case, the value, whether it may be announced)
        let rows: &[(&str, &str, bool)] = &[
            ("a loopback literal", "127.0.0.1", true),
            ("the loopback zone", "localhost", true),
            ("a routable address", "198.51.100.7", true),
            ("the IPv4 wildcard bind", "0.0.0.0", false),
            ("the IPv6 wildcard bind", "::", false),
            ("a bracketed IPv6 literal", "[::1]", false),
            ("a host carrying a port", "127.0.0.1:9297", false),
            ("an endpoint of Amazon Web Services' own", "dsql.us-west-2.on.aws", false),
            ("nothing at all", "", false),
        ];
        for (case, value, want) in rows {
            let announceable = is_dialable_host(value);
            assert_eq!(
                announceable, *want,
                "case {case:?}: expected {want:?} for {value:?}, got {announceable:?}"
            );
        }
    }
}
