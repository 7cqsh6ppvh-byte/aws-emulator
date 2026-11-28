// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS this public registry PUBLISHES — for the registry itself and for every
//! repository in it — and the reading of a gallery host a client wrote a reference on.
//!
//! # What the two published URIs have to be
//!
//! `Registry$registryUri` is "The URI of a public registry. The URI contains a universal
//! prefix and the registry alias", and `Repository$repositoryUri` is "The URI for the
//! repository. You can use this URI for container image `push` and `pull` operations". So
//! each is read two ways at once: a container client DIALS it to move image bytes, and a
//! client PARSES it for the registry that holds the repository and composes a tag or a digest
//! on it.
//!
//! DIALLING is what decides the authority: the value has to lead a client back to THIS
//! process, so the authority each URI carries is the endpoint this emulator answers that
//! caller's gallery requests at ([`published_gallery_authority`]), host and port whole — the
//! address the API the client is already talking to is reached at. An address of this process
//! is what a connection opened to it reaches, and a port is part of that address whenever the
//! emulator is served on one, so a `docker push` to the URI the API handed out reaches the
//! repository it names rather than a socket nothing listens on. The private registry's
//! `Repository$repositoryUri` is published on the same reading, so the two registries of this
//! tree publish one kind of value.
//!
//! The fixed `public.ecr.` labels AWS leads its own gallery's authority with
//! ([`GALLERY_HOST_LABELS`], `Registry$registryUri`'s "universal prefix") are therefore not
//! written over a zone of this emulator: `public.ecr.aws` resolves at the real public registry
//! and may never be published, and the same labels over a zone of this machine
//! (`public.ecr.localhost`) resolve NOWHERE — a stock resolver answers `localhost` itself and
//! not a subdomain of it — so such an authority is one no container client can open a
//! connection to, which is the one thing a URI the model says to `push` and `pull` with may
//! not be. The labels remain the READING of a reference a client wrote by hand
//! ([`names_the_public_gallery`]), so a container definition written for AWS still addresses
//! this gallery; it is only the PUBLISHED authority that is the dialable one.
//!
//! The composition AWS documents is kept on that authority: the registry's URI is the
//! authority scoped by the registry's own alias ([`registry_uri`]) — "a universal prefix and
//! the registry alias" — and a repository's URI is the registry's URI followed by the
//! repository name ([`repository_uri`]). So a client that PARSES the value still splits
//! registry from repository path exactly as it does on AWS, and the alias segment says which
//! public registry holds the repository.
//!
//! An emulator served on NO port at all is one caller that reading has no address for:
//! what this process reports for itself is then the unserved base, which no client can dial
//! either; so is a caller whose only address is one this emulator does not answer on — a host
//! AWS publishes its OWN endpoints at, or one in the zone AWS serves its own gallery in, where
//! a connection would reach genuine AWS rather than this process. Such a caller is published
//! the registry's own NAME instead — the fixed labels over the zone this emulator may announce
//! a name of its own in ([`announced_gallery_zone`]): the loopback zone RFC 6761 reserves for
//! the interface the core binds its listeners on, or the name an operator serves this process
//! under. Nothing dialable is lost, and a reader still takes a public registry out of the
//! authority.
//!
//! What is published is therefore always an address this module's own READING recognises as
//! this emulator's ([`names_this_emulator`], [`names_the_public_gallery`]), so publishing and
//! reading cannot disagree: a container reference a client composes on a URI this registry
//! handed out is read back as naming this gallery. The zone AWS serves its OWN gallery in
//! ([`AWS_GALLERY_ZONE`], which [`super::GALLERY_HOST`] is the fixed labels over) is therefore
//! never published, and neither is a zone AWS publishes its own endpoints in: a name under
//! either resolves to the real public registry or to other genuine AWS infrastructure rather
//! than to the machine this emulator runs on.
//!
//! Nothing a client reads such a URI FOR is lost: the registry alias is reported beside it
//! (`Registry$aliases`) and in the path of both URIs, and the owning account and the
//! resource's identity are reported on the very response that carries the URI
//! (`Repository$registryId`, `Repository$repositoryArn`) — those are LABELS, built from the
//! stored record, and no endpoint changes them. The URI is read per RESPONSE rather than
//! stored with the repository, so the address a reader is handed is the one that reader can
//! reach, while the record itself is untouched by who read it.
//!
//! # Reading a gallery host a client wrote
//!
//! A reference a client brings IN is the other side of this. It may be written on the
//! authority this registry published — an address of this emulator ([`names_this_emulator`])
//! — or by hand on the gallery AWS serves, as a container definition written for AWS spells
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
/// It is a zone this emulator must never publish a name in: such a name resolves to the real
/// public registry rather than to this process (see the module docs), so an endpoint served
/// there is read as naming no endpoint of this emulator ([`answers_gallery_requests_at`]).
pub const AWS_GALLERY_ZONE: &str = "aws";

