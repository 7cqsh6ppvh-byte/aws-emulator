// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS this public registry PUBLISHES — for the registry itself and for every
//! repository in it — and the reading of a gallery host a client wrote a reference on.
//!
//! # What the two published URIs have to be
//!
//! `Registry$registryUri` is "The URI of a public registry. The URI contains a universal
//! prefix and the registry alias", and `Repository$repositoryUri` is "The URI for the
//! repository. You can use this URI for container image `push` and `pull` operations". Both
//! are therefore DIALLED: a container client opens a connection to the authority ahead of the
//! first `/` and asks it for the repository the path names. The authority AWS writes there is
//! its gallery's own universal prefix ([`GALLERY_HOST_LABELS`] over [`AWS_GALLERY_ZONE`],
//! which is [`super::GALLERY_HOST`]) — a name that resolves at the real public registry, which
//! nothing here answers for.
//!
//! So what this registry publishes keeps the SHAPE AWS publishes — the universal prefix those
//! fixed labels spell, leading the authority — over a zone and a port of THIS process
//! ([`published_gallery_authority`], over [`gallery_authority_served_at`] of the base
//! [`::smithy_server_runtime::OperationContext::endpoint`] reports — "the base URL a later
//! request addresses… Callers send normally signed requests to it"). The prefix is written over
//! the zone that address is ANNOUNCED in
//! (`service_common::data_plane_addressing::announced_zone_of_authority`: the serving host's own
//! name, or the zone RFC 6761 reserves for the loopback interface the core binds its listeners
//! on, which a resolver answers with that interface), and the address's own port is kept —
//! because that is the half of it a registry client cannot assume, this process answering on the
//! port the core bound rather than on the port a bare registry host implies.
//!
//! So a client reads the universal prefix the model documents, and what follows it leads back to
//! this process rather than to the gallery AWS serves.
//!
//! Two kinds of value are therefore never published (the sibling private registry publishes an
//! ADDRESS of this emulator for the same reason —
//! `service-com-amazonaws-ecr-amazonec2containerregistry-v20150921`'s `state::registry_socket`,
//! the socket it serves each registry at):
//!
//! * a host AWS serves — its own gallery host, a name in the zone it serves that gallery in,
//!   or any host AWS publishes an endpoint at: each resolves at genuine AWS infrastructure, so
//!   a push or a pull aimed there leaves the emulated environment carrying the credential it is
//!   holding;
//! * anything a CALLER stated. A `Host` or `Forwarded` header is the client's own claim about
//!   where it dialled, so an authority composed over one publishes a port this process never
//!   bound and tells two callers of the same registry two different addresses.
//!
//! The composition AWS documents is kept over that authority: the registry's URI is the
//! authority scoped by the registry's own alias ([`registry_uri`]) — the alias AWS "displayed
//! in both the repository URL and the image URI used in the docker pull commands" — and a
//! repository's URI is the registry's URI followed by the repository name
//! ([`repository_uri`]). So a client splits registry from repository path exactly as it does on
//! AWS and recovers the alias it needs to compose a pull reference on what it was handed.
//!
//! What is published is always an address this module's own READING recognises as this
//! emulator's ([`names_this_emulator`]), so publishing and reading cannot disagree: a container
//! reference a client composes on a URI this registry handed out is read back as naming this
//! gallery. That is what keeps a pull working: every image fetch in this tree resolves a
//! gallery reference through [`super::gallery_pull::parse_gallery_reference`], which takes an
//! address of this emulator as readily as the gallery AWS serves, so an image pushed to the URI
//! the API handed out is pulled back through a reference composed on it.
//!
//! Nothing a client reads such a URI FOR is lost: the registry alias is reported beside it
//! (`Registry$aliases`) and in the path of both URIs, and the owning account and the
//! resource's identity are reported on the very response that carries the URI
//! (`Repository$registryId`, `Repository$repositoryArn`) — those are LABELS, built from the
//! stored record, and no endpoint changes them. The URI is read per RESPONSE rather than
//! stored with the repository, so the address a reader is handed is the one this process is
//! served at while that reader holds it, and the record itself is untouched by who read it.
//!
//! # Reading a gallery host a client wrote
//!
//! A reference a client brings IN is the other side of this. It may be written on the
//! authority this registry published — an address of this process, which the reading takes as
//! this emulator's ([`names_this_emulator`], which reads the fixed labels written over such an
//! address just as readily) — or by hand on the gallery AWS serves, as a container
//! definition written for AWS spells
//! it ([`names_the_public_gallery`]), so both are read as addressing this gallery
//! ([`super::gallery_pull::parse_gallery_reference`]) and the alias segment that follows says
//! WHICH public registry the reference names.

