// SPDX-License-Identifier: CC0-1.0

//! The ADDRESSES a domain is announced at — `Domain.domainEndpointUrl` and every
//! `Domain.customEndpointUrls` entry — the addresses this emulator answers them at, and the
//! page a fetch of one of them renders.
//!
//! `domainEndpointUrl` is "The HTTPS endpoint URL for accessing the domain" and
//! `customEndpointUrls` is "Additional endpoint URLs derived from the domain name"
//! (`smithy_query(query="shape",shape="Domain")`). Neither is a label a caller reads back and
//! puts away: both are per-domain addresses a browser, a probe or a deep-link flow OPENS, and
//! each carries WHICH domain it belongs to as the LEFTMOST LABEL of its host — the domain's
//! id for the endpoint "for accessing the domain" ([`domain_endpoint_url`]) and the domain's
//! name for each endpoint "derived from the domain name" ([`custom_endpoint_urls`]).
//! `Domain$domainId` (`^d-[0-9a-z]{1,25}$`) and `Domain$name`
//! (`^[a-z0-9]+(-[a-z0-9]+)*$`, 3-63 characters) are each one DNS label's worth of characters
//! already, so each identity IS a label. A client recovers the domain an endpoint belongs to
//! by reading that label, derives a name endpoint from a name, and pins or virtual-host-matches
//! the label — and the two members share ONE host suffix, so they are one domain's two
//! addresses rather than two unrelated hosts.
//!
//! The SUFFIX is the only part of the address this emulator chooses, and it has to lead back
//! to this process: the zone of the endpoint the request was reached at
//! ([`::service_common::data_plane_addressing::announced_zone_of_authority`], the workspace's
//! one reading of that question), which is the loopback zone RFC 6761 reserves for the
//! interface the core binds its listeners on when that endpoint is an ADDRESS rather than a
//! name, and never a zone AWS publishes its own endpoints in — a name there resolves nowhere
//! near this process, or at genuine AWS infrastructure. The PORT the request arrived on is
//! kept, because the published value is exactly what a client dials.
//!
//! What is announced is also what is ANSWERED: a fetch whose HOST carries the identity label
//! of a stored domain is served that domain's page ([`domain_endpoint_host_route`]). A client
//! configured with ONE local endpoint resolves no name beside it, so the same page is served
//! under a PATH on this emulator's own endpoint as well ([`domain_endpoint_path`],
//! [`domain_name_endpoint_path`], read back by [`domain_endpoint_route`]) — the local
//! addressing the shared data-plane reading states for a plane served at this emulator's front
//! door, carried behind the reserved namespace segment, the segment naming this service's own
//! plane and the segment saying which identity follows. Only the host form is ever ANNOUNCED;
//! the path form carries no identity into any published member.
//!
//! The members are composed at PROJECTION time, per request ([`announced_domain`]), and the
//! composition is never written by a read: a domain read through one address is never
//! answered another address's, and two deployments of this emulator answer on two addresses,
//! so they announce two sets.
//!
//! One function mints each URL and one reads each address back, and `crate::service` SERVES
//! exactly those addresses from the stored domain, so what a response advertises and what
//! this emulator answers cannot drift apart.
//!
//! Nothing here is ever CONNECTED to: the module formats strings into a response and holds
//! no outbound client, socket or resolver.

use ::service_common::data_plane_addressing as addressing;

use crate::ops::types::Domain;

/// The segment that names THIS service's domain plane, behind the reserved namespace
/// segment: `/_aws/cloudwatch-omni/…`.
///
/// This service's own endpoint prefix, so a path under that namespace naming another
/// service's plane is never read as one of this service's addresses.
pub const DOMAIN_PLANE: &str = super::ENDPOINT_PREFIX;

/// The segment that says a LOCAL path addresses a domain BY ID — the identity the announced
/// `domainEndpointUrl` host carries as its first label.
pub const DOMAIN_BY_ID_SEGMENT: &str = "domain";