/// `public.ecr.<zone>` — a public-registry host in `zone`: the authority layout AWS publishes
/// for a public registry, with the zone left open so the one reading of such a host
/// ([`gallery_zone_of`]) and the one composer of one are inverses — the gallery AWS serves is
/// this layout over AWS's own zone ([`AWS_GALLERY_ZONE`]), and a reference a client wrote may
/// carry it over any other.
pub fn gallery_host_in_zone(zone: &str) -> String {
    let [public, ecr] = GALLERY_HOST_LABELS;
    format!("{public}.{ecr}.{zone}")
}

/// The AUTHORITY every URI this registry publishes is built on: the endpoint this emulator
/// answers THIS caller's gallery requests at ([`answered_gallery_endpoint`]), host and port
/// whole — the address a container client opens a connection to.
///
/// `Repository$repositoryUri` is the URI "you can use for container image `push` and `pull`
/// operations", so the authority a client splits off it is the one it DIALS: an address of
/// this process is what a connection opened to it reaches, and a port is part of that address
/// whenever this emulator is served on one. That is the same reading this tree states for the
/// private registry's `Repository$repositoryUri`
/// (`service_com_amazonaws_ecr_amazonec2containerregistry_v20150921`'s
/// `published_repository_authority`), so the two registries publish one kind of value.
///
/// The `public.ecr.` labels AWS leads its own gallery's authority with
/// ([`GALLERY_HOST_LABELS`], `Registry$registryUri`'s "universal prefix") are not written over
/// a zone of this emulator, because the name that produces resolves NOWHERE: a stock resolver
/// answers only `localhost` itself, not a subdomain of it, so `public.ecr.<zone>` is an
/// authority no `docker push` can reach — and an address a client cannot reach is the one
/// thing a URI the model says to push and pull with may not carry. The labels are still what
/// a reference a client writes BY HAND is READ with ([`names_the_public_gallery`]), so a
/// container definition written for AWS keeps working; it is only the PUBLISHED authority that
/// is the dialable one.
///
/// An emulator served on NO port at all is the one case that reading has no address to give:
/// what it reports for itself is the unserved base
/// ([`::smithy_server_runtime::UNSERVED_URL_BASE`], a name RFC 6761 reserves so that nothing
/// resolves it), which no client can dial either way; and an endpoint this emulator does not
/// answer on ([`names_this_emulator`]) is an address no client reaches THIS process at. Such a
/// caller is published the registry's OWN NAME instead — the fixed labels over the zone this
/// emulator announces its own names in ([`announced_gallery_zone`]) — so a reader still takes a
/// public registry out of the authority, in a zone that resolves no further than this process.
///
/// Nothing a client reads such a URI FOR is lost either way: the registry alias is in the path
/// of both URIs and beside them (`Registry$aliases`), and the owning account and the
/// resource's identity are reported on the very response that carries the URI (see the module
/// docs).
pub fn published_gallery_authority(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    published_authority_at(&answered_gallery_endpoint(ctx))
}

/// The authority published to a caller this emulator answers at `answered_endpoint`
/// ([`published_gallery_authority`]) — that endpoint itself, and the registry's own name for an
/// endpoint that is no address of this process.
///
/// The endpoint is published only when the READING side of this module recognises it as an
/// address this emulator answers on ([`names_this_emulator`]), so publishing and reading cannot
/// disagree: a container reference a client composes on a URI this registry published is read
/// back as naming this gallery ([`super::gallery_pull::parse_gallery_reference`]). That is also
/// what keeps every address AWS serves out of a published URI — the gallery's own name and
/// every host AWS publishes its endpoints at name no address of this process.
///
/// Two endpoints are published the NAME instead: one this emulator does not answer on, which
/// is the address it is served at for a caller that reached no usable endpoint of its own; and
/// the unserved base this process reports while it is served on no port at all
/// ([`::smithy_server_runtime::UNSERVED_URL_BASE`], a name RFC 6761 reserves so that nothing
/// resolves it), which no client can dial either way.
fn published_authority_at(answered_endpoint: &str) -> String {
    let unserved = ::service_common::data_plane_addressing::url_authority(
        ::smithy_server_runtime::UNSERVED_URL_BASE,
    );
    let dialable = !answered_endpoint.eq_ignore_ascii_case(unserved)
        && names_this_emulator(answered_endpoint);
    if dialable {
        return answered_endpoint.to_string();
    }
    gallery_host_in_zone(&announced_zone_at(answered_endpoint))
}

