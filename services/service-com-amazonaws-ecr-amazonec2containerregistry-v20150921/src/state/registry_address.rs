// SPDX-License-Identifier: CC0-1.0

//! The registry ADDRESS this service REPORTS for a repository — the one a container client
//! dials — and the reading of a registry host a client wrote a reference in.
//!
//! # What a repository's own URI has to be
//!
//! `Repository$repositoryUri` is "The URI for the repository. You can use this URI for
//! container image `push` and `pull` operations": the value is read by splitting it on the
//! first `/` — a container client takes the authority ahead of that `/` as the REGISTRY,
//! OPENS A CONNECTION to it and asks it for the repository the path names. AWS publishes the
//! registry's own DNS name there (the registry URL format `AuthorizationData$proxyEndpoint`
//! documents, `aws_account_id.dkr.ecr.region.amazonaws.com`), which on AWS is both an
//! identity and a dialable address: it names the registry that holds the repository and a
//! client that resolves it reaches that registry.
//!
//! Neither half of that is satisfied by a NAME here. The name AWS publishes resolves at
//! genuine Amazon ECR ([`registry_host`]), so announcing it would send the next push out of
//! the emulated environment carrying the credential its `docker login` was issued; and a name
//! of those labels in a zone of this emulator's own resolves to nothing at all on the machine
//! this emulator runs on, so a client handed it reaches no registry either. What a client can
//! reach is an ADDRESS, so what this service publishes is the `host:port` the core reports
//! the socket it opened for that repository's own REGISTRY as dialable at
//! (`super::registry_socket::published_registry_authority`), with the repository's own name as
//! the path ([`repository_uri`]).
//!
//! The identity the authority carries survives that: each registry has an address of its OWN,
//! so the authority a client splits off still says WHICH registry holds the repository — a
//! request that arrives there is answered for that registry
//! (`super::ComAmazonawsEcrAmazonec2containerregistryV20150921State::region_served_at`),
//! exactly as a request addressed to AWS's registry name is answered for the registry that
//! name names ([`dialled_registry_region`]). A reference a client composes on the value it was
//! handed — a tag, a digest or a `/v2` path — therefore reaches the very repository it names
//! (`super::registry_pull::parse_reference`).
//!
//! Which registry HOLDS the repository is reported BESIDE the address on the very response
//! that carries it — `Repository$registryId` is the owning account and
//! `Repository$repositoryArn` names the Region — both off the same stored record, so no
//! reader's own endpoint moves either.
//!
//! The sibling public registry
//! (`service-com-amazonaws-ecrpublic-spencerfrontendservice`'s `state::registry_address`)
//! differs deliberately: a public-registry URI is read by clients that have to tell a global
//! public registry from a private one, so it carries the fixed `public.ecr.` labels and the
//! registry's alias instead of an account and a Region.
//!
//! A reference a client brings IN is the other side of this. It may be written on the address
//! this registry published, or by hand on the registry host AWS publishes, and the ONE reading
//! of a registry host ([`registry_host_parts`]) reads the latter back as naming the registry
//! its leading labels name — the account, the fixed labels and the Region, whatever zone
//! follows them. An ADDRESS of this process names no registry by its labels, and then the
//! address it arrived at says which registry it addresses (`region_served_at` above) or, for
//! an address serving every registry, the credential the request presents does
//! (`super::registry_v2::RegistryCredential::region`). This registry's `/v2` data plane claims
//! a request whatever host it arrived on (`crate::service::registry_v2`), so either way the
//! client reaches the very repository the reference names.
//!
//! # Which address a client reaches the registry by
//!
//! TWO values, each answering its own question, and each minted by ONE reading. A repository's
//! URI is the address of its own registry's socket, with the repository's name as the path
//! ([`repository_uri`]), because a client DIALS it for the registry that holds the repository.
//! The URL a `docker login` is pointed at is the address this emulator answered that caller at
//! behind a scheme ([`registry_login_url`] over [`announced_registry_endpoint`]), port
//! included, because that one is dialled as it was handed over by a client that has not read a
//! repository yet. The same `/v2` plane answers at either, for the same credential, for every
//! repository every registry this emulator serves holds.
//!
//! # What a `docker login` is pointed at
//!
//! `AuthorizationData$proxyEndpoint` ("The registry URL to use for this authorization token
//! in a `docker login` command") is a URL rather than a name a client reads anything out of:
//! it is handed to `docker login` and DIALLED as given, with the credential the token carries,
//! so it is built on the endpoint this emulator answers THAT caller's registry requests at
//! ([`announced_registry_endpoint`]) behind a scheme ([`registry_login_url`]) — the one
//! address a client on this machine can open a connection to without resolving a name at all,
//! port included. The credential it was issued with is honoured whichever address a client
//! then addresses: the `/v2` plane claims the request whatever host it arrived on.
//!
//! An Amazon ECR registry is one account's in ONE Region, which is why a repository is keyed
//! by Region (`super::repository_key`) and why its ARN names that Region: a `/v2` request
//! names the repository in the path and the registry through the address it was sent to —
//! that registry's own socket, the host AWS publishes read back by
//! ([`dialled_registry_region`]) or, for an address naming no one registry, the credential it
//! presents (`super::registry_v2::RegistryCredential::region`), which is the registry the
//! token was issued for.
//!
//! # Reading a registry host a client wrote
//!
//! A reference a client brings IN is read the same way wherever it came from: a pull through
//! cache rule's upstream URL, an in-process pull's image reference and the host a `/v2`
//! request was addressed to all go through the one reading of that layout
//! ([`registry_host_parts`]) — the owning account's id, the two fixed labels, the Region, then
//! the zone the registry is served in. That reading is what says which Region's registry a
//! client dialled ([`dialled_registry_region`]), and this registry's `/v2` data plane claims a
//! request whatever host it arrived on (`crate::service::registry_v2`), so both a reference
//! written on AWS's spelling and one written on the address this service reports
//! ([`repository_uri`]) reach the very repository they name.