/// The segment that says a LOCAL path addresses a domain BY NAME — the identity the host of
/// each announced `customEndpointUrls` entry carries, the member being "derived from the
/// domain name".
pub const DOMAIN_BY_NAME_SEGMENT: &str = "domain-name";

/// The request path the domain `domain_id` is ALSO served at, on this emulator's own
/// endpoint, for a client that resolves nothing but the one endpoint it is configured with
/// and so cannot dial the announced host at all.
///
/// A `DomainId` is admitted only by `^d-[0-9a-z]{1,25}$` (the model enforces it at the
/// request boundary and this service mints ids of that shape), so every character it can
/// carry is already a path character and the id needs no escaping.
#[must_use]
pub fn domain_endpoint_path(domain_id: &str) -> String {
    format!(
        "/{}/{DOMAIN_PLANE}/{DOMAIN_BY_ID_SEGMENT}/{domain_id}",
        addressing::EMULATOR_PATH_NAMESPACE
    )
}

/// The request path the domain NAMED `name` is ALSO served at, the name-addressed counterpart
/// of [`domain_endpoint_path`].
///
/// `Domain$name` is admitted only by `^[a-z0-9]+(-[a-z0-9]+)*$` (3-63 characters, enforced
/// at the request boundary), so the name is a DNS label's worth of characters and needs no
/// escaping either.
#[must_use]
pub fn domain_name_endpoint_path(name: &str) -> String {
    format!(
        "/{}/{DOMAIN_PLANE}/{DOMAIN_BY_NAME_SEGMENT}/{name}",
        addressing::EMULATOR_PATH_NAMESPACE
    )
}

/// The `host[:port]` this emulator was REACHED at for the request `ctx` is serving — the
/// address every endpoint URL it announces takes its zone and its port from.
///
/// The whole of that reading is the workspace's one composition of it
/// ([`addressing::announced_emulator_authority`]): the emulator's OWN endpoint the request
/// addressed, port included, else the address this process is served at for a caller that
/// addressed one of AWS's own hosts (an in-process call of another service included), else
/// the base an emulator served on no port at all reports.
#[must_use]
pub fn announced_authority(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    addressing::announced_emulator_authority(ctx.parts(), ctx.endpoint().as_str())
}

/// The scheme every endpoint URL a domain publishes carries: both members are documented
/// HTTPS endpoints.
pub const DOMAIN_ENDPOINT_SCHEME: &str = "https";

/// The HOST an endpoint belonging to `identity` is announced at, for an emulator reached at
/// `reached_authority`: the identity as the LEFTMOST label, then the zone this emulator may
/// announce a name of its own in.
///
/// The identity is folded through [`addressing::dns_label`], the workspace's one reading of a
/// value a service publishes a name from, so nothing a request carried can make the announced
/// host name an authority the caller chose — a `:` would move the port and a `/` a path. A
/// `domainId` and a `name` are drawn from a label's own alphabet already, so folding returns
/// each of them unchanged.
#[must_use]
pub fn announced_endpoint_host(identity: &str, reached_authority: &str) -> String {
    format!(
        "{}.{}",
        addressing::dns_label(identity),
        addressing::announced_zone_of_authority(reached_authority)
    )
}

