// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS this public registry PUBLISHES — for the registry itself and for every
//! repository in it — and the reading of a gallery host a client wrote a reference on.
//!
//! # What the two published URIs have to be
//!
//! `Registry$registryUri` is "The URI of a public registry. The URI contains a universal
//! prefix and the registry alias", and `Repository$repositoryUri` is "The URI for the
//! repository. You can use this URI for container image `push` and `pull` operations". So
//! each is DIALLED: a container client opens a connection to the authority ahead of the first
//! `/` and asks it for the repository the path names.
//!
//! The UNIVERSAL PREFIX is the fixed text of both: `Registry$registryUri` is documented as
//! containing one, so every authority published here LEADS with the two fixed labels every ECR
//! Public authority AWS publishes leads with ([`GALLERY_HOST_LABELS`] — `public.ecr.…`). Those
//! labels are what a client reads to tell a public-registry URI apart from a private
//! `<account>.dkr.ecr.<region>` one, and what anything reasoning about an ECR Public reference
//! matches on, so a value that omits them announces no public registry at all.
//!
//! DIALLING is what decides what those labels are written OVER, because a value nothing answers
//! at moves no image bytes at all: the prefix is written over the zone of the address this
//! emulator ANSWERED that caller at ([`published_gallery_authority`], over the tree's one
//! reading of the address a plane served at the front door announces,
//! [`::service_common::data_plane_addressing::announced_emulator_authority`]) — the
//! `host[:port]` the request arrived on, whenever this gallery answers requests addressed
//! there ([`answers_gallery_requests_at`]), and otherwise the address this process is served
//! at. The zone is read with the tree's one reading of the zone this emulator may announce a
//! name of its own in ([`::service_common::data_plane_addressing::announced_zone_of_authority`]),
//! which answers the zone RFC 6761 reserves for the loopback interface where the address names
//! no zone of its own — an IP literal — so the prefixed name resolves back to the interface the
//! request arrived on rather than to nothing. The PORT of that address is kept, because this
//! emulator is reached on the port the core bound and not on the port a registry client would
//! assume for a bare host.
//!
//! No address AWS serves is ever published: the zone AWS serves its OWN gallery in
//! ([`AWS_GALLERY_ZONE`], which [`super::GALLERY_HOST`] is the fixed labels over) resolves at
//! the real public registry, and a host AWS publishes its own endpoints at resolves at other
//! genuine AWS infrastructure, so a push or a pull aimed there leaves the emulated environment
//! carrying the credential it is holding. An endpoint of either kind that a caller states is
//! read as naming no endpoint of this emulator ([`answers_gallery_requests_at`]), and the
//! address this process is served at is published instead.
//!
//! The composition AWS documents is kept on that address: the registry's URI is the authority
//! scoped by the registry's own alias ([`registry_uri`]) — "a universal prefix and the
//! registry alias" — and a repository's URI is the registry's URI followed by the repository
//! name ([`repository_uri`]). So a client splits registry from repository path exactly as it
//! does on AWS and recovers the alias it needs to compose a pull reference on what it was
//! handed.
//!
//! What is published is therefore always an address this module's own READING recognises as
//! this emulator's ([`names_this_emulator`]), so publishing and reading cannot disagree: a
//! container reference a client composes on a URI this registry handed out is read back as
//! naming this gallery. That is what keeps a pull working: every image fetch in this tree
//! resolves a gallery reference through [`super::gallery_pull::parse_gallery_reference`],
//! which takes an address of this emulator as readily as the gallery AWS serves, so an image
//! pushed to the URI the API handed out is pulled back through a reference composed on it.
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
//! authority this registry published — the universal prefix over an address of this emulator,
//! which the reading takes by the address under that prefix ([`names_this_emulator`]) — or by
//! hand on the gallery AWS serves, as a container definition written for AWS spells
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
/// real public registry rather than to this process (see the module docs), so an endpoint
/// served there is read as naming no endpoint of this emulator
/// ([`answers_gallery_requests_at`]).
pub const AWS_GALLERY_ZONE: &str = "aws";