/// The endpoint this emulator answers THIS caller's registry requests at: the address the
/// registry URL a `docker login` of that caller is pointed at is built on
/// ([`registry_login_url`]) — its host and its port — and the address a repository falls back
/// to being published at where its registry has no socket of its own
/// (`super::registry_socket::published_registry_authority`).
///
/// Two endpoints can satisfy that:
///
/// - the endpoint the CALLER reached this emulator on, whenever this registry answers a
///   `/v2` request addressed there for every registry it serves
///   ([`answers_registry_requests_at`]) — the emulator's own socket, a loopback name, and
///   this service's own endpoint host, because a request routed to THIS service by its host
///   is served by this service's registry plane (`crate::service`'s
///   `override_routing_error`). Such a caller is reported the address it is already talking
///   to, which is the one address it is known to reach;
/// - otherwise the address this emulator is served at: a caller that came in on ANOTHER
///   service's endpoint host would be handed an address a registry client cannot use,
///   because that host routes to that service and no registry request addressed to it
///   reaches this plane; so would a caller that came in on a host inside a zone AWS
///   publishes its OWN endpoints in (`addresses_an_aws_endpoint`), which resolves nowhere
///   near this process; and so would a caller that came in on a host naming ONE registry,
///   which answers for that Region alone. Taking the served address WHOLE, host and port
///   together, is what keeps the reported address dialable — a `/v2` request presenting a
///   `docker login` credential is this registry's whatever host it arrived on
///   (`crate::service`'s registry claim).
pub fn announced_registry_endpoint(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> String {
    let parts = ctx.parts();
    ::service_common::data_plane_addressing::addressed_host(
        &parts.uri.to_string(),
        parts
            .headers
            .get(::http::header::HOST)
            .and_then(|value| value.to_str().ok()),
    )
    .filter(|reached| answers_registry_requests_at(reached, ctx.identity().signing_name()))
    .unwrap_or_else(|| {
        ::service_common::data_plane_addressing::emulator_endpoint_authority(ctx)
    })
}

/// Whether a `/v2` request addressed to `reached` — the `host[:port]` a caller stated — is
/// one THIS registry answers for every registry it serves, which is what makes that authority
/// reportable as the address a `docker login` is pointed at
/// ([`announced_registry_endpoint`]).
///
/// Four readings, each the tree's own:
///
/// - it has to be an ADDRESS at all
///   (`service_common::data_plane_addressing::is_host_shaped`), so nothing a caller wrote
///   that is not a `host[:port]` reaches a URL this service announces;
/// - it must not be a host AWS publishes its OWN endpoints at
///   (`addresses_an_aws_endpoint`): such a name resolves nowhere near this process or, worse,
///   at genuine AWS infrastructure, which sends the next client out of the emulated
///   environment carrying the credential it is holding;
/// - it must name no REGISTRY ([`registry_host_parts`]): such a host pins ONE account and ONE
///   Region, and a request addressed there is answered for that Region's registry
///   ([`dialled_registry_region`]) — so reporting it would point every `docker login` of this
///   caller, whichever registry it is for, at one Region's registry address. The address
///   this emulator is served at names no registry and answers for all of them, the presented
///   credential saying which (`super::registry_v2::RegistryCredential::region`), so that is
///   what such a caller is reported;
/// - it must name no OTHER service than `this_service`
///   (`service_common::data_plane_addressing::service_named_by_host`, the reading written
///   for exactly this question — "for a plane that has to tell its OWN service's endpoint
///   from another service's"): a host the front door resolves to another service routes
///   there, so no registry request addressed to it reaches this plane, while a host that
///   resolves to THIS service reaches it (`crate::service`), as does one that names no
///   service at all.
fn answers_registry_requests_at(reached: &str, this_service: &str) -> bool {
    use ::service_common::data_plane_addressing as addressing;

    if !addressing::is_host_shaped(reached)
        || addressing::addresses_an_aws_endpoint(reached)
        || registry_host_parts(reached).is_some()
    {
        return false;
    }
    addressing::service_named_by_host(reached).is_none_or(|named| named == this_service)
}

/// The Region of the registry a request to one of this registry's own DATA-PLANE endpoints
/// DIALLED: the Region named by the registry host it was addressed to, read through the one
/// reading of that host this service states ([`registry_host_parts`], held to the account
/// this registry serves by `super::registry_pull::host_region`), and `None` for an endpoint
/// that names no registry — this emulator's own socket, which serves every Region's
/// registry.
///
/// A data-plane request carries no SigV4 credential scope of its own — a registry client
/// presents the `docker login` credential as HTTP Basic authorization — so the endpoint it
/// dialled is what says which Region's registry it addresses, exactly as an image reference
/// does for an in-process pull (`super::registry_pull::parse_reference`). Where the endpoint
/// names none, the credential presented does: a `docker login` credential is obtained per
/// registry (`super::registry_v2::RegistryCredential::region`).
///
/// `authority` is the endpoint the request arrived on, host and optional port.
pub fn dialled_registry_region(authority: &str) -> Option<String> {
    super::registry_pull::host_region(authority)
}

/// `<authority>/<name>` — `Repository$repositoryUri`, the URI a client pushes the repository
/// `name` to and pulls it from: the authority that repository's registry is published at
/// followed by the repository's own name as the path, and nothing else — no scheme, as the
/// form AWS publishes the member in carries none.
///
/// `authority` is the ADDRESS the repository's own registry is served at
/// (`super::registry_socket::published_registry_authority`, passed in by
/// `super::Repo::to_repository`): the authority a client splits off and dials is that
/// registry's own `host:port`, so it both reaches the registry that holds the repository and
/// says which registry that is.
///
/// The path after the first `/` is exactly the repository name, so a client composes a tag, a
/// digest or a `/v2` path on what it was handed and the reference reads back as the
/// repository it names (`super::registry_pull::parse_reference`, which reads a reference
/// written on an address of this emulator and one written on the host AWS publishes alike).
pub fn repository_uri(authority: &str, name: &str) -> String {
    format!("{}/{name}", authority.trim_end_matches('/'))
}

/// The host of the Amazon ECR registry `registry_id` owns in `region`, in the spelling AWS
/// PUBLISHES: the owning account's id, the two fixed labels ([`REGISTRY_HOST_LABELS`]), the
/// Region, and the DNS suffix that Region's partition is served under
/// ([`registry_dns_suffix`]).
///
/// The registry URL format the model states, `aws_account_id.dkr.ecr.region.amazonaws.com`
/// (`AuthorizationData$proxyEndpoint`), with the partition's own suffix in place of the
/// commercial one — so a registry of any partition's Region is named the way that partition
/// publishes it. It is the inverse of the one reading of such a host
/// ([`registry_host_parts`]), so a reference written in that spelling reads back as the
/// registry it names.
///
/// It is the host every repository of that registry is addressed under ON AWS, so it is the
/// spelling a client's own reference may be written in, and this is the INVERSE of the one
/// reading of such a host ([`registry_host_parts`]): it exists for READING a reference a
/// client wrote in AWS's spelling, and for composing one in it (a compute service's image
/// reference). It is NOT an address this emulator ANNOUNCES: what this registry publishes for
/// a repository is the ADDRESS of that registry's own socket
/// (`super::registry_socket::published_registry_authority`, over
/// `super::Repo::to_repository`), because nothing here answers for a name AWS serves.
pub fn registry_host(registry_id: &str, region: &str) -> String {
    registry_host_in_zone(registry_id, region, registry_dns_suffix(region))
}

/// `<registry id>.dkr.ecr.<region>.<zone>` — an Amazon ECR registry host in `zone`: the
/// layout AWS publishes for a registry ([`registry_host`] is its case for the zone AWS serves
/// a Region's registries in), with the zone left open because a client may have been pointed
/// at one registry host of that layout in a zone of an operator's own.
///
/// The ONE composer of such a host, so no reader of one spells its labels or their order a
/// second way, and the one reading of such a host ([`registry_host_parts`]) reads either
/// back.
pub fn registry_host_in_zone(registry_id: &str, region: &str, zone: &str) -> String {
    let [dkr, ecr] = REGISTRY_HOST_LABELS;
    format!("{registry_id}.{dkr}.{ecr}.{region}.{zone}")
}

/// The two fixed labels every Amazon ECR registry host carries between the owning account's
/// id and the registry's Region, as the registry URL format
/// `AuthorizationData$proxyEndpoint` documents spells them
/// (`https://aws_account_id.dkr.ecr.region.amazonaws.com`).
///
/// The one reading of such a host ([`registry_host_parts`]) is written on them, so a
/// reference a client wrote in AWS's spelling parses back as a reference to the registry it
/// names.
pub const REGISTRY_HOST_LABELS: [&str; 2] = ["dkr", "ecr"];

/// What a registry host NAMES, read off an authority ([`registry_host_parts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryHostParts<'host> {
    /// The account whose registry the host names — its first label, a 12-digit account id.
    pub registry_id: &'host str,
    /// The Region that registry serves.
    pub region: &'host str,
    /// The zone the registry is served in: AWS's own partition suffix for the host AWS
    /// publishes, and a zone of its own for a host an operator points a client at.
    pub zone: &'host str,
}