/// The `host[:port]` an endpoint belonging to `identity` is announced at: the host
/// ([`announced_endpoint_host`]) on the PORT the request arrived on, so a client dials the
/// socket this emulator answers at rather than the implicit HTTPS port nothing serves.
#[must_use]
pub fn announced_endpoint_authority(identity: &str, reached_authority: &str) -> String {
    let host = announced_endpoint_host(identity, reached_authority);
    match addressing::addressed_port(Some(reached_authority)).and_then(|port| u16::try_from(port).ok())
    {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

/// The URL the endpoint belonging to `identity` is announced as, for the request `ctx` is
/// serving: an `https` URL on the authority that identity is answered at
/// ([`announced_endpoint_authority`]), and no path — the endpoint is the one page at the root
/// of its own host.
#[must_use]
pub fn announced_endpoint_url(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    identity: &str,
) -> String {
    format!(
        "{DOMAIN_ENDPOINT_SCHEME}://{}",
        announced_endpoint_authority(identity, &announced_authority(ctx))
    )
}

/// A domain's HTTPS endpoint URL: the address whose leftmost host label is that domain's ID,
/// over the suffix this emulator answers on.
#[must_use]
pub fn domain_endpoint_url(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    domain_id: &str,
) -> String {
    announced_endpoint_url(ctx, domain_id)
}

/// The additional endpoint URLs the model describes as "derived from the domain name": the
/// same domain over the same suffix, under the domain's NAME as the leftmost host label
/// rather than its id.
///
/// A domain whose record carries no name has none to derive an endpoint from, so the list
/// is empty — `name` is modelled optional on `Domain`. A domain that carries one publishes
/// exactly that one endpoint.
#[must_use]
pub fn custom_endpoint_urls(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    name: Option<&str>,
) -> Vec<String> {
    name.into_iter()
        .map(|name| announced_endpoint_url(ctx, name))
        .collect()
}

/// `domain` as this service REPORTS it to the request `ctx` is serving: the stored record,
/// with its two endpoint members announced at the addresses this emulator answers that
/// domain on for that request.
///
/// Every operation that answers a `Domain` runs the record through this, so the create, the
/// read and the update announce one set of addresses — and a reader announces the address it
/// was reached on rather than the one the create happened to be reached on.
#[must_use]
pub fn announced_domain(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    domain: &Domain,
) -> Domain {
    Domain {
        domain_endpoint_url: domain_endpoint_url(ctx, &domain.domain_id),
        custom_endpoint_urls: Some(custom_endpoint_urls(ctx, domain.name.as_deref())),
        ..domain.clone()
    }
}

/// Which domain a request addresses the endpoint of, in each of the ways an endpoint of this
/// service is addressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainEndpointRoute<'a> {
    /// The identity the LEFTMOST HOST LABEL of an announced endpoint carries
    /// ([`announced_endpoint_host`]): a domain's id for `domainEndpointUrl` and its name for
    /// a `customEndpointUrls` entry. Both are drawn from one alphabet — a name may be
    /// spelled like an id — so the label is resolved as an id first and then as a name.
    ByIdentityLabel(&'a str),
    /// The domain a LOCAL path addresses BY ID ([`domain_endpoint_path`]).
    ById(&'a str),
    /// The domain a LOCAL path addresses BY NAME ([`domain_name_endpoint_path`]).
    ByName(&'a str),
}

/// The domain endpoint a request HOST addresses, and `None` for a host that addresses no
/// endpoint of this service.
///
/// The inverse of the minting above: the leftmost label of the host, which is where an
/// announced endpoint carries its identity, over any suffix — the request reached this
/// process, which is the only proof the address leads here, so the suffix is not second-guessed.
/// What is NOT such an address: a bare IP literal and a host of one label, neither of which
/// carries a label in front of a suffix; a host whose first label is not a label an identity
/// can be spelled in; and a host under a zone AWS publishes its own endpoints in, which this
/// emulator never announces in and whose first label names the SERVICE answering there.
#[must_use]
pub fn domain_endpoint_host_route(host: &str) -> Option<DomainEndpointRoute<'_>> {
    let named = addressing::host_only(host).trim_end_matches('.');
    if named.starts_with('[')
        || named.parse::<::std::net::IpAddr>().is_ok()
        || addressing::addresses_an_aws_endpoint(named)
    {
        return None;
    }
    let (label, suffix) = named.split_once('.')?;
    if suffix.is_empty() || !is_identity_label(label) {
        return None;
    }
    Some(DomainEndpointRoute::ByIdentityLabel(label))
}

/// Whether `label` is spelled like an identity an announced endpoint host carries: one DNS
/// label's worth of letters, digits and inner hyphens, which is all `Domain$domainId`'s
/// `^d-[0-9a-z]{1,25}$` and `Domain$name`'s `^[a-z0-9]+(-[a-z0-9]+)*$` admit.
///
/// Case is not judged here: a `Host` header carries whatever case the client wrote, and the
/// identity it names is resolved case-insensitively against the store.
fn is_identity_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= addressing::MAX_DNS_LABEL_LENGTH
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}

/// Whether `request_path` addresses the ROOT of an announced endpoint — the one page such an
/// address serves.
///
/// A trailing `/` is the same address (that is how a browser normalises a bare path), and
/// nothing BELOW the endpoint is this route.
#[must_use]
pub fn addresses_the_endpoint_root(request_path: &str) -> bool {
    matches!(request_path, "" | "/")
}

/// The domain endpoint a request `uri` addresses through the LOCAL path addressing, and
/// `None` for a request that addresses no such path of this service.
///
/// The inverse of [`domain_endpoint_path`] and [`domain_name_endpoint_path`], read through the
/// shared addressing module: the reserved namespace segment, this service's own plane, the
/// addressing and the identity it names.
///
/// An addressed endpoint is ONE page: a trailing `/` is the same address, and nothing BELOW
/// the domain's own segment is this route.
#[must_use]
pub fn domain_endpoint_route(uri: &str) -> Option<DomainEndpointRoute<'_>> {
    let path = ::service_common::request_path(uri);
    let (namespace, rest) = addressing::first_segment(path)?;
    if namespace != addressing::EMULATOR_PATH_NAMESPACE {
        return None;
    }
    let (plane, rest) = addressing::first_segment(rest)?;
    if plane != DOMAIN_PLANE {
        return None;
    }
    let (addressing_segment, rest) = addressing::first_segment(rest)?;
    let (identity, below) = addressing::first_segment(rest)?;
    if identity.is_empty() || below != "/" {
        return None;
    }
    match addressing_segment {
        DOMAIN_BY_ID_SEGMENT => Some(DomainEndpointRoute::ById(identity)),
        DOMAIN_BY_NAME_SEGMENT => Some(DomainEndpointRoute::ByName(identity)),
        _ => None,
    }
}

/// The media type a domain endpoint is served as: a web page, from this emulator's own
/// origin.
pub const DOMAIN_ENDPOINT_MEDIA_TYPE: &str = "text/html; charset=utf-8";

/// The page a fetch of a domain's endpoint renders: the domain this endpoint belongs to, as
/// the store holds it right now — its id, its name, the Region it was created in and the
/// status it currently reports.
///
/// Every value comes from the stored record, so the page a caller opens cannot disagree with
/// what `GetDomain` reports about the same domain. Those values are stored strings, so each
/// one is written into the document through the `html-escape` crate's escaping rather than
/// inlined.
#[must_use]
pub fn domain_endpoint_page(domain: &Domain) -> String {
    let name = domain.name.clone().unwrap_or_default();
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>CloudWatch Omni — {title}</title>\n</head>\n<body>\n<h1>{title}</h1>\n\
         <dl>\n<dt>Domain</dt><dd>{id}</dd>\n<dt>Region</dt><dd>{region}</dd>\n\
         <dt>Status</dt><dd>{status}</dd>\n</dl>\n</body>\n</html>\n",
        title = escaped(if name.is_empty() { &domain.domain_id } else { &name }),
        id = escaped(&domain.domain_id),
        region = escaped(&domain.region),
        status = escaped(&domain.status),
    )
}