/// `public.ecr.<zone>` — a public-registry host in `zone`: the authority layout AWS publishes
/// for a public registry, with the zone left open so the one reading of such a host
/// ([`gallery_zone_of`]) and the one composer of one are inverses — the gallery AWS serves is
/// this layout over AWS's own zone ([`AWS_GALLERY_ZONE`]), every authority this registry
/// publishes is it over a zone of this emulator ([`gallery_authority_over`]), and a reference a
/// client wrote may carry it over any other.
pub fn gallery_host_in_zone(zone: &str) -> String {
    let [public, ecr] = GALLERY_HOST_LABELS;
    format!("{public}.{ecr}.{zone}")
}

/// The AUTHORITY every URI this registry publishes is built on: the universal prefix every ECR
/// Public authority leads with, over the zone of the address this emulator ANSWERED this caller
/// at ([`gallery_authority_over`] of [`answered_gallery_endpoint`]).
///
/// `Registry$registryUri` is "The URI of a public registry. The URI contains a universal
/// prefix and the registry alias" and `Repository$repositoryUri` the URI "you can use for
/// container image `push` and `pull` operations", so the authority a client splits off either
/// one carries BOTH: the fixed prefix that says a public registry answers there, and an address
/// that is DIALLED, since that is where the image bytes are moved. An address nothing answers
/// at serves neither, so the prefix is written over the zone of the address this very request
/// was answered at — the endpoint the caller reached, or the address this process is served at.
///
/// The port belongs to that address and is kept: this emulator is reached on the port the core
/// bound, not on the port a registry client would assume. The reading side of this module
/// recognises the result ([`names_this_emulator`], which takes an authority with a port), so
/// every image fetch in this tree resolves a reference composed on a published URI through
/// [`super::gallery_pull::parse_gallery_reference`] and reaches the repository that URI names.
///
/// Nothing a client reads such a URI FOR is lost: the registry alias is in the path of both
/// URIs and beside them (`Registry$aliases`), and the owning account and the resource's
/// identity are reported on the very response that carries the URI (see the module docs).
pub fn published_gallery_authority(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    gallery_authority_over(&answered_gallery_endpoint(ctx))
}