/// The account, the Region and the zone the registry host `authority` names, and `None` for
/// every authority of another shape.
///
/// The ONE reading of a registry host's layout: what makes a host a registry's is the account
/// label, the two fixed labels ([`REGISTRY_HOST_LABELS`]) and the Region label — the zone
/// that follows is wherever the registry is SERVED, AWS's own partition suffix for the host
/// AWS publishes and a zone of its own for a host an operator points a client at, so every
/// spelling of one registry reads back as that registry. A pull asks which Region and
/// account the reference it carries addresses
/// (`super::registry_pull::parse_registry_reference`) and the data plane which Region the
/// client dialled ([`dialled_registry_region`]), so neither walks the labels itself.
///
/// A zone AWS publishes its OWN endpoints in, other than the Region's own partition suffix,
/// names no registry: AWS serves a Region's registries only under that suffix
/// ([`registry_dns_suffix`]), so `<account>.dkr.ecr.<a commercial Region>.amazonaws.com.cn`
/// and a deeper name in such a zone ([`names_an_aws_endpoint_zone`]) are hosts nothing
/// answers on. Every other zone is one a client may have been pointed at — the loopback zone,
/// or the name an operator serves this emulator at — which no static list can enumerate.
///
/// Any userinfo and `:port` belong to the address rather than to the name and are removed
/// first; the fixed labels are compared without regard to case, as a host is.
///
/// What this does NOT answer is whether a URL names Amazon ECR as the PUBLIC registry a pull
/// through cache rule can mirror: that is the host AWS publishes, its own partition's suffix
/// included (`super::ecr_registry_host_parts`).
pub fn registry_host_parts(authority: &str) -> Option<RegistryHostParts<'_>> {
    let host = ::service_common::data_plane_addressing::host_only(authority);
    // The zone is the remainder: it carries labels of its own (`amazonaws.com` has two), so
    // only the labels ahead of it are split off.
    let mut labels = host.splitn(5, '.');
    // The account label is read by the tree's own reading of an account id
    // (`service_common::arn::is_account_id`, "for a member that carries an account id on its
    // own — … a registry or owner id"), so this reading and every other reader of one cannot
    // disagree.
    let registry_id = labels
        .next()
        .filter(|label| ::service_common::arn::is_account_id(label))?;
    for fixed in REGISTRY_HOST_LABELS {
        if !labels
            .next()
            .is_some_and(|label| label.eq_ignore_ascii_case(fixed))
        {
            return None;
        }
    }
    let region = labels.next().filter(|region| !region.is_empty())?;
    let zone = labels.next().filter(|zone| !zone.is_empty())?;
    let serves_the_region = zone.eq_ignore_ascii_case(registry_dns_suffix(region))
        || !names_an_aws_endpoint_zone(zone);
    serves_the_region.then_some(RegistryHostParts {
        registry_id,
        region,
        zone,
    })
}