/// The page a fetch of a domain endpoint this emulator holds no domain for renders: a domain
/// that was never created, or one whose deletion has completed.
#[must_use]
pub fn domain_endpoint_not_found_page() -> String {
    "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
     <title>CloudWatch Omni</title>\n</head>\n<body>\n<h1>No such domain</h1>\n\
     </body>\n</html>\n"
        .to_string()
}

/// The page a fetch presenting NO credential renders, whichever address of this shape it
/// opened.
///
/// A domain is reached through "an authenticated, domain-scoped session"
/// (`smithy_query(query="operation",operation="CreateOneTimeDeepLinkCode")`), so a caller that
/// presented nothing is told that and nothing else: the page carries no value of any stored
/// domain and is the same page for every address, so it states neither a domain's contents nor
/// whether this emulator holds one.
#[must_use]
pub fn domain_endpoint_authentication_required_page() -> String {
    "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
     <title>CloudWatch Omni</title>\n</head>\n<body>\n<h1>Authentication required</h1>\n\
     <p>A domain is reached through an authenticated, domain-scoped session.</p>\n\
     </body>\n</html>\n"
        .to_string()
}

/// `value` as text inside an HTML element: the `html-escape` crate's own escaping, so no
/// stored string can open or close an element of the page it is written into.
fn escaped(value: &str) -> String {
    ::html_escape::encode_safe(value).into_owned()
}