/// The DNS ZONE this service writes a public-registry name it publishes over, for the caller
/// `ctx`: the zone of the endpoint this gallery answers that caller at
/// ([`answered_gallery_endpoint`]), read through the tree's one statement of which zone this
/// emulator may announce a name of its own in
/// ([`::service_common::data_plane_addressing::announced_zone_of_authority`]).
///
/// It is read for the ONE caller that is published a registry NAME rather than an address —
/// the one this emulator is served on no port at all for ([`published_authority_at`]).
///
/// That reading answers the loopback zone RFC 6761 reserves for the interface the core binds
/// its listeners on — for a process reached at an address literal or at a host AWS publishes
/// its own endpoints at — and the operator's own name for a process reached under one. So the
/// public-registry host composed over it names a public registry AND a zone that leads back to
/// this process, while no name in a zone AWS serves is ever published: such a name resolves at
/// the real public registry, which would send the next push or pull out of the emulated
/// environment carrying the credential it is holding.
///
/// The zone AWS serves its own gallery in ([`names_an_aws_gallery_zone`]) is held out on top of
/// that reading, because a public-registry name is composed over the zone rather than under it:
/// the fixed labels written over AWS's own zone spell the gallery AWS serves
/// ([`super::GALLERY_HOST`]) itself, so a process served under a name there announces the
/// loopback zone instead.
///
/// A zone that is ITSELF a public-registry name — an endpoint an operator serves this process
/// under, or a URI this registry published, written as the address again — has those fixed
/// labels taken off it first ([`zone_under_any_gallery_prefix`]), so composing a name over the
/// zone is idempotent: this composer and its one reading ([`gallery_zone_of`], which
/// [`names_this_emulator`] strips with the same walk) stay inverses however often the prefix
/// was written.
pub fn announced_gallery_zone(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    announced_zone_at(&answered_gallery_endpoint(ctx))
}

/// [`announced_gallery_zone`] for the endpoint this emulator answers a caller at, which is
/// what the publisher reads it off ([`published_authority_at`]).
fn announced_zone_at(answered_endpoint: &str) -> String {
    let announced =
        ::service_common::data_plane_addressing::announced_zone_of_authority(answered_endpoint);
    let zone = zone_under_any_gallery_prefix(&announced);
    match names_an_aws_gallery_zone(zone) {
        true => ::service_common::data_plane_addressing::LOOPBACK_ZONE.to_string(),
        false => zone.to_string(),
    }
}

/// `zone` with every public-registry prefix written over it removed ([`gallery_zone_of`],
/// applied until the name carries none) — the zone a public-registry name is composed over
/// ([`announced_gallery_zone`]).
///
/// A name already carrying the fixed labels is a name this registry published, and publishing
/// over it again would nest them (`public.ecr.public.ecr.<zone>`), which no client splits as
/// AWS's value. Each pass strips at least two labels, so the walk is bounded by the name's own
/// length rather than by how deeply a caller wrote them — the same walk the reading side takes
/// ([`names_this_emulator`]).
fn zone_under_any_gallery_prefix(zone: &str) -> &str {
    let mut rest = zone;
    while let Some(inner) = gallery_zone_of(rest) {
        rest = inner;
    }
    rest
}

/// Whether `zone` is the one AWS serves its own public gallery in ([`AWS_GALLERY_ZONE`]) or a
/// name inside it — the zone this service may never write a public-registry name over
/// ([`announced_gallery_zone`]).
///
/// Compared without regard to case, as a host is; the leading dot of the inner case is what
/// keeps a zone merely ENDING in those letters from being read as a name inside it.
fn names_an_aws_gallery_zone(zone: &str) -> bool {
    let zone = zone.to_ascii_lowercase();
    zone == AWS_GALLERY_ZONE || zone.ends_with(&format!(".{AWS_GALLERY_ZONE}"))
}