/// Whether `zone` is one AWS publishes its OWN endpoints in: a DNS suffix a partition
/// declares ([`COMMERCIAL_DNS_SUFFIX`], [`PARTITION_DNS_SUFFIXES`]), or a deeper name inside
/// one (`service_common::data_plane_addressing::addresses_an_aws_endpoint`, which reads the
/// same suffixes with a label in front of them).
fn names_an_aws_endpoint_zone(zone: &str) -> bool {
    ::std::iter::once(COMMERCIAL_DNS_SUFFIX)
        .chain(PARTITION_DNS_SUFFIXES.iter().map(|(_, suffix)| *suffix))
        .any(|suffix| zone.eq_ignore_ascii_case(suffix))
        || ::service_common::data_plane_addressing::addresses_an_aws_endpoint(zone)
}

/// The DNS suffix the registries of `region`'s partition are served under: the `dnsSuffix`
/// that partition publishes in the AWS SDK partition metadata, which every regional
/// endpoint of the partition is built from.
///
/// A Region outside [`PARTITION_DNS_SUFFIXES`] is of the commercial partition, whose suffix
/// is the one the registry URL format above spells out.
pub fn registry_dns_suffix(region: &str) -> &'static str {
    PARTITION_DNS_SUFFIXES
        .iter()
        .find(|(prefix, _)| region.starts_with(prefix))
        .map_or(COMMERCIAL_DNS_SUFFIX, |(_, suffix)| *suffix)
}