impl super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState {
    /// The domain a published endpoint addresses, or `None` when this emulator holds none
    /// under that identity.
    ///
    /// Every addressing resolves to the same records the modelled reads answer from: the
    /// id-addressed endpoint to the domain held under that id, the name-addressed one to the
    /// domain carrying that name, and an announced host's identity label to whichever of the
    /// two it names — compared against the label each stored identity is announced as
    /// ([`announced_endpoint_host`]), so the address this service published resolves back to
    /// the domain behind it.
    pub fn domain_at_endpoint(&self, route: DomainEndpointRoute<'_>) -> Option<&Domain> {
        match route {
            DomainEndpointRoute::ById(domain_id) => {
                self.domains.get(domain_id).map(|stored| &stored.domain)
            }
            DomainEndpointRoute::ByName(name) => self
                .domains
                .values()
                .map(|stored| &stored.domain)
                .find(|domain| domain.name.as_deref() == Some(name)),
            // The id first and the name second, in two passes: the id-labelled address is the
            // endpoint "for accessing the domain", so a label that is some domain's id names
            // that domain even where another domain carries the same spelling as its name.
            DomainEndpointRoute::ByIdentityLabel(label) => {
                let stored_domains = || self.domains.values().map(|stored| &stored.domain);
                stored_domains()
                    .find(|domain| announces_identity_label(&domain.domain_id, label))
                    .or_else(|| {
                        stored_domains().find(|domain| {
                            domain
                                .name
                                .as_deref()
                                .is_some_and(|name| announces_identity_label(name, label))
                        })
                    })
            }
        }
    }
}