/// The endpoint this emulator answers THIS caller's gallery requests at, whose zone every
/// published public-registry name is written over ([`announced_gallery_zone`]).
///
/// Two endpoints can satisfy that (see the module docs): the endpoint the CALLER reached this
/// emulator on, whenever this gallery answers a request addressed there
/// ([`answers_gallery_requests_at`]), and otherwise the address this emulator is served at.
fn answered_gallery_endpoint(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    let parts = ctx.parts();
    ::service_common::data_plane_addressing::addressed_host(
        &parts.uri.to_string(),
        parts
            .headers
            .get(::http::header::HOST)
            .and_then(|value| value.to_str().ok()),
    )
    .filter(|reached| answers_gallery_requests_at(reached))
    .unwrap_or_else(|| {
        ::service_common::data_plane_addressing::emulator_endpoint_authority(ctx)
    })
}

/// Whether a gallery request addressed to `reached` — the `host[:port]` a caller stated — is
/// one THIS emulator answers, which is what makes that endpoint the one every published URI is
/// built on ([`published_gallery_authority`]).
///
/// Three readings, each the tree's own:
///
/// * it has to be an ADDRESS at all
///   (`service_common::data_plane_addressing::is_host_shaped`), so nothing a caller wrote that
///   is not a `host[:port]` reaches a URI this service publishes;
/// * it must name no SERVICE
///   (`service_common::data_plane_addressing::names_a_service`): a host the front door
///   resolves to a service routes there, so the address is of no use to a registry client —
///   which is also what keeps the gallery AWS serves ([`super::GALLERY_HOST`], whose first
///   label that reader takes) and every endpoint host AWS publishes out of every URI this
///   registry publishes;
/// * and it must be an address this emulator really answers on ([`names_this_emulator`]) —
///   its loopback interface in any spelling, the base it reports while it is served on no
///   port, or the single interface an operator bound it on. That is the READING side of the
///   publishing, so the two cannot disagree: a container reference a client composes on a
///   URI this registry published is recognised as naming this gallery
///   ([`super::gallery_pull::parse_gallery_reference`]). An address outside it — a routable
///   literal a caller reached a wildcard bind by, say — has the address this emulator is
///   served at published instead.
pub fn answers_gallery_requests_at(reached: &str) -> bool {
    use ::service_common::data_plane_addressing as addressing;

    addressing::is_host_shaped(reached)
        && !addressing::names_a_service(reached)
        && names_this_emulator(reached)
}

/// The zone a public-registry authority is served in — what follows the fixed
/// [`GALLERY_HOST_LABELS`] — and `None` for an authority that does not lead with them, which
/// names no public registry.
///
/// The ONE reading of such an authority, and the inverse of the one composer of one
/// ([`gallery_host_in_zone`]): the authority this registry publishes and one a client wrote
/// in a zone of its own differ only in that zone, so both read back as naming a public
/// registry.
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

/// `<authority>/<registry alias>` — `Registry$registryUri`, "a universal prefix and the
/// registry alias": the authority this registry is published on (read with
/// [`published_gallery_authority`]) scoped by the account's primary alias.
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