/// `public.ecr.<zone>[:<port>]` — the universal prefix every ECR Public authority leads with
/// ([`GALLERY_HOST_LABELS`], composed by [`gallery_host_in_zone`]) over the zone of the
/// endpoint `answered`, carrying that endpoint's own port.
///
/// The one composer of what this registry publishes, so the registry's URI and every
/// repository's carry the same authority. The zone is the tree's one reading of the zone this
/// emulator may announce a name of its own in
/// ([`::service_common::data_plane_addressing::announced_zone_of_authority`]): the host's own
/// name, and the zone RFC 6761 reserves for the loopback interface where that host is an IP
/// literal, which names no zone but names the interface that zone resolves to — so what is
/// published resolves back to this process instead of to nothing.
///
/// Any universal prefix the answered endpoint ALREADY carries is read through first
/// ([`address_under_the_universal_prefix`]): a client that dialled a URI this registry handed
/// out arrives on the prefixed authority, and the authority published to it has to be the same
/// one again rather than that name with a second prefix written over it.
///
/// The tradeoff the zone reading makes: an address that is an IP literal is published under the
/// loopback zone rather than as the literal itself, so what a resolver answers for the
/// published name is the loopback interface — right for a client on this machine, and not for
/// one in another process whose resolver answers for no name under that zone, which the bare
/// literal would have reached. The prefix is what makes the value an ECR Public URI at all, and
/// a pull decided inside this emulator reads the published name through this module's own
/// reader rather than through a resolver ([`names_this_emulator`]).
pub fn gallery_authority_over(answered: &str) -> String {
    use ::service_common::data_plane_addressing as addressing;

    let zone = addressing::announced_zone_of_authority(address_under_the_universal_prefix(
        answered,
    ));
    let host = gallery_host_in_zone(&zone);
    match addressing::addressed_port(Some(answered)) {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

/// The host `authority` names UNDER every universal prefix it leads with — the address those
/// fixed labels were written over ([`gallery_zone_of`] applied until none is left), and the
/// host itself for an authority that leads with none.
///
/// What makes publishing idempotent and the reading of an arriving endpoint one question: an
/// authority this registry published is read back as the address it was composed over, so the
/// same authority is published to a client that dialled it ([`gallery_authority_over`]) and
/// that endpoint is judged by the address underneath it ([`answers_gallery_requests_at`]).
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

/// The endpoint this emulator answers THIS caller's gallery requests at, which is the
/// address every published URI is composed over ([`published_gallery_authority`]).
///
/// The address this request ANNOUNCED as this gallery reads one ([`announced_gallery_authority`],
/// over the tree's one reading of the address a plane served at this emulator's FRONT DOOR
/// announces: the emulator's own endpoint this request addressed, as a forwarding front end
/// states it or as the request carries it, else the address this process is served at), held to
/// the narrower reading this gallery needs ([`gallery_endpoint_answered_at`]) — because what is
/// published here is also READ back as a registry.
fn answered_gallery_endpoint(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    let served = ctx.endpoint();
    let announced = announced_gallery_authority(ctx.parts(), served.as_str());
    gallery_endpoint_answered_at(
        &announced,
        &::service_common::data_plane_addressing::emulator_endpoint_authority(ctx),
    )
}

/// The endpoint this request ANNOUNCED, read as this GALLERY reads one: the authority a client
/// that dialled a URI this registry published arrives on, and otherwise the tree's one reading
/// of the address a plane served at the front door announces
/// ([`::service_common::data_plane_addressing::announced_emulator_authority`]).
///
/// The extra reading is the universal prefix's doing: an authority this registry publishes
/// leads with the fixed label `public`, and the front door's host reader takes a host's FIRST
/// label for the service it names, so the shared reading finds a service's endpoint in the very
/// authority this gallery handed out and answers with the address this process is served at
/// instead. Reading such a host by the address UNDER its prefix
/// ([`answers_gallery_requests_at`]) is what makes the authority published to a client the one
/// that client dialled, and it admits nothing more: a host that does not name a public registry
/// of this emulator is left to the shared reading exactly as before.
///
/// The places a request states its endpoint are the shared reading's own, and in its order: the
/// address a forwarding front end states the client dialled
/// ([`::service_common::data_plane_addressing::forwarded_authority`]), then the `Host` header or
/// an absolute-form request target ([`::service_common::data_plane_addressing::addressed_host`]).
fn announced_gallery_authority(parts: &::http::request::Parts, served_base: &str) -> String {
    use ::service_common::data_plane_addressing as addressing;

    let stated = addressing::forwarded_authority(&parts.headers).or_else(|| {
        addressing::addressed_host(
            &parts.uri.to_string(),
            parts
                .headers
                .get(::http::header::HOST)
                .and_then(|value| value.to_str().ok()),
        )
    });
    match stated
        .filter(|stated| names_the_public_gallery(stated) && answers_gallery_requests_at(stated))
    {
        Some(dialled) => dialled,
        None => addressing::announced_emulator_authority(parts, served_base),
    }
}

/// [`answered_gallery_endpoint`] over the two addresses a request states: the `announced`
/// endpoint this emulator answers it at, and the address `served` this process is served at.
///
/// The announced endpoint is the one address that caller certainly has, so it is the address
/// every URI published to that call is composed over whenever this gallery answers requests
/// addressed there ([`answers_gallery_requests_at`]) — port included, since that is what the
/// client dialled. Everything else — a host naming another service, a host
/// AWS publishes an endpoint at, a routable literal a wildcard bind was reached by, a value
/// that is no address at all — is no address this gallery answers on, so the address this
/// emulator is served at is published instead: a caller that resolves AWS's own hosts, and an
/// in-process call of another service, are both handed the one address this process answers
/// on.
///
/// That extra reading is where this gallery's question differs from the shared one: a URI this
/// registry publishes is also READ back ([`names_this_emulator`], through
/// [`super::gallery_pull::parse_gallery_reference`]), so an address the reading does not
/// recognise as this emulator's would make publishing and reading disagree.
fn gallery_endpoint_answered_at(announced: &str, served: &str) -> String {
    match answers_gallery_requests_at(announced) {
        true => announced.to_string(),
        false => served.to_string(),
    }
}

/// Whether a gallery request addressed to `reached` — the `host[:port]` a caller stated — is
/// one THIS emulator answers, which is what makes that endpoint the one every published URI
/// is built on ([`published_gallery_authority`]).
///
/// Three readings, each the tree's own:
///
/// * it has to be an ADDRESS at all
///   (`service_common::data_plane_addressing::is_host_shaped`), so nothing a caller wrote that
///   is not a `host[:port]` reaches a URI this service publishes;
/// * it must name no SERVICE
///   (`service_common::data_plane_addressing::names_a_service`), read on the address UNDER any
///   universal prefix the endpoint carries ([`address_under_the_universal_prefix`]): a host the
///   front door resolves to a service routes there, so the address is of no use to a registry
///   client — which is also what keeps the gallery AWS serves ([`super::GALLERY_HOST`], whose
///   zone that reader takes as a service) and every endpoint host AWS publishes out of every
///   URI this registry publishes, while the prefixed authority this registry hands out is
///   judged by the address of this process it was composed over;
/// * and it must be an address this emulator really answers on ([`names_this_emulator`]) —
///   its loopback interface in any spelling, the base it reports while it is served on no
///   port, or the single interface an operator bound it on. That is the READING side of the
///   publishing, so the two cannot disagree: a container reference a client composes on a
///   URI this registry published is recognised as naming this gallery
///   ([`super::gallery_pull::parse_gallery_reference`]). An address outside it — a routable
///   literal a caller reached a wildcard bind by, say — is no address of this process to
///   publish, so the address this emulator is served at is published instead.
///
/// A client that DIALLED a URI this registry published arrives on the prefixed authority, so
/// every reading that asks about the address rather than about the name is asked of the address
/// those fixed labels were written over — which is what makes the authority published to such a
/// caller the very one it dialled.
pub fn answers_gallery_requests_at(reached: &str) -> bool {
    use ::service_common::data_plane_addressing as addressing;

    addressing::is_host_shaped(reached)
        && !addressing::names_a_service(address_under_the_universal_prefix(reached))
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
/// [`published_gallery_authority`]) scoped by the account's primary alias, which is what makes
/// the value name WHICH public registry a client is talking to.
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
        // RULE's reading side: which endpoint a published URI may be composed over.
        // The rows span the endpoints a request can arrive on: the emulator's own socket and
        // loopback names, and the public-registry authority this registry publishes over one
        // of them (which a client that dialled what it was handed arrives on), against this
        // service's own AWS endpoint host, another zone AWS publishes its endpoints in, the
        // gallery AWS serves, a public-registry name in a zone of somebody else's, a host whose
        // first label names a service, a routable literal a caller reached a wildcard bind by
        // (an address the reading side does not recognise, so no URI is published on it), and a
        // value that is no address at all.
        let cases: [(&str, bool); 12] = [
            ("127.0.0.1:9297", true),
            ("localhost:39355", true),
            ("[::1]:38001", true),
            ("127.0.0.1", true),
            ("public.ecr.localhost:9297", true),
            ("api.ecr-public.us-east-1.amazonaws.com", false),
            ("api.ecr-public.us-east-1.api.aws", false),
            (GALLERY_HOST, false),
            ("public.ecr.gallery.example", false),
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
    fn no_address_aws_serves_is_ever_published() {
        // RULE: the authority published is the address this emulator answered the call at, so
        // no address AWS serves can be published — none of them is an endpoint of this
        // process. The rows span the endpoints a caller can state that AWS, not this
        // emulator, answers at: the gallery AWS serves, a name inside AWS's own gallery zone,
        // and this service's own endpoint hosts in two of the zones AWS publishes endpoints
        // in — each crossed with the address this emulator is served at, which is published
        // in their place.
        let served = "127.0.0.1:9297";
        let aws_addresses = [
            GALLERY_HOST,
            &gallery_host_in_zone(AWS_GALLERY_ZONE),
            &gallery_host_in_zone(&format!("gallery.{AWS_GALLERY_ZONE}")),
            "api.ecr-public.us-east-1.amazonaws.com",
            "api.ecr-public.us-east-1.api.aws",
        ];
        for reached in aws_addresses {
            let published = gallery_endpoint_answered_at(reached, served);
            assert_eq!(
                published, served,
                "case {reached:?}: expected the address this emulator is served at, got \
                 {published:?}"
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
        // publishes — the universal prefix over the zone of an address this emulator answers a
        // caller at (its own socket, another port in the zone that interface resolves to, and
        // the base it reports while it is served on no port, with and without a port) —
        // crossed with the repository-name forms the modelled `RepositoryName` pattern admits.
        let endpoints = [
            "public.ecr.localhost:9297",
            "public.ecr.localhost:39355",
            "public.ecr.emulator.invalid",
            "public.ecr.emulator.invalid:38001",
        ];
        let names = ["ab", "nginx", "team.app", "project-a/nginx-web-app"];
        let alias = alias();
        for authority in endpoints {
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
                    names_this_emulator(dialled) && names_the_public_gallery(dialled),
                    "case {case:?}: expected a public-registry authority of this emulator, got \
                     {dialled:?}"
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
    fn the_address_a_published_authority_is_composed_over_is_the_one_answered_at() {
        // RULE's address half: the address every published URI is composed over is the one this
        // emulator ANSWERED the call at — the endpoint announced to the caller, port included,
        // whenever this gallery answers requests addressed there, and otherwise the address
        // this emulator is served at. The
        // rows span the endpoints that reading can answer: the emulator's own socket, a
        // loopback name on another port, the IPv6 loopback literal, a loopback address with no
        // port, the public-registry authority this registry publishes (which a client that
        // dialled what it was handed arrives on), a name of an operator's own, a host AWS
        // publishes its own endpoints at, a host
        // in AWS's own gallery zone, the gallery AWS serves, a host whose first label names
        // another service, a routable literal a wildcard bind was reached by, and a value that
        // is no address at all — each against the address this emulator is served at, which is
        // taken wherever the announced endpoint is no address this gallery answers on. A
        // request that states no endpoint of its own has that served address announced to it,
        // which is the first row.
        let served = "127.0.0.1:9297";
        let unserved = ::service_common::data_plane_addressing::url_authority(
            ::smithy_server_runtime::UNSERVED_URL_BASE,
        );
        let cases: [(&str, &str); 12] = [
            (served, served),
            ("localhost:39355", "localhost:39355"),
            ("[::1]:38001", "[::1]:38001"),
            ("127.0.0.1", "127.0.0.1"),
            ("public.ecr.localhost:9297", "public.ecr.localhost:9297"),
            ("gallery.internal.example:8443", served),
            ("api.ecr-public.us-east-1.amazonaws.com", served),
            ("gallery.ecr.aws:8443", served),
            (GALLERY_HOST, served),
            ("dynamodb.localhost:39355", served),
            ("10.1.2.3:5000", served),
            ("elsewhere.example.com/gallery", served),
        ];
        for (announced, expected) in cases {
            let published = gallery_endpoint_answered_at(announced, served);
            assert_eq!(
                published, expected,
                "case {announced:?}: expected the published authority {expected:?}, got \
                 {published:?}"
            );
            // Nothing AWS serves is ever published, whichever endpoint was announced.
            assert!(
                !::service_common::data_plane_addressing::addresses_an_aws_endpoint(&published)
                    && gallery_zone_of(&published)
                        .is_none_or(|zone| !zone.eq_ignore_ascii_case(AWS_GALLERY_ZONE)),
                "case {announced:?}: expected no address AWS serves, got {published:?}"
            );
            // What was published is an ADDRESS and nothing else — the form a client dials —
            // and it reads back as this emulator's, so a reference composed on it is
            // recognised as naming this gallery.
            assert!(
                ::service_common::data_plane_addressing::is_host_shaped(&published)
                    && !published.contains('/')
                    && !published.contains('@'),
                "case {announced:?}: expected a host[:port] a client can dial, got \
                 {published:?}"
            );
            assert!(
                names_this_emulator(&published),
                "case {announced:?}: expected {published:?} to address this gallery"
            );
        }
        // The one address of this process that names no socket — reported while this emulator
        // is served on no port at all — is published as readily, and read back as this
        // emulator's too.
        let published = gallery_endpoint_answered_at(unserved, unserved);
        assert_eq!(
            published, unserved,
            "expected the base this emulator reports while it is served on no port, got \
             {published:?}"
        );
        assert!(
            names_this_emulator(&published),
            "expected {published:?} to address this gallery"
        );
    }

    #[test]
    fn every_published_authority_leads_with_the_universal_prefix() {
        // RULE: the authority a published URI carries LEADS with the two fixed labels every ECR
        // Public authority AWS publishes leads with, written over the zone of the address this
        // emulator answered the call at, and keeps that address's port.
        //
        // The rows span what the composition generalises over: the forms an answered endpoint
        // takes — the emulator's own socket, a loopback name with a port a caller cannot
        // predict, another address of that interface, a bracketed IPv6 literal, an address
        // with no port at all, the base this emulator reports while it is served on no port,
        // and the public-registry authority this registry itself published, which a client that
        // dialled what it was handed arrives on.
        let unserved = ::service_common::data_plane_addressing::url_authority(
            ::smithy_server_runtime::UNSERVED_URL_BASE,
        );
        let cases: [(&str, &str); 8] = [
            ("127.0.0.1:9297", "public.ecr.localhost:9297"),
            ("localhost:39355", "public.ecr.localhost:39355"),
            ("127.3.2.1:34427", "public.ecr.localhost:34427"),
            ("[::1]:38001", "public.ecr.localhost:38001"),
            ("127.0.0.1", "public.ecr.localhost"),
            (unserved, "public.ecr.emulator.invalid"),
            ("public.ecr.localhost:9297", "public.ecr.localhost:9297"),
            ("public.ecr.emulator.invalid", "public.ecr.emulator.invalid"),
        ];
        let [public, ecr] = GALLERY_HOST_LABELS;
        for (answered, expected) in cases {
            let published = gallery_authority_over(answered);
            assert_eq!(
                published, expected,
                "case {answered:?}: expected the published authority {expected:?}, got \
                 {published:?}"
            );
            // The two fixed labels LEAD it, and a zone follows them, which is what a client
            // tells a public-registry URI from a private one by.
            assert!(
                published.starts_with(&format!("{public}.{ecr}.")),
                "case {answered:?}: expected {published:?} to lead with {public}.{ecr}."
            );
            assert!(
                gallery_zone_of(&published).is_some_and(|zone| !zone.is_empty()),
                "case {answered:?}: expected a zone behind the fixed labels, got {published:?}"
            );
            // It is an address a client dials, it names no address AWS serves, it keeps the
            // port the call was answered on, and it reads back as this emulator's — so a
            // reference composed on it resolves to this gallery.
            assert!(
                ::service_common::data_plane_addressing::is_host_shaped(&published)
                    && !published.contains('/')
                    && !published.contains('@'),
                "case {answered:?}: expected a host[:port] a client can dial, got {published:?}"
            );
            assert!(
                gallery_zone_of(&published)
                    .is_none_or(|zone| !zone.eq_ignore_ascii_case(AWS_GALLERY_ZONE))
                    && !::service_common::data_plane_addressing::addresses_an_aws_endpoint(
                        &published
                    ),
                "case {answered:?}: expected no address AWS serves, got {published:?}"
            );
            assert_eq!(
                ::service_common::data_plane_addressing::addressed_port(Some(&published)),
                ::service_common::data_plane_addressing::addressed_port(Some(answered)),
                "case {answered:?}: expected the port the call was answered on, got \
                 {published:?}"
            );
            assert!(
                names_this_emulator(&published) && names_the_public_gallery(&published),
                "case {answered:?}: expected a public-registry authority of this emulator, got \
                 {published:?}"
            );
            // Composing over what was published again publishes the same authority, so the
            // address a client dialled is the address it is handed back.
            let again = gallery_authority_over(&published);
            assert_eq!(
                again, published,
                "case {answered:?}: expected {published:?} to be published again, got {again:?}"
            );
        }
    }
}