/// Whether an endpoint of `identity` is announced under the host label `label`: the label the
/// identity is published as ([`announced_endpoint_host`] folds it the same way), compared
/// case-insensitively because a host is the same host however a client writes its case.
fn announces_identity_label(identity: &str, label: &str) -> bool {
    addressing::dns_label(identity).eq_ignore_ascii_case(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses an emulator is reached at, standing for every form the reading
    /// generalises over: an address literal with a port (whose zone is the loopback zone RFC
    /// 6761 reserves for the interface the core binds on), the loopback name, a bracketed
    /// IPv6 literal, an address with no port at all, a DNS name an operator serves this
    /// emulator at, and a host AWS publishes its own endpoints at — which is never a zone
    /// this emulator announces in.
    ///
    /// Each row is (case, the reached authority, the suffix an announced host carries).
    const REACHED: &[(&str, &str, &str)] = &[
        ("an IPv4 literal with a port", "127.0.0.1:9297", "localhost:9297"),
        ("the loopback name", "localhost:19297", "localhost:19297"),
        ("a bracketed IPv6 literal", "[::1]:8443", "localhost:8443"),
        ("an address with no port", "127.0.0.1", "localhost"),
        (
            "a DNS name with a port",
            "omni.endpoint.example.test:8443",
            "omni.endpoint.example.test:8443",
        ),
        (
            "a host AWS publishes its own endpoints at",
            "cloudwatch-omni.us-west-2.amazonaws.com",
            "localhost",
        ),
    ];

    /// RULE: an announced endpoint carries the identity as the LEFTMOST host label over the
    /// suffix this emulator answers on, and both members of one domain share that suffix.
    ///
    /// The rows span what the composition generalises over: the address this emulator was
    /// reached at (every form [`REACHED`] lists) crossed with the identity shapes the two
    /// members carry — the shortest and longest `domainId` the model admits and the shortest
    /// and longest `name`.
    #[test]
    fn an_announced_endpoint_carries_its_identity_as_the_leftmost_host_label() {
        // The model admits a `domainId` of `d-` plus 1 to 25 characters and a `name` of 3 to
        // 63 (`smithy_query(query="shape",shape="Domain")`).
        let longest_id = format!("d-{}", "a".repeat(25));
        let longest_name = format!("omni-{}", "x".repeat(58));
        for (case, reached, suffix) in REACHED {
            for identity in ["d-0", longest_id.as_str(), "omn", longest_name.as_str()] {
                let authority = announced_endpoint_authority(identity, reached);
                let expected = format!("{identity}.{suffix}");
                assert_eq!(
                    authority, expected,
                    "case {case:?} for {identity:?}: expected {expected:?}, got {authority:?}"
                );
                let (label, _) = authority
                    .split_once('.')
                    .unwrap_or_else(|| panic!("case {case:?}: {authority:?} carries one label"));
                assert_eq!(
                    label, identity,
                    "case {case:?}: the leftmost label must be the identity, got {label:?}"
                );
            }
        }
    }

    /// RULE: an announced endpoint host reads back to the identity its leftmost label names,
    /// and nothing that carries no such label is one of this service's addresses.
    ///
    /// The rows span the host forms a fetch arrives with: the announced host as handed out,
    /// with a port, rooted, in mixed case, carrying userinfo, and the hosts that are NOT an
    /// endpoint of this service — a bare address the emulator itself answers on, a single
    /// label, an IPv6 literal, and a host under a zone AWS publishes its own endpoints in.
    #[test]
    fn an_announced_endpoint_host_reads_back_to_the_identity_it_names() {
        let announced = announced_endpoint_authority("d-0123456789abcdefghijklmno", "127.0.0.1:9297");
        let rows: &[(&str, String, Option<DomainEndpointRoute<'_>>)] = &[
            (
                "the announced host as handed out",
                announced.clone(),
                Some(DomainEndpointRoute::ByIdentityLabel(
                    "d-0123456789abcdefghijklmno",
                )),
            ),
            (
                "a name-addressed endpoint",
                announced_endpoint_authority("omni-one", "127.0.0.1:9297"),
                Some(DomainEndpointRoute::ByIdentityLabel("omni-one")),
            ),
            (
                "the host with no port",
                "d-omni.localhost".to_string(),
                Some(DomainEndpointRoute::ByIdentityLabel("d-omni")),
            ),
            (
                "a rooted host",
                "d-omni.localhost.".to_string(),
                Some(DomainEndpointRoute::ByIdentityLabel("d-omni")),
            ),
            (
                "a host in mixed case",
                "D-Omni.Localhost:9297".to_string(),
                Some(DomainEndpointRoute::ByIdentityLabel("D-Omni")),
            ),
            (
                "a host carrying userinfo",
                "visitor@d-omni.localhost:9297".to_string(),
                Some(DomainEndpointRoute::ByIdentityLabel("d-omni")),
            ),
            (
                "a host under a DNS name this emulator is served at",
                "omni-one.omni.endpoint.example.test:8443".to_string(),
                Some(DomainEndpointRoute::ByIdentityLabel("omni-one")),
            ),
            ("the emulator's own address", "127.0.0.1:9297".to_string(), None),
            ("the loopback name itself", "localhost:9297".to_string(), None),
            ("a bracketed IPv6 literal", "[::1]:9297".to_string(), None),
            (
                "a host AWS publishes its own endpoints at",
                "cloudwatch-omni.us-west-2.amazonaws.com".to_string(),
                None,
            ),
            ("nothing at all", String::new(), None),
            (
                "a label no identity is spelled in",
                "d_omni.localhost:9297".to_string(),
                None,
            ),
        ];
        for (case, host, expected) in rows {
            let actual = domain_endpoint_host_route(host);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?} for {host:?}, got {actual:?}"
            );
        }
    }

    /// RULE: an announced endpoint is ONE page at the root of its host — a trailing slash is
    /// the same address, and nothing below it is this route.
    #[test]
    fn an_announced_endpoint_is_one_page_at_the_root_of_its_host() {
        let rows: &[(&str, &str, bool)] = &[
            ("no path at all", "", true),
            ("the root", "/", true),
            ("a path below the endpoint", "/auth/code", false),
            ("a document", "/index.html", false),
        ];
        for (case, path, expected) in rows {
            let actual = addresses_the_endpoint_root(path);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?} for {path:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the LOCAL path addressing — the one a client that resolves nothing but this
    /// emulator's own endpoint reaches the same page at — reads back to the domain it names,
    /// whichever of the two identities it carries, and nothing else is one of this service's
    /// paths.
    ///
    /// The rows span the request forms a path arrives in (origin form, absolute form, with a
    /// query, with a trailing slash), the identity shapes the two addressings carry, and the
    /// paths that are NOT this route — another namespace, another plane, another addressing, a
    /// path below the endpoint and a path naming no identity at all.
    #[test]
    fn a_local_endpoint_path_reads_back_to_the_domain_it_names() {
        let by_id = domain_endpoint_path("d-0123456789abcdefghijklmno");
        let by_name = domain_name_endpoint_path("omni-one");
        let rows: &[(&str, String, Option<DomainEndpointRoute<'_>>)] = &[
            (
                "the id-addressed path",
                by_id.clone(),
                Some(DomainEndpointRoute::ById("d-0123456789abcdefghijklmno")),
            ),
            (
                "the name-addressed path",
                by_name.clone(),
                Some(DomainEndpointRoute::ByName("omni-one")),
            ),
            (
                "the shortest modelled id",
                domain_endpoint_path("d-0"),
                Some(DomainEndpointRoute::ById("d-0")),
            ),
            (
                "a trailing slash",
                format!("{by_id}/"),
                Some(DomainEndpointRoute::ById("d-0123456789abcdefghijklmno")),
            ),
            (
                "a query string",
                format!("{by_name}?code=abc"),
                Some(DomainEndpointRoute::ByName("omni-one")),
            ),
            (
                "an absolute-form target",
                format!("https://127.0.0.1:9297{by_id}"),
                Some(DomainEndpointRoute::ById("d-0123456789abcdefghijklmno")),
            ),
            ("a path below the endpoint", format!("{by_id}/auth/code"), None),
            ("the plane with no identity", format!("/_aws/{DOMAIN_PLANE}/domain"), None),
            (
                "another addressing of the plane",
                format!("/_aws/{DOMAIN_PLANE}/space/00000000"),
                None,
            ),
            ("another service's plane", "/_aws/datazone-portal/dzd-1".to_string(), None),
            ("another namespace", format!("/{DOMAIN_PLANE}/domain/d-0"), None),
            ("a modelled route", "/service/CloudWatchOmniFrontend/operation/GetDomain".to_string(), None),
            ("the root", "/".to_string(), None),
        ];
        for (case, uri, expected) in rows {
            let actual = domain_endpoint_route(uri);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected:?} for {uri:?}, got {actual:?}"
            );
        }
    }

    /// RULE: the page a fetch of an endpoint renders states the domain the store holds, and
    /// writes every stored value through HTML escaping.
    #[test]
    fn the_endpoint_page_states_the_stored_domain() {
        let mut domain = test_domain("d-omni", Some("omni-one"));
        let page = domain_endpoint_page(&domain);
        for expected in ["d-omni", "omni-one", "us-west-2", super::super::DOMAIN_STATUS_ACTIVE] {
            assert!(
                page.contains(expected),
                "case \"a stored domain\": expected the page to state {expected:?}, got {page:?}"
            );
        }

        // A value carrying markup is escaped rather than inlined: no stored string can open
        // an element of the page it is written into.
        domain.region = "<script>x</script>".to_string();
        let page = domain_endpoint_page(&domain);
        assert!(
            !page.contains("<script>"),
            "case \"a value carrying markup\": expected it escaped, got {page:?}"
        );
    }

    /// RULE: the challenge a fetch presenting no credential is answered states nothing of any
    /// stored domain, so it is the same page whichever address was opened.
    #[test]
    fn the_authentication_challenge_states_nothing_of_the_store() {
        let page = domain_endpoint_authentication_required_page();
        let domain = test_domain("d-omni", Some("omni-one"));
        for stated in [
            domain.domain_id.as_str(),
            "omni-one",
            domain.region.as_str(),
            domain.status.as_str(),
        ] {
            assert!(
                !page.contains(stated),
                "case \"the challenge\": expected it to state nothing of the store \
                 ({stated:?}), got {page:?}"
            );
        }
        assert_eq!(
            page,
            domain_endpoint_authentication_required_page(),
            "case \"the challenge\": expected one page, got {page:?}"
        );
    }

    /// RULE: an announced host's identity label resolves to the domain whose ID it is before
    /// the domain whose NAME it is — the id-labelled address is the endpoint "for accessing the
    /// domain" — and the two path addressings each resolve their own identity.
    ///
    /// The rows span the labels a store holding two domains answers for: one domain's id, that
    /// same spelling as another domain's name (where the precedence decides), the other
    /// domain's own name, and a label no domain of this store carries.
    #[test]
    fn an_identity_label_resolves_the_id_before_the_name() {
        let mut state =
            super::super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::default();
        // A `name` is drawn from the alphabet a `domainId` is spelled in, so one domain's name
        // can be another domain's id: `d-omni` here is the first domain's id and the second
        // domain's name.
        for (seq, domain_id, name) in [(1u64, "d-omni", "omni-one"), (2, "d-second", "d-omni")] {
            state.domains.insert(
                domain_id.to_string(),
                super::super::StoredDomain {
                    seq,
                    domain: test_domain(domain_id, Some(name)),
                    tags: ::std::collections::HashMap::new(),
                },
            );
        }

        let rows: &[(&str, DomainEndpointRoute<'_>, Option<&str>)] = &[
            (
                "a label that is one domain's id and another's name",
                DomainEndpointRoute::ByIdentityLabel("d-omni"),
                Some("d-omni"),
            ),
            (
                "a label that is only a name",
                DomainEndpointRoute::ByIdentityLabel("omni-one"),
                Some("d-omni"),
            ),
            (
                "the other domain's id",
                DomainEndpointRoute::ByIdentityLabel("d-second"),
                Some("d-second"),
            ),
            (
                "a label in another case",
                DomainEndpointRoute::ByIdentityLabel("D-SECOND"),
                Some("d-second"),
            ),
            (
                "a label no domain carries",
                DomainEndpointRoute::ByIdentityLabel("d-nothinghere"),
                None,
            ),
            ("the id path addressing", DomainEndpointRoute::ById("d-second"), Some("d-second")),
            ("the name path addressing", DomainEndpointRoute::ByName("d-omni"), Some("d-second")),
            ("a name no domain carries", DomainEndpointRoute::ByName("omni-nothing"), None),
        ];
        for (case, route, expected) in rows {
            let actual = state
                .domain_at_endpoint(*route)
                .map(|domain| domain.domain_id.clone());
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?} for {route:?}, got {actual:?}"
            );
        }
    }

    /// A stored domain, with the members this module reads: its two identities, the Region it
    /// was created in and the status it reports.
    fn test_domain(domain_id: &str, name: Option<&str>) -> Domain {
        Domain {
            domain_id: domain_id.to_string(),
            domain_arn: format!("arn:aws:cloudwatch:us-west-2:000000000000:domain/{domain_id}"),
            name: name.map(str::to_string),
            identity_providers: vec![super::super::IDENTITY_PROVIDER_IDC.to_string()],
            identity_provider_configuration: None,
            domain_endpoint_url: String::new(),
            custom_endpoint_urls: None,
            identity_center_application_arn: None,
            region: "us-west-2".to_string(),
            created_at: ::aws_smithy_types::DateTime::from_secs(1_700_000_000),
            updated_at: ::aws_smithy_types::DateTime::from_secs(1_700_000_000),
            status: super::super::DOMAIN_STATUS_ACTIVE.to_string(),
        }
    }
}