/// The DNS suffix of the commercial partition, which the registry URL format
/// `AuthorizationData$proxyEndpoint` documents is written with.
pub const COMMERCIAL_DNS_SUFFIX: &str = "amazonaws.com";

/// The Region prefix of each partition whose endpoints are NOT under
/// [`COMMERCIAL_DNS_SUFFIX`], with the `dnsSuffix` that partition publishes in the AWS SDK
/// partition metadata (`endpoints.json`): `aws-cn` `amazonaws.com.cn`, `aws-eusc`
/// `amazonaws.eu`, `aws-iso` `c2s.ic.gov`, `aws-iso-b` `sc2s.sgov.gov`, `aws-iso-e`
/// `cloud.adc-e.uk`, `aws-iso-f` `csp.hci.ic.gov` — the same suffix set the core's own
/// reading of a partition host carries (`smithy_server_runtime::virtual_host`). GovCloud
/// (`us-gov-`) publishes `amazonaws.com`, so it needs no entry.
///
/// Every prefix ends in a hyphen, so `us-iso-` cannot swallow `us-isob-` and the order of
/// the entries carries no meaning.
pub const PARTITION_DNS_SUFFIXES: [(&str, &str); 6] = [
    ("cn-", "amazonaws.com.cn"),
    ("eusc-", "amazonaws.eu"),
    ("us-iso-", "c2s.ic.gov"),
    ("us-isob-", "sc2s.sgov.gov"),
    ("us-isof-", "csp.hci.ic.gov"),
    ("eu-isoe-", "cloud.adc-e.uk"),
];