/// The two fixed labels every ECR Public registry authority AWS publishes LEADS with, as
/// `Registry$registryUri`'s "universal prefix" spells them (`public.ecr.<dns suffix>`, the
/// authority AWS serves its public gallery at).
///
/// They are fixed text rather than anything about the account or the Region: the account
/// appears only in `Repository$registryId` and the registry's alias in the path, and a
/// public registry is global, so no Region appears in the authority at all. They are what a
/// client reads to tell a public registry URI apart from a private
/// `<account>.dkr.ecr.<region>` one, which is why a reference written on such an authority is
/// read as naming this gallery ([`names_the_public_gallery`]).
pub const GALLERY_HOST_LABELS: [&str; 2] = ["public", "ecr"];

/// The zone AWS serves its OWN public gallery in — what follows the fixed
/// [`GALLERY_HOST_LABELS`] in [`super::GALLERY_HOST`].
///
/// It is a zone nothing of this emulator is ever published in: such a name resolves to the
/// real public registry rather than to this process (see the module docs), so a reference
/// written there names the gallery AWS serves and never an address of this emulator
/// ([`names_this_emulator`]).
pub const AWS_GALLERY_ZONE: &str = "aws";

/// `public.ecr.<zone>` — a public-registry host in `zone`: the authority layout AWS publishes
/// for a public registry, with the zone left open so the one reading of such a host
/// ([`gallery_zone_of`]) and the one composer of one are inverses — the gallery AWS serves is
/// this layout over AWS's own zone ([`AWS_GALLERY_ZONE`]), and a reference a client wrote may
/// carry it over any other.
///
/// It is the layout for READING a reference written in AWS's spelling, and the one composer of
/// what this registry PUBLISHES ([`published_gallery_authority`]), which is this layout over the
/// zone the address this process is served at is announced in.
pub fn gallery_host_in_zone(zone: &str) -> String {
    let [public, ecr] = GALLERY_HOST_LABELS;
    format!("{public}.{ecr}.{zone}")
}

/// The AUTHORITY every URI this registry publishes is built on: the universal prefix
/// ([`GALLERY_HOST_LABELS`]) over the zone and the port of the address THIS emulator is SERVED
/// at ([`gallery_authority_served_at`] of the base
/// [`::smithy_server_runtime::OperationContext::endpoint`] reports).
///
/// `Registry$registryUri` is "The URI of a public registry. The URI contains a universal
/// prefix and the registry alias" and `Repository$repositoryUri` the URI "you can use for
/// container image `push` and `pull` operations", so the value carries the universal prefix a
/// client reads a public registry by, and the alias and the repository name are kept in the path
/// exactly as AWS composes them. The authority is also DIALLED — that is where the image bytes
/// are moved — so what the prefix is written over is a zone and a port of this process rather
/// than the zone AWS serves its own gallery in (see the module docs).
///
/// It is the same address for every reader and is composed from NOTHING the request states: a
/// `Host` or `Forwarded` header is the caller's own claim, and a port this process never bound
/// is an address no push reaches.
///
/// Nothing a client reads such a URI FOR is lost: the registry alias is in the path of both
/// URIs and beside them (`Registry$aliases`), and the owning account and the resource's
/// identity are reported on the very response that carries the URI (see the module docs).
pub fn published_gallery_authority(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    gallery_authority_served_at(ctx.endpoint().as_str())
}