/// Whether `host` — a `host[:port]` — names an address THIS emulator answers on, which is
/// the authority every URI this registry publishes is built on
/// ([`published_gallery_authority`]).
///
/// This is the READING side of the publishing above, and it exists because the two have to
/// agree: a container reference a client composes on a `repositoryUri` it was handed carries
/// the address this registry published itself at, so the reading of such a reference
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
    let mut host = ::service_common::data_plane_addressing::host_only(host);
    // A PUBLIC-REGISTRY authority is an address of this emulator exactly when the zone it is
    // served in is one — the fixed labels written over an address of this emulator — while the
    // gallery AWS serves and any other registry's name are served in a zone that names
    // nothing here. Each reading strips at least the two fixed labels, so the walk is bounded
    // by the host's own length rather than by how deeply a caller wrote those labels.
    while let Some(zone) = gallery_zone_of(host) {
        host = zone;
    }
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
        assert!(
            !answers_gallery_requests_at(GALLERY_HOST),
            "expected {GALLERY_HOST:?} to be answered by AWS rather than by this emulator"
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
        // The rows span the hosts a published URI can carry — the loopback forms a core
        // listener admits, with and without a port, the base the emulator reports while it is
        // served on no port at all, and the public-registry authorities this service announces
        // over each of those zones — against the registry hosts a reference names instead: the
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
    fn an_endpoint_this_gallery_answers_on_is_told_from_one_it_does_not() {
        // RULE's reading side: which endpoint a published URI may be built on.
        // The rows span the endpoints a request can arrive on: the emulator's own socket and
        // loopback names, against this service's own AWS endpoint host, another zone AWS
        // publishes its endpoints in, the gallery AWS serves, a public-registry name in
        // another zone, a host whose first label names a service, a routable literal a caller
        // reached a wildcard bind by (an address the reading side does not recognise, so no
        // URI is published on it), and a value that is no address at all.
        let cases: [(&str, bool); 11] = [
            ("127.0.0.1:9297", true),
            ("localhost:39355", true),
            ("[::1]:38001", true),
            ("127.0.0.1", true),
            ("api.ecr-public.us-east-1.amazonaws.com", false),
            ("api.ecr-public.us-east-1.api.aws", false),
            (GALLERY_HOST, false),
            ("public.ecr.localhost:9297", false),
            ("dynamodb.localhost:39355", false),
            ("10.1.2.3:5000", false),
            ("elsewhere.example.com/gallery", false),
        ];
        for (endpoint, expected) in cases {
            let answered = answers_gallery_requests_at(endpoint);
            assert_eq!(
                answered, expected,
                "case {endpoint:?}: expected answers_gallery_requests_at to be {expected}, \
                 got {answered}"
            );
            // The two sides agree by construction: every endpoint a URI is published on is
            // an address the reading of a container reference recognises.
            if answered {
                assert!(
                    names_this_emulator(endpoint),
                    "case {endpoint:?}: a published endpoint must read back as this emulator's"
                );
            }
        }
    }

    #[test]
    fn no_name_in_the_zone_aws_serves_its_gallery_in_is_ever_announced() {
        // The rows span the zones a served address can name: AWS's own gallery zone and names
        // inside it (never announced, since the fixed labels over them spell the gallery AWS
        // serves or another name AWS resolves), against the zones this emulator may announce a
        // name of its own in — the reserved loopback zone, an operator's own name, and a name
        // merely ENDING in those letters without being inside that zone.
        let cases: [(&str, bool); 8] = [
            (AWS_GALLERY_ZONE, true),
            ("AWS", true),
            ("ecr.aws", true),
            ("gallery.example.aws", true),
            (::service_common::data_plane_addressing::LOOPBACK_ZONE, false),
            ("gallery.internal.example", false),
            ("paws", false),
            ("aws.example", false),
        ];
        for (zone, held_out) in cases {
            let named = names_an_aws_gallery_zone(zone);
            assert_eq!(
                named, held_out,
                "case {zone:?}: expected names_an_aws_gallery_zone to be {held_out}, got {named}"
            );
        }
        // The gallery AWS serves is exactly the fixed labels over its own zone, which is why
        // that zone is the one held out.
        assert_eq!(
            gallery_host_in_zone(AWS_GALLERY_ZONE),
            GALLERY_HOST,
            "expected the composer over AWS's own zone to spell the gallery AWS serves"
        );
    }

    #[test]
    fn composing_a_public_registry_name_over_a_zone_is_idempotent() {
        // A zone that already carries the fixed labels is a name this registry published, so
        // the labels come off before it is composed over again: publishing is idempotent and
        // the composer stays the inverse of its one reading. The rows span the zones a served
        // address can name — a plain zone, a name with the prefix once and twice, the prefix
        // over the loopback zone, and a zone merely carrying those labels further in.
        let cases: [(&str, &str); 6] = [
            ("gallery.internal.example", "gallery.internal.example"),
            ("public.ecr.gallery.internal.example", "gallery.internal.example"),
            (
                "public.ecr.public.ecr.gallery.internal.example",
                "gallery.internal.example",
            ),
            ("public.ecr.localhost", "localhost"),
            ("PUBLIC.ECR.LOCALHOST", "LOCALHOST"),
            ("gallery.public.ecr.example", "gallery.public.ecr.example"),
        ];
        for (zone, expected) in cases {
            let stripped = zone_under_any_gallery_prefix(zone);
            assert_eq!(
                stripped, expected,
                "case {zone:?}: expected the zone under every public-registry prefix to be \
                 {expected:?}, got {stripped:?}"
            );
            // Composed over the stripped zone, the name carries the fixed labels exactly once,
            // and reading it back yields that same zone.
            let composed = gallery_host_in_zone(stripped);
            assert_eq!(
                gallery_zone_of(&composed).map(str::to_string),
                Some(expected.to_string()),
                "case {zone:?}: expected {composed:?} to read back as {expected:?}"
            );
            assert_eq!(
                zone_under_any_gallery_prefix(&composed),
                expected,
                "case {zone:?}: expected composing over {expected:?} to be idempotent"
            );
        }
    }

    #[test]
    fn a_repository_uri_extends_the_registry_uri_it_is_held_in() {
        // The rows span what the composition generalises over: the authorities this service
        // publishes — the endpoints this emulator answers a caller at (its own socket, a
        // loopback name on another port, a bracketed IPv6 literal, the base it reports while
        // it is served on no port) and the registry NAME published to that last caller —
        // crossed with the repository-name forms the modelled `RepositoryName` pattern admits.
        let unserved = ::service_common::data_plane_addressing::url_authority(
            ::smithy_server_runtime::UNSERVED_URL_BASE,
        );
        let endpoints = [
            "127.0.0.1:9297".to_string(),
            "localhost:39355".to_string(),
            "[::1]:38001".to_string(),
            unserved.to_string(),
            gallery_host_in_zone(::service_common::data_plane_addressing::LOOPBACK_ZONE),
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
    fn the_published_authority_is_the_endpoint_the_caller_is_answered_at() {
        // RULE: the authority published is the endpoint this emulator answers the caller at,
        // host and port whole, and the registry's own NAME for an endpoint that is no address
        // of this process — the base it reports while it is served on no port at all, a host
        // AWS publishes its own endpoints at, a host in AWS's own gallery zone, and an
        // operator's own name this reading does not recognise. The rows span those forms.
        let unserved = ::service_common::data_plane_addressing::url_authority(
            ::smithy_server_runtime::UNSERVED_URL_BASE,
        );
        let loopback_name =
            gallery_host_in_zone(::service_common::data_plane_addressing::LOOPBACK_ZONE);
        let cases: [(&str, String); 8] = [
            ("127.0.0.1:9297", "127.0.0.1:9297".to_string()),
            ("localhost:39355", "localhost:39355".to_string()),
            ("[::1]:38001", "[::1]:38001".to_string()),
            ("127.0.0.1", "127.0.0.1".to_string()),
            (
                "gallery.internal.example:8443",
                gallery_host_in_zone("gallery.internal.example"),
            ),
            (
                "api.ecr-public.us-east-1.amazonaws.com",
                loopback_name.clone(),
            ),
            ("gallery.ecr.aws:8443", loopback_name.clone()),
            (
                unserved,
                gallery_host_in_zone(&announced_zone_at(unserved)),
            ),
        ];
        for (answered, expected) in cases {
            let published = published_authority_at(answered);
            assert_eq!(
                published, expected,
                "case {answered:?}: expected the published authority {expected:?}, got \
                 {published:?}"
            );
            // Nothing AWS serves is ever published, whichever endpoint was answered.
            assert!(
                !::service_common::data_plane_addressing::addresses_an_aws_endpoint(&published)
                    && !names_an_aws_gallery_zone(
                        ::service_common::data_plane_addressing::host_only(&published)
                    ),
                "case {answered:?}: expected no address AWS serves, got {published:?}"
            );
            // And what was published reads back as addressing this gallery, so a reference a
            // client composes on it is recognised: either an address of this emulator or a
            // public-registry name.
            assert!(
                names_this_emulator(&published) || names_the_public_gallery(&published),
                "case {answered:?}: expected {published:?} to address this gallery"
            );
        }
        // The authority published where this emulator answers on no address of its own carries
        // the fixed labels and no port, which is what a reader takes out of one it cannot dial.
        let named = published_authority_at(unserved);
        assert!(
            names_the_public_gallery(&named) && !named.contains(':'),
            "case the unserved base: expected a portless public-registry name, got {named:?}"
        );
    }
}