/// `https://<endpoint>` — the registry URL a `docker login` is pointed at: the endpoint this
/// emulator answers that caller's registry requests at ([`announced_registry_endpoint`]),
/// behind a scheme.
///
/// `AuthorizationData$proxyEndpoint` states the shape — "The Amazon ECR registry URL
/// format is `https://aws_account_id.dkr.ecr.region.amazonaws.com`" — a scheme followed by the
/// registry's address. Here that is the ADDRESS this emulator answered the caller at rather
/// than the address a particular registry's own socket answers at
/// (`super::registry_socket::published_registry_authority`), because the two members answer
/// different questions: this URL is handed to `docker login` by a client that has read no
/// repository yet, so it has to be an address this emulator certainly answers that caller at,
/// while a repository's URI is the address of the registry holding THAT repository.
/// Nothing is lost by the difference: the credential this URL was issued with is honoured
/// whichever of the two a client addresses, because this registry's `/v2` plane claims a
/// request whatever host it arrived on (`crate::service::registry_v2`), and the registry a
/// request is answered for is read off the address it arrived at — one registry's own socket
/// (`super::ComAmazonawsEcrAmazonec2containerregistryV20150921State::region_served_at`), a
/// registry host AWS publishes ([`dialled_registry_region`]) — or, for an address serving
/// every registry, off the credential presented.
pub fn registry_login_url(announced_endpoint: &str) -> String {
    format!("https://{announced_endpoint}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The account every registry of this emulator belongs to, which is the first label of
    /// the host AWS publishes for a registry.
    fn registry_id() -> String {
        ::engine::emulator_account_id().to_string()
    }

    #[test]
    fn a_repository_uri_is_its_registrys_address_followed_by_the_repository_name() {
        // RULE: a repository's URI is the ADDRESS its registry is served at, exactly as that
        // address was reported, followed by `/` and exactly the repository's own name — so a
        // client splits the value on the first `/`, dials the authority as it stands and asks
        // it for the name the path carries. The rows cross the address forms the core reports a
        // socket as dialable at (the loopback address it binds by default, another port of it,
        // the reserved loopback name, a bracketed IPv6 literal, an address an operator exposed
        // the port on, and one written with a trailing `/`) with the repository-name forms
        // `RepositoryName`'s pattern admits, namespaced names among them.
        let addresses = [
            ("the interface the core binds by default", "127.0.0.1:38189", "127.0.0.1:38189"),
            ("another port of that address", "127.0.0.1:9297", "127.0.0.1:9297"),
            ("the reserved loopback name", "localhost:39355", "localhost:39355"),
            ("an IPv6 loopback", "[::1]:38190", "[::1]:38190"),
            ("an address the port was exposed on", "10.4.1.9:8443", "10.4.1.9:8443"),
            ("an address written with a trailing slash", "127.0.0.1:38189/", "127.0.0.1:38189"),
        ];
        let names = ["ab", "app", "team/app", "a.b_c--d", "project-a/nginx-web-app"];
        for (case, reported, authority) in addresses {
            for name in names {
                let case = format!("{case} ({reported}), repository {name}");
                let uri = repository_uri(reported, name);
                assert_eq!(
                    uri,
                    format!("{authority}/{name}"),
                    "case {case:?}: expected the registry's address and the repository's name, \
                     got {uri:?}"
                );
                // What a container client reads off the value: the authority it dials, and the
                // repository name it asks that registry for.
                let (split, path) = uri.split_once('/').unwrap_or_else(|| {
                    panic!("case {case:?}: expected an authority and a path in {uri:?}")
                });
                assert_eq!(
                    (split, path),
                    (authority, name),
                    "case {case:?}: expected {authority:?} to be dialled for {name:?}, got \
                     {uri:?}"
                );
                // The address a client dials is one of this emulator's own, port included, and
                // never a name in a zone AWS serves its own registries in.
                assert!(
                    ::service_common::data_plane_addressing::is_host_shaped(split)
                        && !::service_common::data_plane_addressing::addresses_an_aws_endpoint(
                            split
                        ),
                    "case {case:?}: expected an address a client can dial, got {split:?}"
                );
            }
        }
    }

    #[test]
    fn an_address_of_this_emulator_names_no_registry_while_awss_own_host_reads_back() {
        // RULE: the one reading of a registry host reads the host AWS publishes back as the
        // registry its labels name, and reads no registry out of an ADDRESS — which is what
        // makes the Region a request addresses come from the address it arrived at
        // (`region_served_at`) or from the credential it presents, rather than from labels an
        // address does not carry. The rows span the address forms a published repository URI
        // carries, and the AWS-published hosts of Regions of several partitions.
        let addresses = [
            "127.0.0.1:38189",
            "127.0.0.1",
            "localhost:39355",
            "[::1]:38190",
            "10.4.1.9:8443",
        ];
        for address in addresses {
            assert!(
                registry_host_parts(address).is_none()
                    && dialled_registry_region(address).is_none(),
                "case {address:?}: an address of this emulator names no registry by its labels"
            );
        }
        let registry_id = registry_id();
        for region in ["us-east-1", "eu-west-1", "cn-north-1", "us-iso-east-1"] {
            let host = registry_host(&registry_id, region);
            let parts = registry_host_parts(&host).unwrap_or_else(|| {
                panic!("case {region:?}: expected {host:?} to read back as a registry host")
            });
            assert_eq!(
                (parts.registry_id, parts.region, parts.zone),
                (registry_id.as_str(), region, registry_dns_suffix(region)),
                "case {region:?}: expected the account, the Region and the partition suffix to \
                 read back off {host:?}"
            );
        }
    }
}