/// The authority published by an emulator served at the base URL `served_base`: the universal
/// prefix ([`gallery_host_in_zone`]) over the zone that base's own `host[:port]` is announced in
/// (`service_common::data_plane_addressing::announced_zone_of_authority`), carrying that
/// address's own port.
///
/// The ONE composer of what this registry publishes, so the registry's URI and every
/// repository's URI carry one authority. The PORT is kept because it is the half of the address
/// a registry client cannot assume: this emulator answers on the port the core bound, not on the
/// port a bare registry host implies. The zone is the one this emulator may announce a name of
/// its own in — the serving host's own name, or the zone RFC 6761 reserves for the loopback
/// interface the core binds its listeners on, which a resolver answers with that interface — so
/// the name published leads back to this process and never to a host AWS serves.
///
/// `served_base` is the base [`::smithy_server_runtime::OperationContext::endpoint`] reports:
/// the data port's published URL while this emulator is served on one, and the base an
/// emulator served on no port reports otherwise ([`::smithy_server_runtime::UNSERVED_URL_BASE`],
/// a host RFC 6761 reserves so nothing resolves it) — which is the truth about such a
/// deployment rather than a name of AWS's own, and is read back as this emulator's
/// ([`names_this_emulator`]) exactly as a served address is. That second case is why the
/// shared reading of a served address is not called on its own: it answers `None` there, and
/// this registry publishes an authority in every deployment.
///
/// Composing is IDEMPOTENT, because the prefix is written over the address a value already
/// carries one over ([`address_under_the_universal_prefix`]): a client that dials what it was
/// handed is published that very authority again rather than one prefix deeper.
pub fn gallery_authority_served_at(served_base: &str) -> String {
    use ::service_common::data_plane_addressing as addressing;

    let served = addressing::served_endpoint_authority(served_base).unwrap_or_else(|| {
        addressing::url_authority(served_base)
            .trim_end_matches('/')
            .to_string()
    });
    let zone = addressing::announced_zone_of_authority(address_under_the_universal_prefix(&served));
    // AWS's own gallery zone is never announced, whatever this process is served at: a name
    // there resolves at the real public registry rather than here.
    let zone = match zone.eq_ignore_ascii_case(AWS_GALLERY_ZONE) {
        true => addressing::LOOPBACK_ZONE.to_string(),
        false => zone,
    };
    let host = gallery_host_in_zone(&zone);
    match addressing::addressed_port(Some(&served)) {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

/// The host `authority` names UNDER every universal prefix it leads with — the address those
/// fixed labels were written over ([`gallery_zone_of`] applied until none is left), and the
/// host itself for an authority that leads with none.
///
/// What makes the reading of an arriving reference one question: a reference a client wrote on
/// a public-registry authority is judged by the address those labels stand over
/// ([`names_this_emulator`]), so a caller that composed the fixed labels over an address of
/// this process is talking to this gallery.
/// Any `:port` belongs to the address rather than to the name and is removed with it
/// (`service_common::data_plane_addressing::host_only`).
fn address_under_the_universal_prefix(authority: &str) -> &str {
    let mut host = ::service_common::data_plane_addressing::host_only(authority);
    // Each reading strips at least the two fixed labels, so the walk is bounded by the host's
    // own length rather than by how deeply a caller wrote them.
    while let Some(zone) = gallery_zone_of(host) {
        host = zone;
    }
    host
}

/// The zone a public-registry authority is served in — what follows the fixed
/// [`GALLERY_HOST_LABELS`] — and `None` for an authority that does not lead with them, which
/// names no public registry.
///
/// The ONE reading of such an authority, and the inverse of the one composer of one
/// ([`gallery_host_in_zone`]): the gallery AWS serves and one a client wrote in a zone of its
/// own differ only in that zone, so both read back as naming a public registry.
///
/// Any `:port` belongs to the address rather than to the name and is removed first
/// (`service_common::data_plane_addressing::host_only`); the labels are compared without
/// regard to case, as a host is.
pub fn gallery_zone_of(authority: &str) -> Option<&str> {
    let mut rest = ::service_common::data_plane_addressing::host_only(authority);
    for fixed in GALLERY_HOST_LABELS {
        let (label, tail) = rest.split_once('.')?;
        if !label.eq_ignore_ascii_case(fixed) {
            return None;
        }
        rest = tail;
    }
    (!rest.is_empty()).then_some(rest)
}

/// Whether `authority` names an ECR Public registry: an authority leading with the fixed
/// [`GALLERY_HOST_LABELS`] over a zone ([`gallery_zone_of`]).
///
/// The gallery AWS serves ([`super::GALLERY_HOST`]) is such a name, which is what lets a
/// container reference a client wrote BY HAND — the form a container definition written for
/// AWS carries — be read as addressing this gallery
/// ([`super::gallery_pull::parse_gallery_reference`]) — the alias segment that
/// follows then says WHICH public registry it names, and only this registry's own alias is
/// answered.
pub fn names_the_public_gallery(authority: &str) -> bool {
    gallery_zone_of(authority).is_some()
}

/// `<authority>/<registry alias>` — `Registry$registryUri`, "The URI of a public registry. The
/// URI contains a universal prefix and the registry alias": the authority this registry is
/// published on (composed by [`published_gallery_authority`], the address this process answers
/// on) scoped by the account's primary alias, which is what makes the value name WHICH public
/// registry a client is talking to.
pub fn registry_uri(gallery_authority: &str, registry_alias: &str) -> String {
    format!(
        "{}/{registry_alias}",
        gallery_authority.trim_end_matches('/')
    )
}

/// `<registry URI>/<repository name>` — the URI a client pushes the repository
/// `repository_name` to and pulls it from.
///
/// The repository's own name is appended to the registry's URI exactly as AWS appends it,
/// including any `a/b/c` namespacing the modelled `RepositoryName` pattern admits, so a
/// client composes the same tag, digest or registry path on what it was handed.
pub fn repository_uri(registry_uri: &str, repository_name: &str) -> String {
    format!("{registry_uri}/{repository_name}")
}

/// Whether `host` — a `host[:port]`, with or without a universal prefix written over it —
/// names an address THIS emulator answers on, which is what the authority every URI this
/// registry publishes stands over ([`published_gallery_authority`]).
///
/// This is the READING side of the publishing above, and it exists because the two have to
/// agree: a container reference a client composes on a `repositoryUri` it was handed carries
/// the authority this registry published itself at, so the reading of such a reference
/// ([`super::gallery_pull::parse_gallery_reference`]) recognises that address as naming this
/// gallery. Without it a client that pushed to the URI the API gave it would be told the
/// registry knows nothing about the reference it was handed.
///
/// Every reading is the tree's own, and each is an address this emulator really answers on:
/// the LOOPBACK interface the core binds its listeners on
/// (`service_common::data_plane_addressing::names_the_loopback_interface`, which admits every
/// spelling of that interface and every name under the zone RFC 6761 reserves for it), the
/// host of the base this emulator reports while it is served on no
/// port at all ([`::smithy_server_runtime::UNSERVED_URL_BASE`], a name RFC 6761 reserves so
/// nothing resolves it), and the interface an operator bound this emulator on
/// ([`::emulator_server::bind_address_from_env`]) — the last only when that bind names ONE
/// address, since a wildcard bind names every interface and so says nothing about which
/// registry a reference addresses. That last point is why
/// `service_common::data_plane_addressing::host_names_the_bound_interface` is not the reading
/// here: it admits ANY host on a wildcard bind, which is right for deciding whether a request
/// reached a socket of this emulator and wrong for deciding whose registry a reference names.
///
/// Any `:port` is removed first ([`::service_common::data_plane_addressing::host_only`]): a
/// client may have dialled this emulator's own socket and written its port into a reference,
/// and it is the host that says whose registry a reference addresses.
pub fn names_this_emulator(host: &str) -> bool {
    // A PUBLIC-REGISTRY authority is an address of this emulator exactly when the zone it is
    // served in is one — the fixed labels written over an address of this emulator
    // ([`address_under_the_universal_prefix`]) — while the gallery AWS serves and any other
    // registry's name are served in a zone that names nothing here.
    let host = address_under_the_universal_prefix(host);
    if ::service_common::data_plane_addressing::names_the_loopback_interface(host) {
        return true;
    }
    let unserved = ::service_common::data_plane_addressing::url_authority(
        ::smithy_server_runtime::UNSERVED_URL_BASE,
    );
    if host.eq_ignore_ascii_case(unserved) {
        return true;
    }
    let Ok(bound) = ::emulator_server::bind_address_from_env() else {
        return false;
    };
    !bound.is_unspecified()
        && host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<::std::net::IpAddr>()
            .is_ok_and(|named| named == bound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{default_registry_alias, GALLERY_HOST};

    /// The alias this emulator's registry is assigned, which the composition rows scope a
    /// registry URI by.
    fn alias() -> String {
        default_registry_alias(::engine::EMULATOR_ACCOUNT_ID)
    }

    #[test]
    fn the_gallery_aws_serves_is_named_by_the_fixed_labels_and_its_own_zone() {
        // The host AWS publishes the gallery at is the fixed prefix over AWS's own zone, so
        // the one reading of such an authority recognises it.
        let [public, ecr] = GALLERY_HOST_LABELS;
        assert_eq!(
            gallery_zone_of(GALLERY_HOST),
            Some(AWS_GALLERY_ZONE),
            "expected {GALLERY_HOST:?} to lead with {public}.{ecr}. and name its own zone"
        );
        assert!(
            names_the_public_gallery(GALLERY_HOST),
            "expected {GALLERY_HOST:?} to name a public registry"
        );
        // The one composer of such a host and the one reading of it are inverses, so the
        // gallery AWS serves is recognised however it is spelled.
        assert_eq!(
            gallery_host_in_zone(AWS_GALLERY_ZONE),
            GALLERY_HOST,
            "expected the composer to spell the gallery AWS serves"
        );
        // It is NOT an address this emulator answers on, so no URI is published there.
        assert!(
            !names_this_emulator(GALLERY_HOST),
            "expected {GALLERY_HOST:?} to name no address of this emulator"
        );
    }

    #[test]
    fn an_authority_that_names_no_public_registry_is_told_from_one_that_does() {
        // The rows span the authorities a container reference can carry: the gallery AWS
        // serves, another registry altogether, an Amazon ECR private registry host, and the
        // prefix written without a zone behind it.
        let cases: [(&str, bool); 8] = [
            (GALLERY_HOST, true),
            ("PUBLIC.ECR.AWS", true),
            ("public.ecr.gallery.example", true),
            ("public.ecr.aws:443", true),
            ("public.ecr.", false),
            ("public.ecr", false),
            ("000000000000.dkr.ecr.us-east-1.amazonaws.com", false),
            ("quay.io", false),
        ];
        for (authority, expected) in cases {
            let named = names_the_public_gallery(authority);
            assert_eq!(
                named, expected,
                "case {authority:?}: expected names_the_public_gallery to be {expected}, got \
                 {named}"
            );
        }
    }

    #[test]
    fn an_address_this_emulator_answers_on_is_told_from_one_it_does_not() {
        // The rows span the hosts a reference a client brings in can carry — the loopback
        // forms a core listener admits, with and without a port, the base the emulator reports
        // while it is served on no port at all, and those same addresses with the universal
        // prefix written over them — against the registry hosts a reference names instead: the
        // gallery AWS serves, a public-registry name served in somebody else's zone, another
        // registry altogether, and an Amazon ECR private registry host.
        let cases: [(&str, bool); 14] = [
            ("127.0.0.1:9297", true),
            ("127.0.0.1", true),
            ("127.3.2.1:8443", true),
            ("localhost:39355", true),
            ("[::1]:9297", true),
            ("emulator.invalid", true),
            ("public.ecr.localhost:9297", true),
            ("PUBLIC.ECR.LOCALHOST", true),
            ("public.ecr.emulator.invalid", true),
            (GALLERY_HOST, false),
            ("public.ecr.gallery.example", false),
            ("quay.io", false),
            ("000000000000.dkr.ecr.us-east-1.amazonaws.com", false),
            ("10.1.2.3:5000", false),
        ];
        for (host, expected) in cases {
            let answered = names_this_emulator(host);
            assert_eq!(
                answered, expected,
                "case {host:?}: expected names_this_emulator to be {expected}, got {answered}"
            );
        }
    }

    #[test]
    fn no_address_aws_serves_is_ever_published() {
        // RULE: the universal prefix is written over a zone of THIS process, so no address AWS
        // serves can be published — none of them is an endpoint of this process, and a push
        // aimed at one leaves the emulated environment. The rows span the bases this emulator
        // can be served at: the socket the core binds, a loopback name on another port, the
        // base an emulator served on no port reports, and a base spelling the gallery AWS
        // serves itself — none of which can be published as a host AWS serves.
        let aws_addresses = [
            GALLERY_HOST.to_string(),
            gallery_host_in_zone(AWS_GALLERY_ZONE),
            gallery_host_in_zone(&format!("gallery.{AWS_GALLERY_ZONE}")),
            "api.ecr-public.us-east-1.amazonaws.com".to_string(),
            "api.ecr-public.us-east-1.api.aws".to_string(),
        ];
        let gallery_base = format!("https://{GALLERY_HOST}");
        let served_bases = [
            "https://127.0.0.1:9297",
            "https://localhost:39355",
            ::smithy_server_runtime::UNSERVED_URL_BASE,
            gallery_base.as_str(),
            "https://api.ecr-public.us-east-1.amazonaws.com",
        ];
        for served_base in served_bases {
            let published = gallery_authority_served_at(served_base);
            for aws in &aws_addresses {
                assert_ne!(
                    &published, aws,
                    "case {served_base:?}: expected no address AWS serves, got {published:?}"
                );
            }
            assert!(
                !::service_common::data_plane_addressing::addresses_an_aws_endpoint(&published)
                    && gallery_zone_of(&published)
                        .is_none_or(|zone| !zone.eq_ignore_ascii_case(AWS_GALLERY_ZONE)),
                "case {served_base:?}: expected no address AWS serves, got {published:?}"
            );
        }
        // The gallery AWS serves is exactly the fixed labels over its own zone, which is what
        // the reading side recognises a hand-written reference by.
        assert_eq!(
            gallery_host_in_zone(AWS_GALLERY_ZONE),
            GALLERY_HOST,
            "expected the composer over AWS's own zone to spell the gallery AWS serves"
        );
    }

    #[test]
    fn a_public_registry_name_reads_back_as_the_zone_it_was_composed_over() {
        // The READING side's inverse pair, which is what lets a reference a client wrote BY
        // HAND on a public-registry authority be recognised: the one composer of such a host
        // and the one reading of one answer each other. The rows span the zones such a name
        // can carry — AWS's own gallery zone, a zone of an operator's own, the loopback zone,
        // and a zone that merely carries those labels further in.
        let cases: [&str; 4] = [
            AWS_GALLERY_ZONE,
            "gallery.internal.example",
            ::service_common::data_plane_addressing::LOOPBACK_ZONE,
            "gallery.public.ecr.example",
        ];
        for zone in cases {
            let composed = gallery_host_in_zone(zone);
            assert_eq!(
                gallery_zone_of(&composed).map(str::to_string),
                Some(zone.to_string()),
                "case {zone:?}: expected {composed:?} to read back as {zone:?}"
            );
            assert!(
                names_the_public_gallery(&composed),
                "case {zone:?}: expected {composed:?} to name a public registry"
            );
        }
    }

    #[test]
    fn a_repository_uri_extends_the_registry_uri_it_is_held_in() {
        // The rows span what the composition generalises over: the authorities this service
        // publishes — the address this emulator is served at, in the forms that address takes
        // (the socket the core binds, a loopback name on another port, the IPv6 loopback
        // literal, the base reported while this emulator is served on no port, an address with
        // no port at all) — crossed with the repository-name forms the modelled
        // `RepositoryName` pattern admits.
        let endpoints = [
            gallery_authority_served_at("https://127.0.0.1:9297"),
            gallery_authority_served_at("https://localhost:39355"),
            gallery_authority_served_at("https://[::1]:38001"),
            gallery_authority_served_at(::smithy_server_runtime::UNSERVED_URL_BASE),
            gallery_authority_served_at("https://127.0.0.1"),
        ];
        let names = ["ab", "nginx", "team.app", "project-a/nginx-web-app"];
        let alias = alias();
        for authority in &endpoints {
            let authority = authority.as_str();
            let registry = registry_uri(authority, &alias);
            assert_eq!(
                registry,
                format!("{authority}/{alias}"),
                "case {authority:?}: expected the registry URI to be the published authority \
                 scoped by the alias, got {registry:?}"
            );
            for name in names {
                let uri = repository_uri(&registry, name);
                let case = format!("{authority} {name}");
                assert_eq!(
                    uri,
                    format!("{registry}/{name}"),
                    "case {case:?}: expected the repository URI under the registry URI, got \
                     {uri:?}"
                );
                // The authority half is what a client DIALS, and the rest is the path it
                // extends: the alias that says which public registry holds the repository,
                // then the repository's own name.
                let (dialled, path) = uri
                    .split_once('/')
                    .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no path"));
                assert_eq!(
                    dialled, authority,
                    "case {case:?}: expected the published authority as the dialled one, got \
                     {dialled:?}"
                );
                assert!(
                    names_this_emulator(dialled),
                    "case {case:?}: expected an address of this emulator, got {dialled:?}"
                );
                assert_eq!(
                    path,
                    format!("{alias}/{name}"),
                    "case {case:?}: expected the alias-scoped repository path, got {path:?}"
                );
            }
        }
    }

    #[test]
    fn every_published_authority_is_the_universal_prefix_over_an_address_of_this_emulator() {
        // RULE: the authority published to a call leads with the universal prefix AWS leads a
        // public-registry authority with, written over the zone the address THIS process is
        // served at is announced in — the authority of the base `OperationContext::endpoint`
        // reports — carrying that address's own port, and composed from nothing the call itself
        // states.
        //
        // The rows span the forms that base takes: the socket the core binds, a loopback name
        // on a port a caller cannot predict, the bracketed IPv6 loopback literal, a base
        // written with a trailing slash, a base naming no scheme at all, the base an
        // emulator served on no port at all reports, and a base already carrying the prefix.
        let unserved = ::service_common::data_plane_addressing::url_authority(
            ::smithy_server_runtime::UNSERVED_URL_BASE,
        );
        let loopback = ::service_common::data_plane_addressing::LOOPBACK_ZONE;
        let rows: [(&str, String); 7] = [
            (
                "https://127.0.0.1:9297",
                format!("{}:9297", gallery_host_in_zone(loopback)),
            ),
            (
                "https://localhost:39355",
                format!("{}:39355", gallery_host_in_zone(loopback)),
            ),
            (
                "https://[::1]:38001",
                format!("{}:38001", gallery_host_in_zone(loopback)),
            ),
            (
                "https://127.0.0.1:9297/",
                format!("{}:9297", gallery_host_in_zone(loopback)),
            ),
            (
                "127.0.0.1:9297",
                format!("{}:9297", gallery_host_in_zone(loopback)),
            ),
            (
                ::smithy_server_runtime::UNSERVED_URL_BASE,
                gallery_host_in_zone(unserved),
            ),
            (
                "https://public.ecr.localhost:9297",
                format!("{}:9297", gallery_host_in_zone(loopback)),
            ),
        ];
        for (served_base, expected) in rows {
            let published = gallery_authority_served_at(served_base);
            assert_eq!(
                published, expected,
                "case {served_base:?}: expected the published authority {expected:?}, got \
                 {published:?}"
            );
            // It is an ADDRESS and nothing else — the form a client dials — it leads with the
            // universal prefix a client reads a public registry by, and it reads back as this
            // emulator's, so a reference composed on it resolves to this gallery.
            assert!(
                ::service_common::data_plane_addressing::is_host_shaped(&published)
                    && !published.contains('/')
                    && !published.contains('@'),
                "case {served_base:?}: expected a host[:port] a client can dial, got \
                 {published:?}"
            );
            assert!(
                names_the_public_gallery(&published),
                "case {served_base:?}: expected the universal prefix on {published:?}"
            );
            assert!(
                names_this_emulator(&published),
                "case {served_base:?}: expected an address of this emulator, got {published:?}"
            );
            // The port is kept whole, because that is the half of the address a registry
            // client cannot assume.
            assert_eq!(
                ::service_common::data_plane_addressing::addressed_port(Some(&published)),
                ::service_common::data_plane_addressing::addressed_port(Some(
                    ::service_common::data_plane_addressing::url_authority(served_base)
                        .trim_end_matches('/')
                )),
                "case {served_base:?}: expected the port this emulator is served on, got \
                 {published:?}"
            );
            // Composing is idempotent: the authority published is itself the authority of a
            // base naming it, so a client that dials what it was handed is published the very
            // same address again rather than one prefix deeper.
            let again = gallery_authority_served_at(&published);
            assert_eq!(
                again, published,
                "case {served_base:?}: expected {published:?} to be published again, got \
                 {again:?}"
            );
        }
        // An operator that bound a routable address is published the prefix over the zone that
        // address is announced in — an IP literal names no zone of its own, so the name stands
        // over the interface the core binds its listeners on — and that bind's own port.
        let bound = gallery_authority_served_at("https://10.1.2.3:9297");
        assert_eq!(
            bound,
            format!("{}:9297", gallery_host_in_zone(loopback)),
            "case \"a routable bind\": expected the universal prefix over the zone this \
             emulator announces a name of its own in, got {bound:?}"
        );
    }
}
